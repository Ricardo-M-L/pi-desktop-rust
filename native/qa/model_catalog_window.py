"""Exercise the cached models.dev catalog in a real native Settings window on macOS."""

import argparse
import copy
import hashlib
import json
import os
import platform
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from models_resources import edit_field, setup, target
from review_resources import wait_for
from rpc_turn import fixture_env

from resources import window


def seed_catalog(agent, profile):
    path = agent / "models.json"
    local = json.loads(path.read_text())
    row = local["providers"]["qa-alpha"]["models"][0]
    row.update(name="My local name", contextWindow=32768)
    del row["maxTokens"]
    path.write_text(json.dumps(local))
    matched = {
        "id": "qa-model",
        "normalizedId": "qa-model",
        "name": "Alpha Atlas",
        "providerId": "qa-alpha",
        "providerName": "QA Alpha",
        "reasoning": True,
        "thinkingLevels": ["low", "high"],
        "input": ["text", "image"],
        "contextWindow": 196608,
        "maxTokens": 16384,
        "cost": {"input": 2, "output": 6, "cacheRead": 0, "cacheWrite": 0},
    }
    wrong = {
        **matched,
        "providerId": "qa-wrong",
        "name": "Wrong provider match",
        "contextWindow": 1024,
        "maxTokens": 128,
    }
    suggestion = {
        **matched,
        "id": "beacon-77",
        "normalizedId": "beacon-77",
        "name": "Navigation Star",
        "contextWindow": 98304,
        "maxTokens": 6144,
    }
    catalog = {
        "source": "models.dev",
        "updatedAt": int(time.time() * 1000),
        "stale": False,
        "providerCount": 2,
        "modelCount": 3,
        "models": [wrong, matched, suggestion],
    }
    (profile / "models-dev-catalog-cache.json").write_text(json.dumps(catalog))
    return local, matched, suggestion


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("This window verifier requires macOS CoreGraphics")
    with tempfile.TemporaryDirectory(prefix="pi-models-catalog-window-") as t:
        home = Path(t)
        agent, project, profile = setup(home)
        original, spec, suggestion = seed_catalog(agent, profile)
        path = agent / "models.json"
        cache = profile / "models-dev-catalog-cache.json"
        cache_hash = hashlib.sha256(cache.read_bytes()).hexdigest()
        env = {
            **fixture_env(agent),
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / ".config"),
            "PI_DESKTOP_RUNTIME": str(args.worker.resolve()),
            "PI_DESKTOP_QA_INPUT": "1",
            "PI_DESKTOP_QA_MODELS_DEV_URL": "http://127.0.0.1:1/api.json",
        }
        log = home / "app.log"
        with log.open("w") as out:
            proc = subprocess.Popen(
                [
                    args.binary.resolve(),
                    "--project",
                    project,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                ],
                cwd=project,
                env=env,
                stdin=subprocess.PIPE,
                stdout=out,
                stderr=out,
                text=True,
                start_new_session=True,
            )
            try:
                bounds = wait_for(
                    lambda: window(proc.pid), proc, "Native window absent", log
                )
                target(proc, log, "Settings", click=True)
                target(proc, log, "Settings Models", click=True)
                target(proc, log, "Models fill missing", click=True)
                target(proc, log, "Models Save", click=True)
                expected = copy.deepcopy(original)
                rows = expected["providers"]["qa-alpha"]["models"]
                row = rows[0]
                row.update(
                    maxTokens=spec["maxTokens"],
                    cost=spec["cost"],
                    thinkingLevelMap={"low": "low", "high": "high"},
                    input=spec["input"],
                )

                def saved(description):
                    wait_for(
                        lambda: json.loads(path.read_text()) == expected,
                        proc,
                        description,
                        log,
                        10,
                    )

                saved(
                    "Fill missing did not preserve the local name, window, and reasoning setting"
                )
                target(proc, log, "Models apply upstream", click=True)
                target(proc, log, "Models Save", click=True)
                row.update(
                    name=spec["name"],
                    contextWindow=spec["contextWindow"],
                    reasoning=True,
                )
                saved(
                    "Explicit synchronization did not apply the matching provider's metadata"
                )
                target(proc, log, "Models find", click=True)
                edit_field(proc, log, "Models suggestion filter", "Navigation Star")
                target(proc, log, "Models suggestion beacon-77", click=True)
                target(proc, log, "Models Save", click=True)
                rows.append(
                    {
                        **row,
                        "id": suggestion["id"],
                        "name": suggestion["name"],
                        "contextWindow": suggestion["contextWindow"],
                        "maxTokens": suggestion["maxTokens"],
                    }
                )
                saved(
                    "Adding a model by its upstream display name did not persist its full entry"
                )
                target(proc, log, "Models batch", click=True)
                edit_field(
                    proc,
                    log,
                    "Models batch IDs",
                    "beacon-77, manual-plain-a, manual-plain-a, manual-plain-b",
                )
                target(proc, log, "Models add batch", click=True)
                target(proc, log, "Models Save", click=True)
                for model_id in ("manual-plain-a", "manual-plain-b"):
                    rows.append({"id": model_id, "name": model_id, "input": ["text"]})
                saved(
                    "Batch entry did not skip previously configured and repeated model IDs"
                )
                assert hashlib.sha256(cache.read_bytes()).hexdigest() == cache_hash
                print(
                    json.dumps(
                        {
                            "window": bounds,
                            "same_id_provider_matched": True,
                            "missing_only_preserved_local_values": True,
                            "explicit_spec_applied": True,
                            "suggestion_found_by_display_name": suggestion["id"],
                            "unrelated_provider_preserved": True,
                            "batch_added_two_distinct_ids": True,
                            "fresh_cache_sha256_unchanged": cache_hash,
                        }
                    )
                )
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(proc.pid, signal.SIGKILL)
                        proc.wait()


if __name__ == "__main__":
    main()
