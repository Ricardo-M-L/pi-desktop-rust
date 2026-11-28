"""Run the shipped Windows worker and a stock Windows Node against a dedicated Linux Wine prefix."""
import argparse
import http.server
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import threading

from rpc_turn import MARKER, Rpc, ScriptedModel, fixture_env, seed
from windows_paths import SCRIPT


def compare_paths(directory, wine, worker, node, env):
    script = directory / "paths.cjs"
    script.write_text(SCRIPT, encoding="utf-8")

    def evaluate(label, executable, args):
        # Windows Node checks both inherited output handles even when its result
        # uses stdout alone. A redirected Unix pipe can be invalid under Wine.
        with (directory / f"{label}.json").open("w+b") as stdout, tempfile.TemporaryFile() as stderr:
            result = subprocess.run(
                [wine, executable, *args, script.name], cwd=directory, env=env,
                stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, timeout=150,
            )
            if result.returncode:
                stderr.seek(0)
                detail = stderr.read(3000).decode(errors="replace")
                raise RuntimeError(f"{label} exited with {result.returncode}: {detail}")
            stdout.seek(0)
            return json.load(stdout)

    expected = evaluate("node", node, [])
    actual = evaluate("worker", worker, ["__pi_jsrt_node__"])
    if actual != expected:
        for index, (item, reference) in enumerate(zip(actual, expected)):
            if item != reference:
                raise AssertionError(f"case {index}: {item!r} != {reference!r}")
        raise AssertionError(f"different result counts: {len(actual)} and {len(expected)}")
    assert actual[-1][-1] == ["module.exports = 42;", True, 42]
    return {"cases": len(actual), "differences": 0, "file_url_read_write_require": True}


def rpc_read(directory, wine, worker, prefix):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        agent, project, _ = seed(directory, server.server_port)
        extensions = agent / "extensions"
        extensions.mkdir()
        (extensions / "local-check.js").write_text(
            'export default function(pi){pi.registerCommand("local-check",{description:"Local fixture",handler:async()=>{}})}')
        agent_path = 'C:\\' + str(agent.relative_to(prefix / "drive_c")).replace('/', '\\')
        # Rpc sanitizes its child environment; this launcher supplies only the test prefix and mapped fixture.
        launcher = directory / "launch"
        launcher.write_text("#!/bin/sh\nexport WINEDEBUG=-all WINEPREFIX=" + shlex.quote(str(prefix))
                            + " PI_CODING_AGENT_DIR=" + shlex.quote(agent_path) + "\nexec "
                            + shlex.join([str(wine), str(worker)]) + ' "$@"\n')
        launcher.chmod(0o700)
        client = Rpc(launcher, agent, project)
        try:
            client.write(type="get_commands", id="commands")
            commands = client.until(lambda e: e.get("id") == "commands", seconds=120)["data"]["commands"]
            assert any(item["name"] == "local-check" for item in commands)
            client.write(type="prompt", id="turn", message="Read evidence.txt and report its contents.")
            client.until(lambda e: e.get("type") == "message_end" and (m := e.get("message", {})).get("role") == "assistant"
                         and MARKER in str(m.get("content", "")), seconds=120)
            assert len(server.requests) == 2
            assert any(m.get("role") == "tool" and MARKER in str(m.get("content")) for m in server.requests[-1]["messages"])
            session = client.call("get_state")["sessionFile"]
            path = prefix / "dosdevices" / session[:2].lower() / session[3:].replace("\\", "/")
            assert path.is_file() and MARKER in path.read_text(encoding="utf-8")
            return {"extension_registered": True, "requests": 2, "tool": "read",
                    "returned_file_marker": MARKER, "session_persisted": True}
        finally:
            client.close()
    finally:
        server.shutdown()
        server.server_close()


def run(wine, worker, node, prefix):
    if not (prefix / "drive_c").is_dir():
        raise ValueError("The test requires an initialized 64-bit Wine prefix.")
    env = fixture_env()
    if "XAUTHORITY" in os.environ:
        env["XAUTHORITY"] = os.environ["XAUTHORITY"]
    env.update(WINEPREFIX=str(prefix), WINEDEBUG="-all", WINEARCH="win64")
    with tempfile.TemporaryDirectory(prefix="pi-worker-qa-", dir=prefix / "drive_c") as temporary:
        directory = Path(temporary)
        return {"paths": compare_paths(directory, wine, worker, node, env),
                "rpc": rpc_read(directory, wine, worker, prefix)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wine", type=Path, default=shutil.which("wine"))
    parser.add_argument("--prefix", type=Path, required=True, help="An initialized prefix reserved for this test")
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--node", type=Path, required=True, help="Stock Windows x64 Node executable")
    args = parser.parse_args()
    if not args.wine:
        parser.error("Provide a Wine executable with --wine.")
    print(json.dumps(run(Path(args.wine).resolve(), args.worker.resolve(), args.node.resolve(), args.prefix.resolve())))
