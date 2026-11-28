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
const limit = setTimeout(() => { child.kill(); throw Error('IPC deadline'); }, 10000);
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


def run(worker, node):
    worker, node = str(worker.resolve()), str(node.resolve())
    with tempfile.TemporaryDirectory(prefix="pi-node-interop-") as tmp:
        folder = Path(tmp).resolve()
        for name, contents in (("parent.cjs", PARENT), ("peer.cjs", CHILD), ("extra.cjs", EXTRAS)):
            (folder / name).write_text(contents, encoding="utf-8")
        env = fixture_env(folder / "agent")
        env.update(HOME=str(folder), USERPROFILE=str(folder), IPC_WORKER=worker, IPC_NODE=node)
        for prefix, peer in (([worker, MARKER], "self"), ([worker, MARKER], node), ([node], worker)):
            for mode in ("json", "advanced"):
                result = subprocess.run([*prefix, "parent.cjs", peer, mode], cwd=folder, env=env,
                                        capture_output=True, text=True, timeout=25)
                if result.returncode or "PASS fork" not in result.stdout:
                    raise RuntimeError(f"{Path(prefix[0]).name} → {Path(peer).name}, {mode}: "
                                       f"exit {result.returncode}\n{result.stdout}\n{result.stderr}")
                print(f"{os.name}: {Path(prefix[0]).name} → {Path(peer).name}, {mode}: {result.stdout.strip()}", flush=True)
        result = subprocess.run([worker, MARKER, "extra.cjs"], cwd=folder, env=env,
                                capture_output=True, text=True, timeout=25)
        if result.returncode or "PASS extra" not in result.stdout:
            raise RuntimeError(f"extra stdio or signals: exit {result.returncode}\n{result.stdout}\n{result.stderr}")
        print(result.stdout.strip())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--node", type=Path, default=shutil.which("node"))
    args = parser.parse_args()
    if not args.node:
        parser.error("A real Node executable is required for interoperability testing")
    run(args.worker, Path(args.node))
