"""Run the production Windows GitHub dock against a loopback TLS fixture in a Wine network namespace."""
import argparse
from contextlib import ExitStack
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time


def windows(path):
    return "Z:" + str(path.resolve()).replace("/", "\\")


class GraphQL(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        token_matches = self.headers.get("Authorization") == "Bearer qa-isolated"
        if self.path not in ("/graphql", "https://api.github.com/graphql") or not token_matches:
            print(f"Fixture rejected path={self.path!r}, bearer matched={token_matches}", flush=True)
            self.send_error(403)
            return
        self.server.queries.append(data["variables"])
        row = {"number": 17, "title": "Windows TLS fixture", "state": "OPEN", "labels": {"nodes": []}}
        body = json.dumps({"data": {"search": {"nodes": [row]}, "viewer": {"login": "fixture"}}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        self.server.replied.set()


class LocalProxy(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline(1024).split()
        if len(line) != 3 or line[:2] != [b"CONNECT", b"api.github.com:443"]:
            return
        while self.rfile.readline(8192) not in (b"\r\n", b"\n", b""):
            pass
        self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        try:
            with self.server.tls.wrap_socket(self.request, server_side=True) as connection:
                self.server.tls_version = connection.version()
                GraphQL(connection, self.client_address, self.server)
        except ssl.SSLError as error:
            self.server.rejection = str(error)
            self.server.rejected.set()


def certificates(root):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True, timeout=30)

    for label in ("fixture", "untrusted"):
        openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=" + label,
                "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
                "-keyout", label + ".key", "-out", label + ".pem")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=api.github.com",
            "-keyout", "server.key", "-out", "server.csr")
    (root / "extensions").write_text("basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:api.github.com\nextendedKeyUsage=serverAuth\nkeyUsage=critical,digitalSignature,keyEncipherment\n")
    openssl("x509", "-req", "-in", "server.csr", "-CA", "fixture.pem", "-CAkey", "fixture.key", "-CAcreateserial",
            "-days", "1", "-extfile", "extensions", "-out", "server.pem")


def run(binary, git, prefix, screenshot=None):
    interfaces = {name for _, name in socket.if_nameindex()}
    if interfaces != {"lo"}:
        raise RuntimeError("Run in a private Linux network namespace with only loopback active.")
    with tempfile.TemporaryDirectory(prefix="pi-win-github-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        project = root / "project"
        project.mkdir()
        subprocess.run(["git", "init", "-q", str(project)], check=True)
        subprocess.run(["git", "-C", str(project), "remote", "add", "origin", "https://github.com/fixture/project.git"], check=True)
        certificates(root)
        server = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), LocalProxy))
        server.daemon_threads = True
        server.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.tls.load_cert_chain(root / "server.pem", root / "server.key")
        server.queries, server.replied, server.rejected = [], threading.Event(), threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        stack.callback(server.shutdown)
        proxy = "http://127.0.0.1:" + str(server.server_address[1])
        for ca in ("untrusted", "fixture"):
            profile, agent = root / ("profile-" + ca), root / ("agent-" + ca)
            profile.mkdir()
            agent.mkdir()
            (profile / "native-pane-layout.json").write_text(json.dumps({"rightDock": {
                "slots": [{"tabs": ["github"], "active": "github"}, {}], "visible": True}}))
            env = {k:v for k,v in os.environ.items() if "proxy" not in k.lower()}
            env.update(WINEPREFIX=str(prefix), WINEPATH=windows(git.parent), GH_TOKEN="qa-isolated",
                       WINEDEBUG="-all", WINEDLLOVERRIDES="mscoree,mshtml=",
                       SSL_CERT_FILE=windows(root / (ca + ".pem")), HTTPS_PROXY=proxy, HTTP_PROXY=proxy,
                       ALL_PROXY=proxy, PI_DESKTOP_SCREENSHOT=windows(root / (ca + ".png")))
            subprocess.run(["wine", windows(git), "-C", windows(project), "remote", "get-url", "origin"],
                           env=env, check=True, capture_output=True, timeout=60)
            log = root / (ca + ".log")
            with log.open("wb") as out:
                proc = subprocess.Popen(["wine", windows(binary), "--project", windows(project),
                                         "--agent-dir", windows(agent), "--data-dir", windows(profile)],
                                        env=env, stdout=out, stderr=out, start_new_session=True)
                try:
                    event = server.rejected if ca == "untrusted" else server.replied
                    deadline = time.monotonic() + 90
                    while not event.wait(.15) and proc.poll() is None and time.monotonic() < deadline:
                        pass
                    if not event.is_set():
                        raise RuntimeError(f"{ca} probe timed out or exited ({proc.poll()}): {log.read_text(errors='replace')[-1500:]}")
                    if ca == "untrusted":
                        assert not server.queries and "unknown ca" in server.rejection.lower(), server.rejection
                    elif screenshot is not None:
                        from PIL import ImageGrab
                        # Allow the queued HTTP completion to paint on the private Xvfb output.
                        time.sleep(1)
                        ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).save(screenshot)
                finally:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGTERM)
                        proc.wait(timeout=20)
        assert any("repo:fixture/project" in q.get("q", "") for q in server.queries), server.queries
        return {"network_interfaces": sorted(interfaces), "untrusted_certificate_rejected": True,
                "trusted_peer": "api.github.com (loopback test proxy)", "tls": server.tls_version,
                "authenticated_graphql_variables": server.queries}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("windows_git", type=Path)
    parser.add_argument("wineprefix", type=Path)
    parser.add_argument("--screenshot", type=Path)
    a = parser.parse_args()
    print(json.dumps(run(a.desktop.resolve(), a.windows_git.resolve(), a.wineprefix.resolve(), a.screenshot)))
