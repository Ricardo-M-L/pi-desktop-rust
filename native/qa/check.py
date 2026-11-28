"""Run native tests, including real GUI and RPC provider flows."""
import os
import subprocess
import sys
from pathlib import Path

from rpc_turn import fixture_env

ROOT=Path(__file__).resolve().parents[2]
def main():
    suffix=".exe" if os.name=="nt" else ""
    worker=ROOT/"target/release"/("pi-runtime"+suffix)
    subprocess.run([sys.executable,"native/build.py"],cwd=ROOT,check=True)
    # GUI fixtures launch workers which discover provider credentials in the environment.
    # Keep builds on the selected toolchain while exercising only the local model fixture.
    env = fixture_env()
    env.update({key: os.environ[key] for key in ("CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN",
                "CARGO_TARGET_DIR", "RUSTC", "RUSTFLAGS", "SDKROOT", "DEVELOPER_DIR") if key in os.environ})
    env["PI_DESKTOP_RUNTIME"] = str(worker)
    subprocess.run(["cargo","test","--release","--locked","--","--include-ignored"],cwd=ROOT,env=env,check=True)
    subprocess.run([sys.executable,"native/qa/rpc_turn.py",str(worker)],cwd=ROOT,check=True)
if __name__=="__main__":main()
