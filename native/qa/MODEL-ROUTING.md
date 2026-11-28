# Model routing

Settings → Model routing edits the active agent directory’s `pi-desktop-routers.json`. Enabled rules appear under `router/<id>` in the model picker. A new rule selects an available classifier when possible. Leaving the classifier empty sends the first user request to the default model. The SDK stores the physical model and thinking level on the current session branch.

A classifier receives the latest user text and the configured branch criteria. Classification errors select the default model. Unless “Classify every message” is enabled, later user messages retain the branch’s choice. A successful `edit` or `write` can switch once to the after-edit model. Retries can use their own model. Compaction and other direct requests use the default model. Saving the settings refreshes running workers and the model picker.

## Local verification

Build the bundled worker with `python3 native/build.py --release`. The worker test launches a temporary profile and two chat models on one loopback HTTP service. It reads and writes the original-format file, exercises the SDK classifier protocol, prompts a real worker, inspects the recorded model in each request and the branch state in the session JSONL, and checks the local file created by the write tool.

```sh
python3 native/qa/model_routing.py --worker target/release/pi-runtime
```

The window test uses the ordinary Settings controls, opens the editor again in a second process and sends a chat through the native composer. Build the GUI with the input driver enabled first.

```sh
cargo build --release --locked --features qa-input --bin pi-desktop
/usr/bin/python3 native/qa/model_routing_window.py --binary target/release/pi-desktop --worker target/release/pi-runtime
/usr/bin/python3 native/qa/model_routing_graph.py --binary target/release/pi-desktop --worker target/release/pi-runtime --captures artifacts/native-qa/routing
```

The graph check records the direct and classified diagrams, checks the positions of their nodes and verifies the 16-point spacing of the rendered dot pattern. The window drivers use macOS CoreGraphics. The fixtures supply synthetic credentials and model responses.

## macOS resource comparison

Three alternating pairs opened fresh profiles, sent the same message through the visible composer and observed the first physical model write `notes.txt` and the second display its reply. Each run sampled the desktop and its descendants for eight seconds. The loopback model service and input driver were outside that process tree. Both sides recorded `plan` and `build` in their original-format session JSONL.

| Median across three runs | Rust | Electron |
| --- | ---: | ---: |
| CPU seconds, including reaped children | 0.341 | 2.125 |
| CPU as a percentage of one core | 4.22% | 26.32% |
| Median sampled RSS | 217.47 MiB | 1173.83 MiB |
| Median sampled physical footprint | 210.03 MiB | 715.92 MiB |
| Time until the reply was visible in the chat viewport | 0.795 s | 0.824 s |

The native GUI came from `3846008d` with release optimization and the QA input feature. The worker came from the signed app bundle for that revision. The reference ran Electron 43.7.7 and Pi SDK 1.0.2. RSS can count shared pages more than once. macOS reported a locked screen when the report finished. The visible-reply check observes each application's viewport. The JSON records the per-run values, process counts, source revisions and binary hashes. [Full samples](results/macos-model-routing-3846008d-2026-11-28.json)
