"""Check the identity, ABI and desktop protocol of an optional Linux worker for Windows."""

import hashlib
import json
import mmap
import os
from pathlib import Path
import subprocess
import tempfile

COMMON_PATCHES = (
    "desktop-session.patch",
    "desktop-canvas.patch",
    "desktop-usage.patch",
    "desktop-models.patch",
    "desktop-model-catalog.patch",
    "desktop-extension-command.patch",
    "desktop-skills.patch",
    "desktop-model-routing.patch",
    "desktop-pi-settings.patch",
    "desktop-session-preferences.patch",
    "desktop-dequeue.patch",
    "desktop-history-navigation.patch",
    "desktop-capability-sections.patch",
    "desktop-dialog-dismiss.patch",
    "desktop-questionnaire.patch",
    "desktop-image-review.patch",
    "desktop-background-jobs.patch",
    "desktop-composer-widgets.patch",
    "desktop-adapter-refresh.patch",
    "desktop-extension-inventory.patch",
    "desktop-context-preview.patch",
    "desktop-resumed-session.patch",
)
NAME = "pi-runtime-linux-x64"
MARKERS = (
    b"desktop_navigate",
    b"desktop_canvas_enable",
    b"desktop_models",
    b"desktop_invoke_extension",
    b"desktop_background_task",
    b"desktop.widget.keys",
    b"desktop_refresh_adapters",
    b"desktop_extension_state",
    b"--desktop-extension-inventory",
    b"--desktop-context-preview",
    b"desktop_context_preview",
    b"desktop_set_skills",
    b"desktop_reload_routers",
    b"desktop_pi_settings",
    b"desktop-session-preferences-v2",
    b"desktop_dequeue",
    b"PI_DESKTOP_QUESTION_TOOLS",
)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def expected(root, worker):
    with worker.open("rb") as f:
        header = f.read(64)
        if (
            len(header) != 64
            or header[:7] != b"\x7fELF\x02\x01\x01"
            or header[7] not in (0, 3)
            or int.from_bytes(header[16:18], "little") not in (2, 3)
            or header[18:20] != b"\x3e\x00"
        ):
            raise ValueError(
                "WSL package requires an x86-64 little-endian Linux ELF executable"
            )
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as binary:
            missing = [m.decode() for m in MARKERS if binary.find(m) < 0]
            if missing:
                raise ValueError(
                    "Linux worker lacks desktop RPC commands: " + ", ".join(missing)
                )
    pinned = subprocess.check_output(
        ["git", "rev-parse", "HEAD:native/runtime"], cwd=root, text=True
    ).strip()
    return {
        "schema": 1,
        "sdk_commit": pinned,
        "arch": "x86_64",
        "worker_sha256": digest(worker),
        "patch_sha256": {
            p: digest(root / "native/patches" / p) for p in COMMON_PATCHES
        },
    }


def receipt_path(worker):
    return worker.with_name(worker.name + ".wsl.json")


def write_receipt(root, worker, source):
    """Called with the successful build's actual SDK source directory and output binary."""
    meta = expected(root, worker)
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=source, text=True
    ).strip()
    if revision != meta["sdk_commit"]:
        raise ValueError("The Linux worker build used a different SDK revision")
    # Compare patched files, including files introduced but left untracked by git apply.
    with tempfile.TemporaryDirectory(prefix="pi-wsl-patch-check-") as temp:
        index = Path(temp) / "index"
        env = {**os.environ, "GIT_INDEX_FILE": str(index)}

        def git(*args):
            return subprocess.check_output(["git", *args], cwd=source, env=env)

        git("read-tree", revision)
        for patch in COMMON_PATCHES:
            git(
                "apply",
                "--cached",
                "--whitespace=error",
                str(root / "native/patches" / patch),
            )
        for name in git("diff", "--cached", "--name-only", "-z", revision).split(b"\0"):
            if not name:
                continue
            p = name.decode()
            if (source / p).read_bytes() != git("show", ":" + p):
                raise ValueError(f"Linux worker patch content differs in {p}")
    target = receipt_path(worker)
    with tempfile.NamedTemporaryFile(mode="w", dir=target.parent, delete=False) as tmp:
        json.dump(meta, tmp, indent=2, sort_keys=True)
        tmp.write("\n")
    os.replace(tmp.name, target)
    return target


def verify(root, worker):
    if json.loads(receipt_path(worker).read_text()) != expected(root, worker):
        raise ValueError(
            "The WSL worker receipt differs from this build's binary, pinned SDK or patches"
        )
    return worker


if __name__ == "__main__":
    import argparse

    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("worker", type=Path)
    p.add_argument(
        "--built-from", type=Path, help="SDK source used to build this Linux ELF"
    )
    args = p.parse_args()
    root = Path(__file__).resolve().parents[1]
    worker = args.worker.resolve()
    print(
        write_receipt(root, worker, args.built_from.resolve())
        if args.built_from
        else verify(root, worker)
    )
