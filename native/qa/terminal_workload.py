"""Deterministic display workload for both native and Electron integrated terminals."""
from pathlib import Path
import sys
import time


def main(rows_per_batch=64):
    for batch in range(32):
        lines = []
        for column in range(rows_per_batch):
            index = batch * rows_per_batch + column
            lines.append(f"\x1b[38;5;{16+index%216}mrow {index:04d}  project file change\x1b[0m\n")
        sys.stdout.write("".join(lines))
        sys.stdout.flush()
        time.sleep(0.06)
    count = 32 * rows_per_batch
    print(f"PI_TERMINAL_FRAME_{count}", flush=True)
    Path("native-qa-terminal.done").write_text(f"{count}\n")


if __name__ == "__main__":
    main()
