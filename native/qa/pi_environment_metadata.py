"""Verify read-only authentication metadata and the effective session directory."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from rpc_turn import Rpc, fixture_env, seed


def check(worker):
    with tempfile.TemporaryDirectory(prefix="pi-environment-metadata-") as temp:
        home = Path(temp).resolve()
        agent, project, _ = seed(home, 1)
        env = {
            **fixture_env(agent),
            **{
                key: str(home)
                for key in (
                    "HOME",
                    "USERPROFILE",
                    "APPDATA",
                    "LOCALAPPDATA",
                    "XDG_CONFIG_HOME",
                )
            },
            "ANTHROPIC_API_KEY": "synthetic-anthropic-value",
            "OPENAI_API_KEY": "synthetic-openai-value",
            "DEEPSEEK_API_KEY": "synthetic-deepseek-value",
            "GOOGLE_API_KEY": "synthetic-google-value",
            "GROQ_API_KEY": "",
        }
        auth = agent / "auth.json"
        sentinel = project / "metadata-command-ran"
        baseline_files = set(agent.iterdir())

        def environment(expected):
            result = subprocess.run(
                [worker, "--desktop-model-settings"],
                input=json.dumps({"operation": "environment"}),
                cwd=project,
                env=env,
                capture_output=True,
                text=True,
                check=True,
                timeout=15,
            )
            assert json.loads(result.stdout) == {"providers": sorted(expected)}, (
                result.stdout
            )
            assert not result.stderr.strip(), result.stderr
            assert not sentinel.exists()

        env_providers = {"anthropic", "openai", "deepseek", "google"}
        environment(env_providers)
        assert set(agent.iterdir()) == baseline_files and not auth.exists()
        original = json.dumps(
            {
                "openai": {"type": "api_key", "key": "synthetic-stored-secret"},
                "fixture-api": {
                    "type": "api_key",
                    "key": "!echo unexpected > metadata-command-ran",
                },
                "fixture-oauth": {"type": "oauth", "access": "synthetic-private-token"},
                "unsupported": {"type": "unknown", "key": "synthetic-ignored-secret"},
            }
        ).encode()
        auth.write_bytes(original)
        env["GROQ_API_KEY"] = "synthetic-groq-value"
        environment(env_providers | {"groq", "fixture-api", "fixture-oauth"})
        assert auth.read_bytes() == original and set(
            agent.iterdir()
        ) == baseline_files | {auth}
        auth.write_bytes(b"{")
        environment(env_providers | {"groq"})
        assert auth.read_bytes() == b"{"
        auth.unlink()

        settings = agent / "settings.json"
        wanted = home / "other-sessions"
        config = json.loads(settings.read_text())
        settings.write_text(json.dumps({**config, "sessionDir": str(wanted)}))
        rpc = Rpc(worker, agent, project, env=env)
        try:
            assert Path(rpc.call("desktop_pi_settings")["sessionDir"]) == wanted
        finally:
            rpc.close()
        return {
            "provider_ids_only": True,
            "no_missing_auth_file_or_lock_created": True,
            "existing_auth_unchanged": True,
            "configured_command_unexecuted": True,
            "malformed_auth_preserves_environment_providers": True,
            "session_directory_snapshot": True,
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(check(args.worker.resolve()), indent=2))
