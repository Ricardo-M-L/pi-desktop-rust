"""Exercise fork's public protocol with real native and Node peers and a real loopback TCP connection."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from rpc_turn import fixture_env

MARKER = "__pi_jsrt_node__"
CHILD = r"""
process.on('message', (msg, socket) => {
  if (msg === 'quit') return process.disconnect();
  if (msg.kind === 'large') return process.send({size: msg.body.length, tail: msg.body.slice(-5)});
  if (msg.kind === 'socket') {
    socket.end('from-child');
    process.send('served');
  }
});
process.send('ready');
"""
PARENT = r"""
const cp = require('node:child_process');
const net = require('node:net');
const path = require('node:path');
const assert = require('node:assert/strict');
const [peer, serialization] = process.argv.slice(2);
const options = {serialization, silent: true};
if (peer !== 'self') {
  options.execPath = peer;
  options.execArgv = peer === process.env.IPC_WORKER ? ['__pi_jsrt_node__'] : [];
}
const child = cp.fork(path.join(process.cwd(), 'peer.cjs'), [], options);
const limit = setTimeout(() => { child.kill(); throw Error('IPC deadline'); }, Number(process.env.IPC_DEADLINE_MS || 10000));
let received = '', served = false, ended = false, quit = false;
child.stderr.on('data', b => process.stderr.write(b));
function finish() { if (served && ended && !quit) { quit = true; child.send('quit'); } }
child.on('message', msg => {
  if (msg === 'ready') { child.send({kind: 'large', body: 'x'.repeat(160000) + '-tail'}); return; }
  if (msg === 'served') { served = true; finish(); return; }
  assert.equal(msg.size, 160005);
  assert.equal(msg.tail, '-tail');
  const server = net.createServer(socket => {
    child.send({kind: 'socket'}, socket);
    server.close();
  });
  server.listen(0, '127.0.0.1', () => {
    const client = net.connect(server.address().port, '127.0.0.1');
    client.on('data', b => { received += b.toString(); });
    client.on('end', () => { assert.equal(received, 'from-child'); ended = true; finish(); });
  });
});
child.on('error', e => { throw e; });
child.on('close', (code, signal) => {
  clearTimeout(limit);
  assert.equal(code, 0); assert.equal(signal, null); assert.equal(quit, true);
  console.log('PASS fork, IPC framing, TCP socket handoff and disconnect');
});
"""
EXTRAS = r"""
const cp = require('node:child_process'), assert = require('node:assert/strict');
const child = cp.spawn(process.env.IPC_NODE, ['-e', "require('fs').writeSync(3, 'fd-three'); process.stdout.write(process.argv[1]);", 'two words'],
                       {stdio:['ignore','pipe','pipe','pipe']});
let extra = '', output = '';
child.stdout.on('data', b => output += b); child.stdio[3].on('data', b => extra += b);
child.on('close', code => {
  assert.equal(code, 0); assert.equal(output, 'two words'); assert.equal(extra, 'fd-three');
  const shell = cp.execSync('echo shell-ok', {encoding:'utf8'}); assert.equal(shell.trim(), 'shell-ok');
  const probe = cp.spawn(process.env.IPC_NODE, ['-e','setInterval(() => {}, 2000)']);
  probe.on('spawn', () => { assert.equal(probe.kill(0), true); assert.equal(probe.kill('SIGTERM'), true); });
  probe.on('close', (status,signal) => {
    assert.equal(status, null); assert.equal(signal,'SIGTERM'); console.log('PASS extra stdio, shell, quoted argument, kill');
  });
});
"""


def run(worker, node, wine_prefix=None):
    binaries = [worker.resolve(strict=True), node.resolve(strict=True)]
    launch = []
    label = os.name
    if wine_prefix:
        wine_prefix = wine_prefix.resolve(strict=True)
        if (wine_prefix / "dosdevices/z:").resolve() != Path("/"):
            raise ValueError("This Wine runner needs the guest's standard Z: mapping to /")
        wine = os.environ.get("PI_QA_WINE") or shutil.which("wine")
        if not wine:
            raise RuntimeError("Cannot find wine on PATH")
        launch = [wine]
        label = "Wine"
        worker, node = (str(Path("Z:") / x.relative_to("/")).replace("/", chr(92)) for x in binaries)
    else:
        worker, node = map(str, binaries)
    with tempfile.TemporaryDirectory(prefix="pi-node-interop-") as tmp:
        folder = Path(tmp).resolve()
        for name, contents in (("parent.cjs", PARENT), ("peer.cjs", CHILD), ("extra.cjs", EXTRAS)):
            (folder / name).write_text(contents, encoding="utf-8")
        env = fixture_env(folder / "agent")
        env.update(IPC_WORKER=worker, IPC_NODE=node)
        if wine_prefix:
            env.update(WINEPREFIX=str(wine_prefix), WINEDEBUG="-all", WINEARCH="win64",
                       WINEDLLOVERRIDES="mscoree,mshtml=", IPC_DEADLINE_MS="90000")
        else:
            env.update(HOME=str(folder), USERPROFILE=str(folder))
        def check(args, marker, title):
            # File-backed streams also work with Wine's console/SSH stdio translation.
            out, err = folder / "stdout.txt", folder / "stderr.txt"
            with out.open("wb") as stdout, err.open("wb") as stderr:
                result = subprocess.run([*launch, *args], cwd=folder, env=env, stdin=subprocess.DEVNULL,
                                        stdout=stdout, stderr=stderr, timeout=180 if launch else 25)
            message = out.read_text(encoding="utf-8", errors="replace").strip()
            if result.returncode or marker not in message:
                errors = err.read_text(encoding="utf-8", errors="replace")
                raise RuntimeError(f"{title}: exit {result.returncode}\n{message}\n{errors}")
            print(f"{label}: {title}: {message}", flush=True)
        for prefix, peer, title in (([worker, MARKER], "self", "native to native"),
                                    ([worker, MARKER], node, "native to Node"), ([node], worker, "Node to native")):
            for mode in ("json", "advanced"):
                check([*prefix, "parent.cjs", peer, mode], "PASS fork", f"{title}, {mode}")
        check([worker, MARKER, "extra.cjs"], "PASS extra", "extra stdio and signals")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--node", type=Path, default=shutil.which("node"))
    parser.add_argument("--wine-prefix", type=Path, help="Run the Windows PE pair in an existing isolated Wine prefix")
    args = parser.parse_args()
    if not args.node:
        parser.error("A real Node executable is required for interoperability testing")
    run(args.worker, Path(args.node), args.wine_prefix)
