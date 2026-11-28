"""Deterministic display workload for both native and Electron integrated terminals."""
from pathlib import Path
import sys
import time


def main():
    for batch in range(32):
        lines = []
        for column in range(64):
            index = batch * 64 + column
            lines.append(f"\x1b[38;5;{16+index%216}mrow {index:04d}  project file change\x1b[0m\n")
        sys.stdout.write("".join(lines))
        sys.stdout.flush()
        time.sleep(0.06)
    print("PI_TERMINAL_FRAME_2048", flush=True)
    Path("native-qa-terminal.done").write_text("2048\n")


if __name__ == "__main__":
    main()
