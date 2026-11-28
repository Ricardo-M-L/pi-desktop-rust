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
```

The window driver uses macOS CoreGraphics. The fixtures supply synthetic credentials and model responses.
