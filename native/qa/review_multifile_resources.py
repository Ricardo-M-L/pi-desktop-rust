"""Verify and measure independent Git Review rows, bulk expansion, staging and unstaging on macOS."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import signal
import statistics
import subprocess
import tempfile
import time

from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, window
from review_resources import REFERENCE, git, record_display_state, wait_for
from rpc_turn import fixture_env, seed
from theme_studio import opened

DUAL, BETA, GAMMA = "a-dual.txt", "b-beta.txt", "c-gamma.txt"
ROWS = [
    ("Staged", DUAL, "PI_STAGED_START"),
    ("Unstaged", DUAL, "PI_WORKTREE_END"),
    ("Unstaged", BETA, "PI_BETA"),
    ("Unstaged", GAMMA, "PI_GAMMA"),
]
METRICS = ("cpu_seconds_including_reaped", "cpu_percent_one_core_including_reaped",
           "median_rss_mib", "peak_sampled_rss_mib", "median_footprint_mib", "peak_sampled_footprint_mib")


def fixture(project):
    base = {file.name: file.read_bytes() for file in project.iterdir()}
    base.update({DUAL: b"".join(f"context {n:02d}\n".encode() for n in range(14)), BETA: b"", GAMMA: b""})
    git(project, "init", "--quiet", "--object-format=sha1")
    for name, body in base.items():
        (project / name).write_bytes(body)
    git(project, "add", "--all")
    git(project, "commit", "--quiet", "-m", "Three reviewed files")
    initial = {**base, DUAL: b"PI_STAGED_START\n" + base[DUAL]}
    (project / DUAL).write_bytes(initial[DUAL])
    git(project, "add", "--", DUAL)
    working = {**initial, DUAL: initial[DUAL] + b"PI_WORKTREE_END\n", BETA: b"PI_BETA\n", GAMMA: b"PI_GAMMA\n"}
    for name, body in working.items():
        (project / name).write_bytes(body)
    intermediate = {**initial, DUAL: working[DUAL]}
    return base, initial, intermediate, working


def blob(body):
    return hashlib.sha1(b"blob " + str(len(body)).encode() + b"\0" + body).hexdigest()


def index_blobs(project):
    rows = git(project, "ls-files", "--stage", "-z").split(b"\0")
    result = {}
    for row in filter(None, rows):
        meta, name = row.split(b"\t", 1)
        mode, oid, stage = meta.split()
        assert (mode, stage) == (b"100644", b"0"), row
        result[os.fsdecode(name)] = oid.decode()
    return result


def verify(project, base, expected, working):
    assert index_blobs(project) == {name: blob(data) for name, data in expected.items()}
    assert set(git(project, "ls-tree", "--name-only", "-z", "HEAD").split(b"\0")[:-1]) == {os.fsencode(name) for name in base}
    for name, original in base.items():
        assert git(project, "show", f"HEAD:{name}") == original, name
        assert git(project, "show", f":{name}") == expected[name], name
    files = {path.name: path.read_bytes() for path in project.iterdir() if path.name != ".git"}
    assert files == working
    return index_blobs(project)


def scenario(action, check_index):
    action("open")
    action("bulk", visible=True)
    for scope, name, marker in ROWS:
        action("verify", scope=scope, name=name, marker=marker, visible=True)
    action("bulk", visible=False)
    for scope, name, marker in ROWS:
        action("verify", scope=scope, name=name, marker=marker, visible=False)
    # Open both copies of a path and collapse only its index-side diff.
    for scope, name, marker in ROWS[:2]:
        action("row", scope=scope, name=name)
        # The asynchronous first diff changes the position of the next header.
        # Wait for each expanded body before hitting another file.
        action("verify", scope=scope, name=name, marker=marker, visible=True)
    action("verify", scope="Staged", name=DUAL, marker=ROWS[0][2], visible=True)
    action("row", scope="Staged", name=DUAL)
    action("verify", scope="Staged", name=DUAL, marker=ROWS[0][2], visible=False)
    action("verify", scope="Unstaged", name=DUAL, marker=ROWS[1][2], visible=True)
    action("bulk", visible=True)
    action("verify", scope="Staged", name=DUAL, marker=ROWS[0][2], visible=True)
    action("hunk", scope="Unstaged", name=DUAL, index=1)
    check_index("staged")
    action("verify", scope="Staged", name=DUAL, marker=ROWS[1][2], visible=True)
    action("hunk", scope="Staged", name=DUAL, index=2)
    check_index("restored")
    for scope, name, marker in ROWS:
        action("verify", scope=scope, name=name, marker=marker, visible=True)


def native_input(app, log):
    def fresh(label, visible):
        offset = log.stat().st_size
        expected = f"PI_TARGET_CURRENT {label} {str(visible).lower()}".encode()
        if visible:
            send(app, "REVEAL " + label)
        def matches():
            send(app, "TARGET_CURRENT " + label)
            with log.open("rb") as src:
                src.seek(offset)
                return expected in src.read().splitlines()
        wait_for(matches, app, f"Current layout expected {visible} for {label}", log, 8)

    def click(label):
        fresh(label, True)
        send(app, "CLICK " + label)

    def act(action, *, scope=None, name=None, marker=None, index=None, visible=None):
        if action == "open":
            click("Review changes")
            click("Review scope Git")
        elif action == "bulk":
            click("Review expand all" if visible else "Review collapse all")
            fresh("Review collapse all" if visible else "Review expand all", True)
        elif action == "row":
            click(f"Review {scope} {name}")
        elif action == "hunk":
            click(f"Review {scope} {name} hunk {index}")
        elif action == "verify":
            if visible:
                # Egui creates diff lines only in view. Reveal the file header first
                # so offscreen expanded files are loaded before querying a line.
                fresh(f"Review {scope} {name}", True)
            fresh(f"Review {scope} {name} line +{marker}", visible)
        else:
            raise ValueError(action)
    return act


@contextmanager
def reference(home, agent, profile, project, driver_script="review_multifile_reference.cjs"):
    log = home / "electron.log"
    env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    binary = ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
    args = [binary, ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US",
            "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"]
    with log.open("w") as output:
        app = subprocess.Popen(args, cwd=project, env=env, stdout=output, stderr=output, start_new_session=True)
        try:
            wait_for(lambda: window(app.pid), app, "Missing upstream window", log)
            driver = subprocess.Popen(["node", ROOT / "native/qa" / driver_script, profile],
                                      cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=output, text=True)
            try:
                reference_line(driver, "READY", log)
                def act(action, **kw):
                    send(driver, json.dumps({"action": action, **kw}))
                    reference_line(driver, "DONE", log)
                yield app, log, act
            finally:
                if driver.poll() is None:
                    driver.terminate()
                driver.wait(timeout=5)
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                app.wait(timeout=10)


def set_window(profile, geometry=None):
    config = profile / "pi-desktop.json"
    settings = json.loads(config.read_text())
    if geometry is None:
        settings["windowBounds"] = {"width": 1280, "height": 948}
    else:
        settings["windowBounds"] = {key.lower(): int(value) for key, value in geometry.items()}
    config.write_text(json.dumps(settings))


def display(bounds):
    import Quartz as q
    center = q.CGPointMake(bounds["X"] + bounds["Width"] / 2, bounds["Y"] + bounds["Height"] / 2)
    err, displays, count = q.CGGetDisplaysWithPoint(center, 1, None, None)
    assert err == 0 and count, f"No display contains window {bounds}"
    screen = displays[0]
    mode = q.CGDisplayCopyDisplayMode(screen)
    return {"display_id": screen, "width_points": q.CGDisplayModeGetWidth(mode),
            "height_points": q.CGDisplayModeGetHeight(mode), "physical_pixels_wide": q.CGDisplayModeGetPixelWidth(mode),
            "physical_pixels_high": q.CGDisplayModeGetPixelHeight(mode), "refresh_hz": q.CGDisplayModeGetRefreshRate(mode)}


def native_geometry(binary, worker):
    # When no explicit outer box is supplied, use the stable location of a probe window.
    with tempfile.TemporaryDirectory(prefix="pi-review-geometry-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        set_window(profile)
        with opened(binary, home, project, agent, profile, None,
                    env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (app, log):
            target(app, log, "Review changes")
            last, since = None, time.monotonic()
            def settled():
                nonlocal last, since
                bounds = window(app.pid)
                if not bounds or bounds != last:
                    last, since = bounds, time.monotonic()
                    return None
                # Ignore the macOS window-opening animation and its transient border.
                if bounds["Width"] == 1280 and time.monotonic() - since >= .35:
                    return bounds
                return None
            return wait_for(settled, app, "Native reference geometry did not settle", log, 5)


def run(kind, home, binary, worker, warmup, seconds, settle, geometry):
    agent, project, profile = seed(home, 1)
    set_window(profile, geometry)
    base, original, staged, working = fixture(project)
    receipts = {"initial": verify(project, base, original, working)}

    def measure(app, log, actions):
        def check_index(phase):
            expected = staged if phase == "staged" else original
            hashes = {name: blob(data) for name, data in expected.items()}
            wait_for(lambda: index_blobs(project) == hashes, app, f"Index mismatch for {phase}", log, 8)
            receipts[phase] = verify(project, base, expected, working)
        if geometry:
            def placed():
                actual = window(app.pid)
                return actual if actual == geometry and display(actual) == display(geometry) else None
            bounds = wait_for(placed, app, f"{kind} window did not reach {geometry}", log, 8)
        else:
            bounds = window(app.pid)
        time.sleep(warmup)
        actual = window(app.pid)
        assert actual == bounds, (kind, actual, bounds)
        screen = display(bounds)
        _, active = sample(app.pid, lambda: scenario(actions, check_index), seconds)
        active["verified_roundtrip_s"] = active.pop("visible_reply_s")
        _, settled = sample(app.pid, lambda: None, settle)
        settled.pop("visible_reply_s")
        final_bounds = window(app.pid)
        assert final_bounds == bounds and display(final_bounds) == screen, (kind, bounds, final_bounds)
        assert receipts["initial"] == receipts["restored"] != receipts["staged"]
        return {"app": kind, "window": bounds, "display": screen, "index_blobs": receipts,
                "head_blobs": {name: blob(data) for name, data in base.items()},
                "worktree_blobs": {name: blob(data) for name, data in working.items()}, "active": active, "settled": settled}

    if kind == "electron":
        with reference(home, agent, profile, project) as (app, log, actions):
            return measure(app, log, actions)
    env = {"PI_DESKTOP_RUNTIME": str(worker), "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    with opened(binary, home, project, agent, profile, None, env_overrides=env) as (app, log):
        target(app, log, "Review changes")
        return measure(app, log, native_input(app, log))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--worker", type=Path)
    parser.add_argument("--source-manifest", type=Path)
    parser.add_argument("--app", choices=("electron", "rust", "both"), default="both")
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=9.)
    parser.add_argument("--settle", type=float, default=3.)
    parser.add_argument("--warmup", type=float, default=3.)
    parser.add_argument("--bounds", nargs=4, metavar=("X", "Y", "WIDTH", "HEIGHT"), type=int,
                        help="Saved outer window bounds in global Mac screen points. Both profiles receive the same values.")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin" or min(args.pairs, args.seconds, args.settle) <= 0 or args.warmup < 0:
        parser.error("Requires macOS, positive durations and a positive run count")
    binary = args.binary and args.binary.resolve()
    worker = args.worker and args.worker.resolve()
    if args.app != "electron" and (not binary or not worker or not args.source_manifest):
        parser.error("Provide --binary, --worker and --source-manifest for a native run")
    manifest = json.loads(args.source_manifest.read_text()) if args.source_manifest else None
    if binary and manifest and manifest["binary_sha256"] != file_digest(binary):
        parser.error("Native executable differs from source manifest")
    report = {"reference": REFERENCE, "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
              "reference_renderer_sha256": {path.name: file_digest(path) for path in sorted((ROOT / "out/renderer/assets").glob("index-*.js"))},
              "reference_worker_sha256": file_digest(ROOT / "out/main/worker.mjs"),
              "native_source": manifest, "native_worker_sha256": file_digest(worker) if worker else None,
              "host": platform.platform(), "sample_interval_s": .25, "warmup_s": args.warmup,
              "active_s": args.seconds, "settle_s": args.settle, "fixture": {"changed_files": 3, "staged_and_unstaged_rows": 4,
              "hunks_staged": 1, "hunks_unstaged": 1, "restored_index": True},
              "method": "Manual and bulk expansion, clipped visible marker checks, staged and unstaged hunks. Git objects and working files verified from a sibling process. CPU includes descendants and reaped children. RSS can double count shared pages. Footprint and RSS are sampled every 250 ms. Peaks between samples can be missed.",
              "runs": []}
    if args.bounds:
        geometry = dict(zip(("X", "Y", "Width", "Height"), args.bounds))
        if min(geometry["Width"], geometry["Height"]) < 420:
            parser.error("The selected window bounds must fit the desktop client")
    else:
        geometry = native_geometry(binary, worker) if binary else None
    report["target_outer_geometry"] = geometry
    report["geometry_method"] = "Both profiles contain the same saved x, y, width and height. Every run must restore those exact outer bounds and physical display before and after warm-up and at the end of the sample. An explicit box can be supplied, otherwise an unmeasured probe sets the target."
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        order = (["electron", "rust"] if pair % 2 == 0 else ["rust", "electron"]) if args.app == "both" else [args.app]
        for kind in order:
            with tempfile.TemporaryDirectory(prefix="pi-review-multi-") as tmp:
                row = run(kind, Path(tmp).resolve(), binary, worker, args.warmup, args.seconds, args.settle, geometry)
            report["runs"].append(row)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(kind, row["active"]["verified_roundtrip_s"], row["active"]["median_footprint_mib"], flush=True)
    assert len({json.dumps(row["index_blobs"], sort_keys=True) for row in report["runs"]}) == 1
    assert len({json.dumps(row["display"], sort_keys=True) for row in report["runs"]}) == 1
    report["medians"] = {app: {phase: {key: statistics.median(row[phase][key] for row in report["runs"] if row["app"] == app)
                                        for key in METRICS} for phase in ("active", "settled")}
                         for app in sorted({row["app"] for row in report["runs"]})}
    for app, phases in report["medians"].items():
        phases["active"]["verified_roundtrip_s"] = statistics.median(
            row["active"]["verified_roundtrip_s"] for row in report["runs"] if row["app"] == app)
    report["interaction_timing"] = "The round-trip clock includes driver queries, scrolling, actual GUI operations and independent Git verification. The drivers use different input and visibility APIs."
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
