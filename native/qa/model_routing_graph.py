"""Check the actual positions of the native routing graph and capture both shapes on macOS."""

import argparse
import json
from pathlib import Path
import re
import tempfile

from model_routing import physical, setup
from models_resources import target
from paste_resources import send
from review_resources import wait_for
from resources import window
from settings_navigation import capture_window
from theme_studio import opened


def position(proc, log, name):
    offset = log.stat().st_size
    pattern = re.compile(
        rb"PI_TARGET " + re.escape(name.encode()) + rb" ([\d.]+) ([\d.]+)"
    )

    def lookup():
        send(proc, "TARGET " + name)
        with log.open("rb") as stream:
            stream.seek(offset)
            hits = pattern.findall(stream.read())
            return tuple(float(n) for n in hits[-1]) if hits else None

    return wait_for(lookup, proc, "Missing visible graph target " + name, log, 8)


def check_dot_spacing(path, bounds, fallback):
    """Sample unobstructed canvas to the right of the default node."""
    from collections import Counter
    from PIL import Image

    with Image.open(path) as png:
        scale = png.width / bounds["Width"]
        x, y = fallback
        patch = png.convert("RGB").crop(
            tuple(round(scale * n) for n in (x + 180, y - 6, x + 240, y + 40))
        )
    colors = Counter(patch.getdata())
    background = colors.most_common(1)[0][0]

    def ink(px):
        return max(abs(a - b) for a, b in zip(px, background)) > 4

    dots = {
        (x, y)
        for y in range(patch.height)
        for x in range(patch.width)
        if ink(patch.getpixel((x, y)))
    }
    assert (
        0.003 * patch.width * patch.height
        < len(dots)
        < 0.10 * patch.width * patch.height
    ), (len(dots), patch.size)
    period = round(scale * 16)
    for dx, dy in [(period, 0), (0, period)]:
        overlap = [
            (x + dx, y + dy) in dots
            for x, y in dots
            if x + dx < patch.width and y + dy < patch.height
        ]
        assert overlap and sum(overlap) / len(overlap) > 0.80, (
            dx,
            dy,
            sum(overlap),
            len(overlap),
        )


def run(binary, worker, captures):
    with tempfile.TemporaryDirectory(prefix="pi-routing-graph-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile, env = setup(home, 1)
        config = {
            "id": "auto",
            "name": "Auto",
            "classifier": "typesafe/jev-latest",
            "branches": [
                {"label": "plan", "criteria": "Design", **physical("mock/big", "high")},
                {
                    "label": "build",
                    "criteria": "Implement",
                    **physical("mock/scripted"),
                },
            ],
            "fallback": physical("mock/big"),
            "afterEdit": None,
            "retryOn": None,
        }
        (agent / "pi-desktop-routers.json").write_text(
            json.dumps({"routers": [config]})
        )
        env["PI_DESKTOP_RUNTIME"] = str(worker)
        with opened(binary, home, project, agent, profile, None, env_overrides=env) as (
            proc,
            log,
        ):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Model routing", click=True)
            source = lambda: position(proc, log, "Router graph input")
            mid = lambda: position(proc, log, "Router graph classifier")
            fallback = lambda: position(proc, log, "Router graph fallback")
            a, b, end = source(), mid(), fallback()
            branches = [
                position(proc, log, f"Router graph branch {i}") for i in range(2)
            ]
            assert a[0] < b[0] < end[0] and abs(a[1] - b[1]) <= 2.5, (a, b, end)
            assert (
                branches[0][1] < b[1] < end[1]
                and branches[0][1] < branches[1][1] < end[1]
            ), (b, branches, end)
            if captures:
                captures.mkdir(parents=True, exist_ok=True)
                capture_window(proc, log, captures / "classified.png")
            assert all(abs(x - end[0]) <= 2 for x, _ in branches), (branches, end)
            target(proc, log, "Router classifier", click=True)
            target(proc, log, "Router no classifier", click=True)

            def direct():
                a, b, end = source(), mid(), fallback()
                return (
                    (a, b, end)
                    if max(y for _, y in (a, b, end)) - min(y for _, y in (a, b, end))
                    <= 2.5
                    else None
                )

            a, b, end = wait_for(direct, proc, "Direct path did not align", log)
            assert a[0] < b[0] < end[0]
            left = position(proc, log, "Router afterEdit enabled")
            right = position(proc, log, "Router retryOn enabled")
            assert (
                left[0] < right[0] and abs(left[1] - right[1]) <= 2 and left[1] > end[1]
            ), (left, right, end)
            if captures:
                capture_window(proc, log, captures / "direct.png")
                check_dot_spacing(captures / "direct.png", window(proc.pid), end)
    print(
        "PASS: real window input, classifier and three aligned outgoing targets; direct path and paired optional controls"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--captures", type=Path)
    args = parser.parse_args()
    run(args.binary.resolve(), args.worker.resolve(), args.captures)
