"""Drive the Rust GitHub dock against an isolated GraphQL server and local Git remote."""
import argparse
import http.server
import json
import subprocess
import tempfile
import threading
from pathlib import Path

from adapter_panels import choose
from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


REPO = "https://github.fixture.invalid/fixture/project"
PR = {"number": 17, "title": "Fix fixture checks", "headRefName": "topic", "baseRefName": "main",
      "state": "OPEN", "url": REPO + "/pull/17", "body": "## Regression\nFixture body.",
      "isDraft": False, "author": {"login": "qa"}, "mergeable": "CONFLICTING", "reviewDecision": "CHANGES_REQUESTED",
      "changedFiles": 2, "additions": 7, "deletions": 1, "labels": {"nodes": [{"name": "test"}]},
      "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE", "contexts": {"nodes": [
          {"__typename": "CheckRun", "name": "Unit tests", "title": "Assertion failed", "status": "COMPLETED", "conclusion": "FAILURE"},
          {"__typename": "StatusContext", "context": "Format", "state": "SUCCESS"}]}}}}]},
      "comments": {"totalCount": 1, "nodes": [{"author": {"login": "qa"}, "body": "Please rerun", "createdAt": "2026-11-28"}]},
      "reviews": {"nodes": []}}
ISSUE = {"number": 8, "title": "Fixture issue", "state": "OPEN", "url": REPO + "/issues/8", "body": "Implement the fixture.",
         "labels": {"nodes": [{"name": "bug"}]}, "author": {"login": "tester"}, "assignees": {"nodes": []}, "comments": {"totalCount": 1}}


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != "/graphql" or self.headers.get("Authorization") != "Bearer qa-fixture":
            self.send_error(403)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        query, variables = request["query"], request["variables"]
        self.server.requests.append(variables)
        if not query.startswith("query") or query.count("{") != query.count("}"):
            self.send_error(400)
            return
        if "viewer { login }" in query:
            result = {"viewer": {"login": "qa-user"}}
        elif "search(" in query:
            result = {"search": {"nodes": [ISSUE if "is:issue" in variables["q"] else PR]}}
        elif variables.get("number") == 17:
            result = {"repository": {"pullRequest": PR}}
        else:
            self.send_error(400)
            return
        body = json.dumps({"data": result}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def draft_contains(proc, log, needle):
    offset = log.stat().st_size

    def ready():
        send(proc, "ADAPTER_STATUS")
        with log.open("rb") as reader:
            reader.seek(offset)
            for line in reversed(reader.read().decode().splitlines()):
                if line.startswith("PI_ADAPTER "):
                    draft = json.loads(line[len("PI_ADAPTER "):]).get("draft") or ""
                    if needle in draft:
                        return draft
        return None

    return wait_for(ready, proc, "Missing GitHub prompt in composer: " + needle, log)


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-github-window-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        local_remote = home / "remote.git"

        def git(*args):
            return subprocess.check_output(["git", "-C", str(project), *args], text=True, stderr=subprocess.PIPE).strip()

        git("init", "-q", "-b", "main")
        git("add", "evidence.txt")
        git("-c", "user.name=QA", "-c", "user.email=qa@example.invalid", "commit", "-qm", "fixture")
        git("clone", "--bare", str(project), str(local_remote))
        git("remote", "add", "origin", REPO + ".git")
        fixture = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        fixture.requests = []
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        try:
            env = {"PI_DESKTOP_QA_GITHUB_URL": f"http://127.0.0.1:{fixture.server_port}/graphql"}
            with opened(binary, home, project, agent, profile, None, env_overrides=env) as (proc, log):
                click = lambda label: target(proc, log, label, click=True)
                choose(proc, log, "GitHub", first=True)
                click("GitHub item 17")
                wait_for(lambda: any(req.get("number") == 17 for req in fixture.requests), proc, "Missing PR detail query", log)
                click("GitHub fix checks")
                assert "Assertion failed" in draft_contains(proc, log, "失败的 CI Checks")
                click("GitHub resolve conflicts")
                assert REPO + "/pull/17" in draft_contains(proc, log, "合并冲突")
                click("GitHub work here")
                assert "Please rerun" in draft_contains(proc, log, "@qa")
                click("GitHub back")
                click("GitHub issues")
                click("GitHub state 2")
                click("GitHub involvement 2")
                edit_field(proc, log, "GitHub search", "fixture")
                wait_for(lambda: any("is:issue author:qa-user fixture sort:updated-desc" in r.get("q", "") for r in fixture.requests),
                         proc, "Missing GitHub query with all selected filters", log)
                click("GitHub item 8")
                click("GitHub work here")
                issue_prompt = draft_contains(proc, log, "GitHub Issue #8")
                assert "bug" in issue_prompt and ISSUE["body"] in issue_prompt
                # Point fetches at a real disposable bare repository before invoking the worktree button.
                git("remote", "set-url", "origin", str(local_remote))
                git("fetch", "-q", "origin")
                git("remote", "set-head", "origin", "main")
                click("GitHub worktree")
                created = home / "project.worktrees/issue-8"
                def activated():
                    value = json.loads((profile / "pi-desktop.json").read_text())
                    return value.get("currentProject") == str(created)
                wait_for(activated, proc, "GitHub handoff did not activate the created worktree", log)
                assert draft_contains(proc, log, ISSUE["body"]) == issue_prompt
                assert git("rev-parse", "issue-8") == git("rev-parse", "main")
            return {"graphql_requests": len(fixture.requests), "pr_fix": True, "pr_conflict": True,
                    "pull_request_and_issue_drafts": True, "issue_worktree": True, "query_filters": True}
        finally:
            fixture.shutdown()
            fixture.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
