"""Compare raw PTY pointer and focus reports and terminal palettes in real app windows."""

import argparse
from io import BytesIO
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import Image, ImageCms
from capture import history
from paste_resources import send
from resources import ROOT, window
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import fixture_env, seed
from theme_studio import opened, state as theme_state

# A real foreground PTY program switches private modes and logs only the test input.
CHILD = r"""import json, os, select, tty
from pathlib import Path

tty.setraw(0)
stage = ""
while True:
    control = Path("next.json")
    if control.exists():
        request = json.loads(control.read_text())
        control.unlink()
        stage = request["stage"]
        # Reset the previous mode, then publish the new visible marker.
        out = "\x1b[?1004l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1l\x1b[?1049l"
        if stage == "history":
            out += "\x1b[2J\x1b[H" + "".join(
                "HISTORY_%05d\r\n" % n for n in range(10060)
            )
        out += request["mode"]
        if stage != "history":
            out += "\x1b[2J\x1b[H"
        out += "MODE_" + stage + "\r\n"
        # Four solid ANSI red, bright-red, RGB, and default swatches.
        for seq in ("41", "101", "48;2;42;92;123", "49"):
            out += "\x1b[" + seq + "m" + " " * 8
        out += "\x1b[0m\r\nword [hello-world] finish\r\n"
        os.write(1, out.encode())
        size = os.get_terminal_size()
        Path(stage + ".tmp").write_text(json.dumps([size.lines, size.columns]))
        os.replace(stage + ".tmp", stage + ".ready")
    if select.select([0], [], [], 0.025)[0]:
        data = os.read(0, 4096)
        if not data:
            break
        if stage:
            with open(stage + ".bytes", "ab", buffering=0) as sink:
                sink.write(data)
"""


def move(x, y):
    return ("move", x, y, "-", 0)


def event(kind, x, y, detail, bits=0):
    return (kind, x, y, detail, bits)


def sgr(seq):
    return seq.replace("ESC", "\x1b").encode()


# Coordinates here are one-based cells except for DEC 1016, which uses CSS pixels.
CASES = [
    (
        "vt200",
        "\x1b[?1000h\x1b[?1006h",
        [
            move(4, 3),
            event("down", 4, 3, "left"),
            event("up", 4, 3, "left"),
            event("down", 4, 3, "middle", 8),
            event("up", 4, 3, "middle", 8),
            event("down", 4, 3, "right"),
            event("up", 4, 3, "right"),
            event("wheel", 4, 3, 120),
            event("wheel", 4, 3, -120),
        ],
        sgr(
            "ESC[<0;4;3MESC[<0;4;3mESC[<9;4;3MESC[<9;4;3mESC[<2;4;3MESC[<2;4;3mESC[<64;4;3MESC[<65;4;3M"
        ),
    ),
    (
        "drag",
        "\x1b[?1002h\x1b[?1006h",
        [
            move(3, 2),
            event("down", 3, 2, "left"),
            move(5, 4),
            move(5.12, 4),
            move(6, 4),
            event("up", 6, 4, "left"),
            move(9, 5),
        ],
        sgr("ESC[<0;3;2MESC[<32;5;4MESC[<32;6;4MESC[<0;6;4m"),
    ),
    (
        "any",
        "\x1b[?1003h\x1b[?1006h",
        [move(2, 3), move(2.12, 3), move(4, 3)],
        sgr("ESC[<35;2;3MESC[<35;4;3M"),
    ),
    (
        "pixels",
        "\x1b[?1003h\x1b[?1016h",
        [
            move(27, 32),
            move(29, 32),
            event("down", 29, 32, "left"),
            event("up", 29, 32, "left"),
        ],
        sgr("ESC[<35;27;32MESC[<35;29;32MESC[<0;29;32MESC[<0;29;32m"),
    ),
    (
        "alternate",
        "\x1b[?1049h",
        [move(2, 2), event("wheel", 2, 2, 120), event("wheel", 2, 2, -120)],
        sgr("ESC[AESC[B"),
    ),
    (
        "cursor",
        "\x1b[?1049h\x1b[?1h",
        [move(2, 2), event("wheel", 2, 2, -120)],
        sgr("ESCOB"),
    ),
    (
        "idle",
        "",
        [move(3, 3), event("down", 3, 3, "left"), event("up", 3, 3, "left")],
        b"",
    ),
]


class Native:
    def __init__(self, proc, log, screen):
        self.proc, self.log, self.screen = proc, log, screen
        self.index = 0

    def status(self, label):
        offset = self.log.stat().st_size

        def observed():
            send(self.proc, "TERMINAL_STATUS " + label)
            with self.log.open("rb") as f:
                f.seek(offset)
                for line in reversed(f.read().splitlines()):
                    if line.startswith(b"PI_TERMINAL_STATE "):
                        data = json.loads(line.split(b" ", 1)[1])
                        if data["needle"] == label and len(data["panes"]) > self.index:
                            return data["panes"][self.index]

        return wait_for(observed, self.proc, "No terminal state", self.log)

    def marker(self, label, rows, cols):
        def ready():
            pane = self.status(label)
            return pane["geometry"] if pane["visibleText"] else None

        g = wait_for(ready, self.proc, "Marker missing: " + label, self.log)
        self.width = window(self.proc.pid)["Width"]
        x, y, w, h = g["rect"]
        return x + 10, y + 4, *g["cell"]

    def pointer(self, kind, x, y, detail, bits):
        send(self.proc, f"POINTER {kind} {x} {y} {detail} {bits}")

    def done(self):
        send(self.proc, "TYPE ~END~")

    def composer(self):
        send(self.proc, "FOCUS_PASTE_FIXTURE")

    def theme(self, mode):
        send(self.proc, "MAC_APPEARANCE " + mode)
        theme_state(self.proc, self.log, mode=mode)

    def capture(self, path):
        self.screen.unlink(missing_ok=True)
        send(self.proc, "CAPTURE_WINDOW")
        wait_for(
            lambda: (
                self.screen.is_file()
                and self.screen.read_bytes().endswith(b"IEND\xaeB`\x82")
            ),
            self.proc,
            "No rendered terminal screenshot",
            self.log,
        )
        path.write_bytes(self.screen.read_bytes())


class Electron:
    def __init__(self, proc, log):
        self.proc, self.log, self.n = proc, log, 0

    def command(self, op, **kwargs):
        self.n += 1
        start = self.log.stat().st_size
        send(self.proc, json.dumps(dict(op=op, id=self.n, **kwargs)))

        def reply():
            with self.log.open("rb") as f:
                f.seek(start)
                for line in f:
                    if line.startswith(b"POINTER_ACK "):
                        answer = json.loads(line.split(b" ", 1)[1])
                        if answer["id"] == self.n:
                            return answer

        return wait_for(reply, self.proc, "Electron failed " + op, self.log, 12)[
            "result"
        ]

    def marker(self, label, rows, cols):
        box = self.command("marker", label=label)
        self.width = box["viewportWidth"]
        return box["x"], box["y"], box["width"] / cols, box["height"] / rows

    def pointer(self, kind, x, y, detail, bits):
        self.command("pointer", kind=kind, x=x, y=y, detail=detail, bits=bits)

    def composer(self):
        self.command("composer")

    def done(self):
        self.command("done")

    def theme(self, mode):
        self.command("theme", mode=mode)

    def capture(self, path):
        self.command("capture", path=str(path))


@contextmanager
def client(kind, home, agent, project, profile, binary, worker):
    if kind == "rust":
        screen = home / "render.png"
        with opened(
            binary,
            home,
            project,
            agent,
            profile,
            history(project, agent),
            env_overrides={
                "PI_DESKTOP_RUNTIME": str(worker),
                "SHELL": "/bin/bash",
                "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen),
            },
        ) as (proc, log):
            send(proc, "TERMINAL python3 pointer_capture.py")
            yield Native(proc, log, screen)
    else:
        log = home / "electron.log"
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            SHELL="/bin/bash",
            PI_DESKTOP_E2E="1",
            PI_DESKTOP_E2E_PROJECT=str(project),
        )
        with log.open("w") as sink:
            proc = subprocess.Popen(
                [
                    "node",
                    str(ROOT / "native/qa/terminal_pointer_reference.cjs"),
                    str(home),
                ],
                cwd=ROOT,
                env=env,
                stdout=sink,
                stderr=sink,
                stdin=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            try:
                yield Electron(proc, log)
            finally:
                if proc.poll() is None:
                    send(proc, json.dumps({"op": "close"}))
                    proc.stdin.close()
                    try:
                        proc.wait(timeout=4)
                    except subprocess.TimeoutExpired:
                        import signal

                        os.killpg(proc.pid, signal.SIGKILL)
                        proc.wait(timeout=8)


def stage(app, project, name, mode):
    tmp = project / "next.tmp"
    tmp.write_text(json.dumps(dict(stage=name, mode=mode)))
    tmp.replace(project / "next.json")
    ready = project / (name + ".ready")
    wait_for(ready.exists, app.proc, "Missing PTY mode " + name, app.log, 16)
    return app.marker("MODE_" + name, *json.loads(ready.read_text()))


def send_pointer(app, geometry, operation, pixels=False):
    kind, col, row, detail, bits = operation
    x, y, cw, ch = geometry
    if pixels:
        x, y = x + col + 0.25, y + row + 0.25
    else:
        x, y = x + (col - 0.5) * cw, y + (row - 0.5) * ch
    app.pointer(kind, x, y, detail, bits)


def stream(app, project, name, expected):
    app.done()
    file = project / (name + ".bytes")

    def complete():
        return file.is_file() and file.read_bytes().endswith(b"~END~")

    wait_for(
        complete,
        app.proc,
        "PTY did not receive event delimiter during " + name,
        app.log,
        7,
    )
    got = file.read_bytes()[:-5]
    assert got == expected, (name, got, expected)
    return got.hex()


def local_selection(app, project):
    geometry = stage(app, project, "text", "")
    send_pointer(app, geometry, move(10, 3))
    for count, expected in [(2, "hello-world"), (3, "word [hello-world] finish")]:
        time.sleep(0.7)  # Start a fresh multi-click gesture.
        for _ in range(count):
            for action in ("down", "up"):
                send_pointer(app, geometry, event(action, 10, 3, "left"))
        wait_for(
            lambda: app.status("MODE_text")["selection"] == expected,
            app.proc,
            f"{count} clicks did not select {expected!r}",
            app.log,
            4,
        )
    return ["hello-world", "word [hello-world] finish"]


def scroll_history(app, project):
    stage(app, project, "history", "")
    pane = app.status("MODE_history")
    rows = pane["historyRows"]
    assert rows == 10000 and pane["scrollback"] == 0, pane
    left, top, width, height = pane["geometry"]["rect"]
    x = left + width - 7
    top, bottom = top + 5, top + height - 5
    for start, end, offset in [(bottom, top, rows), (top, bottom, 0)]:
        app.pointer("move", x, start, "-", 0)
        app.pointer("down", x, start, "left", 0)
        app.pointer("move", x, (start + end) / 2, "-", 0)
        app.pointer("move", x, end, "-", 0)
        app.pointer("up", x, end, "left", 0)

        def arrived():
            state = app.status("MODE_history")
            return state["scrollback"] == offset and state["visibleText"] == (
                offset == 0
            )

        wait_for(arrived, app.proc, f"Scrollbar did not reach {offset}", app.log, 5)
    return rows


def split_capture(app, project, output):
    mode = "\x1b[?1002h\x1b[?1006h"
    stage(app, project, "left", mode)
    right_dir = project / "right"
    right_dir.mkdir()
    current(app.proc, app.log, "Split terminal right", click=True)
    current(app.proc, app.log, "Terminal split profile bash:/bin/bash", click=True)
    current(app.proc, app.log, "Terminal pane 2")
    app.index = 1
    send(app.proc, "TYPE cd right && python3 ../pointer_capture.py")
    send(app.proc, "ENTER")
    right = stage(app, right_dir, "right", mode)
    app.index = 0
    left = app.marker("MODE_left", 0, 0)
    columns = app.status("MODE_left")["geometry"]["columns"]
    send_pointer(app, left, move(3, 3))
    send_pointer(app, left, event("down", 3, 3, "left"))
    send_pointer(app, right, move(5, 4))
    send_pointer(app, right, event("up", 5, 4, "left"))
    expected = sgr(f"ESC[<0;3;3MESC[<32;{columns};4MESC[<0;{columns};4m")
    log = project / "left.bytes"
    wait_for(
        lambda: log.is_file() and log.read_bytes() == expected,
        app.proc,
        "Cross-pane drag did not reach the originating PTY",
        app.log,
        5,
    )
    app.index = 1
    for action in ("down", "up"):
        send_pointer(app, right, event(action, 4, 3, "left"))
    right_bytes = stream(app, right_dir, "right", sgr("ESC[<0;4;3MESC[<0;4;3m"))
    app.capture(output / "rust-split-dark.png")
    return {
        "left": log.read_bytes().hex(),
        "right": right_bytes,
        "left_columns": columns,
    }


def run(kind, binary, worker, output):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-pointer-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 0)
        config = profile / "pi-desktop.json"
        data = json.loads(config.read_text())
        data["theme"] = "system"
        config.write_text(json.dumps(data))
        (project / "pointer_capture.py").write_text(CHILD)
        report = {}
        with client(kind, home, agent, project, profile, binary, worker) as app:
            for name, mode, events, expected in CASES:
                geometry = stage(app, project, name, mode)
                for item in events:
                    send_pointer(app, geometry, item, name == "pixels")
                report[name] = stream(app, project, name, expected)
            geometry = stage(app, project, "focus", "\x1b[?1004h")
            app.composer()
            send_pointer(app, geometry, move(4, 2))
            for action in ("down", "up"):
                send_pointer(app, geometry, event(action, 4, 2, "left"))
            report["focus"] = stream(app, project, "focus", sgr("ESC[IESC[OESC[I"))
            geometry = stage(app, project, "palette", "")
            # Separate the next single click from the preceding multi-click gesture.
            time.sleep(0.7)
            send_pointer(app, geometry, move(42, 6))
            for action in ("down", "up"):
                send_pointer(app, geometry, event(action, 42, 6, "left"))
            for mode in ("light", "dark"):
                app.theme(mode)
                file = output / f"{kind}-{mode}.png"
                app.capture(file)
                image = Image.open(file)
                if profile_bytes := image.info.get("icc_profile"):
                    # Chromium embeds the display profile. Compare in the sRGB space of CSS and egui.
                    source = ImageCms.ImageCmsProfile(BytesIO(profile_bytes))
                    image = ImageCms.profileToProfile(
                        image, source, ImageCms.createProfile("sRGB"), outputMode="RGB"
                    )
                else:
                    image = image.convert("RGB")
                expected = (
                    ("#cf222e", "#a40e26", "#2a5c7b", "#ffffff")
                    if mode == "light"
                    else ("#ff7b72", "#ffa198", "#2a5c7b", "#1f1f1f")
                )
                rgb = [tuple(bytes.fromhex(c[1:])) for c in expected]
                x, y, cw, ch = geometry
                scale = image.width / app.width
                observed = [
                    image.getpixel(
                        (round((x + col * cw) * scale), round((y + 1.5 * ch) * scale))
                    )
                    for col in (4, 12, 20, 28)
                ]
                assert all(
                    abs(a - b) <= 2
                    for left, right in zip(observed, rgb)
                    for a, b in zip(left, right)
                ), (kind, mode, observed, rgb)
                report["palette_" + mode] = [
                    "#" + bytes(value).hex() for value in observed
                ]
            if kind == "rust":
                report["local_selection"] = local_selection(app, project)
                report["retained_history_rows"] = scroll_history(app, project)
                report["scrollbar_round_trip"] = True
                report["split_capture"] = split_capture(app, project, output)
        return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary", "worker", "output"):
        parser.add_argument(name, type=lambda s: Path(s).resolve())
    parser.add_argument(
        "--client", choices=["rust", "electron", "both"], default="both"
    )
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    for key in ["rust", "electron"] if args.client == "both" else [args.client]:
        report = run(key, args.binary, args.worker, args.output)
        (args.output / f"{key}.json").write_text(json.dumps(report, indent=2) + "\n")
        print("PASS", key, flush=True)


if __name__ == "__main__":
    main()
