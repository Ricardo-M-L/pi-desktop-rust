"""Run native tests, including real GUI and RPC provider flows."""
import os
import subprocess
import sys
from pathlib import Path

ROOT=Path(__file__).resolve().parents[2]
def main():
    suffix=".exe" if os.name=="nt" else ""
    worker=ROOT/"target/release"/("pi-runtime"+suffix)
    subprocess.run([sys.executable,"native/build.py"],cwd=ROOT,check=True)
    env={**os.environ,"PI_DESKTOP_RUNTIME":str(worker),"PI_SKIP_VERSION_CHECK":"1","PI_OFFLINE":"1","NO_PROXY":"127.0.0.1,localhost"}
    subprocess.run(["cargo","test","--release","--locked","--","--include-ignored"],cwd=ROOT,env=env,check=True)
    subprocess.run([sys.executable,"native/qa/rpc_turn.py",str(worker)],cwd=ROOT,check=True)
if __name__=="__main__":main()
