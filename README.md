# Pi Desktop Rust

English · [简体中文](README.zh-CN.md)

A community desktop client for the Pi coding agent, ported from [justhil/pi-app](https://github.com/justhil/pi-app). The interface is written in Rust with egui/eframe. Each active conversation runs in a separate Rust worker, so you can leave one reply streaming while you work in another session. The desktop reads Pi CLI sessions and settings from `~/.pi/agent`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="native/qa/results/extension-widgets-7cb1a7fd94c3/widgets-dark.png">
  <img src="native/qa/results/extension-widgets-7cb1a7fd94c3/widgets-light.png" alt="The Rust desktop with a project conversation, a task list above the composer and a panel for opening files or tools." width="100%">
</picture>

## Install on Apple Silicon

Download the [macOS disk image](https://github.com/Ricardo-M-L/pi-desktop-rust/releases/download/rust-v0.8.1-preview.2/pi-Desktop-Rust-0.8.1-arm64.dmg), open it, and drag **pi Desktop** to **Applications**. Launch it from Applications and choose **Open folder**. This preview is signed with Developer ID and notarized by Apple. The [release page](https://github.com/Ricardo-M-L/pi-desktop-rust/releases/tag/rust-v0.8.1-preview.2) also includes a ZIP, SHA-256 checksums and the installation test report.

## Build and open a project

Apple Silicon macOS is the best-tested build platform. Install Git, Python 3, stable Rust with Cargo, and the Xcode Command Line Tools. The build script fetches the pinned Pi runtime and builds both executables.

```sh
git clone https://github.com/Ricardo-M-L/pi-desktop-rust.git
cd pi-desktop-rust
python3 native/build.py --app
open "target/release/pi Desktop.app"
```

Choose **Open folder** and select a project. If you already use Pi CLI, open one of its saved sessions from the sidebar. For a new setup, configure a provider in **Settings → Models** and select a model in the composer. **Settings → Appearance → Follow system** switches the running window between light and dark.

To launch a specific project from a terminal, run `target/release/pi-desktop --project "/path/to/project"`. The `--agent-dir` and `--data-dir` options let you try a separate Pi profile and desktop configuration.

## What you can use

- **Conversations** — Stream and stop replies, queue follow-ups, reopen history, fork a conversation, or rewind to an earlier prompt.
- **Code review** — Inspect working-tree and staged changes, stage individual hunks, and attach line comments to a prompt.
- **Workspace** — Browse files, preview Markdown and images, and use split terminals alongside the conversation. Open the command palette with ⌘K on macOS or Ctrl+K on Linux and Windows.

## Connect an Android phone

On the same local network, select the computer’s Wi-Fi or Ethernet address in **Settings → Mobile** and enable mobile access. **Pi Remote** creates a private, single-use code for the Android companion’s scanner. **WeChat / browser** shows a separate QR code for a local setup guide. If an embedded browser cannot reach it, open the displayed address in your phone’s browser. The guide contains no pairing credential.

## Platform status

| Platform | What has been tested |
| --- | --- |
| macOS Apple Silicon | Native application bundle, real worker sessions and desktop tests. The published preview is signed and notarized. Local development builds use an ad-hoc signature. |
| Debian Linux | ARM64 and x86-64 packages have been installed and tested. The build script provides `--linux-deb` and `--linux-appimage`. |
| Windows x64 | Installer and portable builds have been exercised under Wine. Native Windows and WSL verification is still pending. |

The upstream Electron application is kept in the tree as a behavioral reference. Extension compatibility, cloud provider sign-in and some platform integrations are still being verified. See the [feature and platform status](native/README.md#port-status) and the [Android companion guide](native/qa/MOBILE.md#rust-android-companion).

## Tests and performance

Run `python3 native/qa/check.py` from the repository root with Node.js on PATH. It builds the native client and worker, runs the Rust tests, and exercises file access, session recovery and an MCP tool against local fixtures.

In one Apple M2 Pro benchmark, four terminal sessions each printed 4,096 lines of ANSI output. Across three alternating pairs, the median process-tree physical footprint was **211 MiB** for Rust and **566 MiB** for Electron. CPU use during the same nine-second workload was **4.64%** and **14.79%** of one core, respectively. [Method and per-run measurements](native/qa/results/terminal-tabs-49e5fbfe1c8e/resources.json)

## Credits and license

The port uses [justhil/pi-app at 3bad5f95](https://github.com/justhil/pi-app/tree/3bad5f9527e94c8b7035b8144e3c5d25b6aff75a) as its desktop reference and builds its worker from [lassejlv/pi-rs at 55983736](https://github.com/lassejlv/pi-rs/tree/55983736a80235036c468132db99dfee40426c34). The repository retains the upstream copyright notice and [MIT license](LICENSE).
