"""Compare the bundled extension runtime with Node for Windows paths and file URLs."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from rpc_turn import fixture_env

SCRIPT = r"""
const win = require("node:path/win32"), path = require("node:path");
const url = require("node:url"), fs = require("node:fs");
const results = [];
function check(name, args, fn) {
  try { results.push([name, args, fn(...args)]); }
  catch (error) { results.push([name, args, {code: error.code || error.name}]); }
}
const paths = ['', '.', '..', 'file.ts', '.env', 'one//two///three.ext/', '文件夹/ß.txt',
  'C:', 'C:dir', 'C:/', 'C:\\a\\b', 'c:\\Folder\\..\\File.txt', 'D:/A//B/./',
  '/rooted', '\\rooted', '\\\\host', '\\\\host\\share', '\\\\host\\share\\',
  '//host//share/dot.name', '\\\\?\\C:\\a b\\', '\\\\?\\UNC\\host\\share\\a',
  'a/b/../..', './next/C:tail', 'CON:', 'literal%#?.txt', '.../..', 'folder/a:b'];
for (const text of paths) {
  for (const op of ['normalize', 'resolve', 'isAbsolute', 'dirname', 'basename', 'extname', 'parse', 'toNamespacedPath'])
    check(op, [text], win[op]);
  check('format', [win.parse(text)], win.format);
  for (const other of paths) {
    for (const op of ['join', 'relative', 'resolve', 'basename']) check(op, [text, other], win[op]);
  }
}
const urls = ['file:///C:/folder/a%20b.txt','file:///C:', 'file:///z:/a%23b%25',
 'file://server/share/%E6%96%87.txt','file://xn--bcher-kva.de/share', 'file:///foo',
 'file:///C:/a%5Cb', 'file:///C:/a%2Fb', 'file://localhost/C:/x', 'https://example.invalid/a'];
for (const windows of [false, true]) {
  for (const u of urls) check('fileURLToPath', [u, {windows}], url.fileURLToPath);
  for (const p of ['C:/test #?%/文件.txt', 'C:\\a\\', '\\\\host\\share\\name',
    '\\\\host\\', '\\\\host', '\\\\?\\C:\\file.txt', '\\\\?\\UNC\\server\\share\\',
    "C:/a!$&'()*+,;=:@[]~_^|z"]) {
    check('pathToFileURL', [p, {windows}], (...args) => url.pathToFileURL(...args).href);
  }
}
check('native-file-url', [], () => {
  const p = path.join(process.cwd(), 'nested 好#% folder');
  fs.mkdirSync(p, {recursive:true});
  const file = path.join(p,'a %25.js'), u = url.pathToFileURL(file);
  fs.writeFileSync(u, "module.exports = 42;");
  return [fs.readFileSync(u, 'utf8'), url.fileURLToPath(u) === file, require(file)];
});
console.log(JSON.stringify(results));
"""

def run(worker, node):
    with tempfile.TemporaryDirectory(prefix="pi-windows-paths-") as temporary:
        cwd = Path(temporary).resolve()
        (cwd / "reference.cjs").write_text(SCRIPT, encoding="utf-8")
        profile = cwd / "profile"
        profile.mkdir()
        env = fixture_env(profile)
        def evaluate(command):
            run = subprocess.run([*command, str(cwd / "reference.cjs")], cwd=cwd, env=env,
                                 text=True, capture_output=True, timeout=45, check=True)
            return json.loads(run.stdout)
        expected = evaluate([str(node)])
        actual = evaluate([str(worker), "__pi_jsrt_node__"])
        if len(actual) != len(expected):
            raise AssertionError(f"Compared {len(actual)} results with {len(expected)} reference results")
        differences = [(a, b) for a, b in zip(actual, expected) if a != b]
        if differences:
            for a, b in differences[:15]:
                print(f"{b[0]}{b[1]!r}: expected {b[2]!r}, got {a[2]!r}")
            raise AssertionError(f"{len(differences)} of {len(actual)} comparisons differ from Node")
        if expected[-1][2] != ["module.exports = 42;", True, 42]:
            raise AssertionError(f"Filesystem integration failed: {expected[-1]!r}")
        print(f"PASS: {len(actual)} Node path and URL results, including a real file write, read and require")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--node", type=Path, default=shutil.which("node"))
    args = parser.parse_args()
    if not args.node:
        parser.error("Use Node 24.20.0 for the pinned lexical-path reference")
    run(args.worker.resolve(), Path(args.node).resolve())
