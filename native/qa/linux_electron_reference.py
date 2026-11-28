"""Build a Linux QA reference from an upstream release's runtime dependencies and a revision's Vite output."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct

BLOCK = 4 * 1024 * 1024


def compose(original, out, destination):
    with original.open("rb") as source:
        outer, length, inner, text = struct.unpack("<IIII", source.read(16))
        if outer != 4 or length != inner + 4 or text > inner - 4:
            raise ValueError("Invalid ASAR header")
        header = json.loads(source.read(text))
        data_start = 8 + length
        offset = original.stat().st_size - data_start
        if "out" not in header["files"] or not (out / "main/index.js").is_file():
            raise ValueError("Expected an Electron app and a built Vite output directory")
        # Preserve the released dependency records, offsets and integrity hashes. Replace only the
        # build's out directory. Its previous bytes become unreachable from the new directory.
        output = {"files": {}}
        header["files"]["out"] = output
        additions = []
        for path in sorted(out.rglob("*")):
            if path.is_dir() or path.suffix in (".map", ".ts"):
                continue
            if path.is_symlink():
                raise ValueError(f"Unexpected build output symlink: {path}")
            keys = path.relative_to(out).parts
            parent = output["files"]
            for directory in keys[:-1]:
                parent = parent.setdefault(directory, {"files": {}})["files"]
            digest = hashlib.sha256()
            blocks = []
            with path.open("rb") as contents:
                while chunk := contents.read(BLOCK):
                    digest.update(chunk)
                    blocks.append(hashlib.sha256(chunk).hexdigest())
            size = path.stat().st_size
            record = {"size": size, "offset": str(offset), "integrity": {
                "algorithm": "SHA256", "hash": digest.hexdigest(), "blockSize": BLOCK,
                "blocks": blocks or [digest.hexdigest()]}}
            if os.access(path, os.X_OK):
                record["executable"] = True
            parent[keys[-1]] = record
            additions.append(path)
            offset += size
        encoded = json.dumps(header, ensure_ascii=False, separators=(",", ":")).encode()
        aligned = (len(encoded) + 3) // 4 * 4
        with destination.open("xb") as target:
            target.write(struct.pack("<IIII", 4, aligned + 8, aligned + 4, len(encoded)))
            target.write(encoded)
            target.write(bytes(aligned - len(encoded)))
            source.seek(data_start)
            shutil.copyfileobj(source, target, 1024 * 1024)
            for path in additions:
                with path.open("rb") as contents:
                    shutil.copyfileobj(contents, target, 1024 * 1024)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("upstream_asar", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("destination", type=Path)
    args = p.parse_args()
    compose(args.upstream_asar, args.out, args.destination)
