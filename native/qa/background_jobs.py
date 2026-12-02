"""Exercise the packaged background-terminal extension with the native RPC worker."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

from rpc_turn import Rpc, ScriptedModel, fixture_env, seed


def wait_for(probe, seconds=12):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(0.12)
    raise AssertionError(f"Timed out waiting for {probe.__name__}")


def check(worker, package):
    server = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-jobs-") as directory:
            root = Path(directory).resolve()
            agent, project, _ = seed(root, server.server_port)
            settings = agent / "settings.json"
            settings.write_text(json.dumps({**json.loads(settings.read_text()), "packages": [str(package)]}))
            scratch = root / "tmp"
            scratch.mkdir()
            env = dict(fixture_env(agent), HOME=str(root), TMPDIR=str(scratch))
            # exec preserves the fixture's PID. An explicit lifetime bounds a failed test.
            command = "printf 'native-job-start\\n'; echo $$ > fixture.pid; exec sleep 35"
            server.fixture_tool = ("background_run", {"command": command, "timeout": 40})
            rpc = Rpc(worker, agent, project, env=env)
            pid = None
            try:
                rpc.write(type="prompt", id="launch", message="Run the background test command.")
                event = rpc.until(lambda e: e.get("type") == "tool_execution_end" and e.get("toolName") == "background_run")
                assert not event.get("isError"), event
                snapshot = event["result"]["details"]
                task_id = snapshot["id"]
                log = Path(snapshot["outputPath"])
                assert snapshot["status"] == "running" and log.parent.name == "pi-background-terminal", snapshot

                def inspect():
                    return rpc.call("desktop_background_task", tool="background_status", taskId=task_id)["details"]

                def running_with_output():
                    task = inspect()
                    assert task["status"] == "running", task
                    return task if "native-job-start" in task.get("tail", "") else None

                live = wait_for(running_with_output)
                pid = int((project / "fixture.pid").read_text())
                os.kill(pid, 0)
                wait_for(lambda: log.exists() and b"native-job-start" in log.read_bytes())
                stopped = rpc.call("desktop_background_task", tool="background_kill", taskId=task_id)["details"]
                assert stopped["status"] in ("running", "killed"), stopped

                def process_gone():
                    try:
                        os.kill(pid, 0)
                        return False
                    except ProcessLookupError:
                        return True

                wait_for(process_gone)
                wait_for(lambda: inspect()["status"] == "killed")
                requests = len(server.requests)
                assert requests == 2, f"inspect/stop triggered extra provider requests: {requests}"
                return {"extension": json.loads((package / "package.json").read_text())["version"],
                        "workerStartedCommand": True, "liveOutputOnDisk": True, "inspectedLines": live["lineCount"],
                        "stopResult": "killed", "childProcessTerminated": True, "providerRequests": requests}
            finally:
                rpc.close()
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("package", type=Path)
    args = parser.parse_args()
    print(json.dumps(check(args.worker.resolve(), args.package.resolve()), indent=2))
