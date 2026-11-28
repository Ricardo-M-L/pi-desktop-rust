# Native Pi Desktop

This is the in-progress Rust port of justhil/pi-app at Git commit 3bad5f9527e94c8b7035b8144e3c5d25b6aff75a. The Electron desktop, its tests and the Android client in this checkout provide the behavioral reference. The native desktop renders with egui and runs each active conversation in a separate Rust process. Its pinned Pi implementation is lassejlv/pi-rs at 55983736a80235036c468132db99dfee40426c34. DesktopSession requests in patches/desktop-session.patch use that implementation's session manager, settings manager and resource loader. The original desktop bundles the TypeScript Pi SDK. SDK version numbers and extension compatibility differ.

## Build and run

Run these commands at the repository root with Git, Python 3 and a current stable Rust toolchain. The end-to-end test reuses the upstream echo MCP fixture and requires Node on PATH. The build initializes the pinned submodule when necessary.

    python3 native/build.py
    target/release/pi-desktop --project /path/to/project

On macOS, `python3 native/build.py --app` produces the locally signed application at `target/release/pi Desktop.app`. Run `python3 native/build.py --mac-dist` to create a DMG, a ZIP and SHA-256 checksums in `target/release/dist`. The packager verifies both application signatures, extracts the ZIP, mounts the DMG read-only and checks the Applications shortcut. The packaged worker is required next to the desktop executable. The build on Apple Silicon uses the installed Command Line Tools. Native Windows and Linux installers, Apple notarization and a Rust Android package are pending.

The desktop reads the Pi CLI's local JSONL sessions and agent settings. Use --agent-dir, --data-dir, --project and --session to keep a test profile isolated. The bundled Rust worker can run JavaScript extensions through its embedded runtime. Existing extensions that customize Pi's terminal interface additionally depend on the desktop adapters.

## Verification

    python3 native/qa/check.py
    python3 native/qa/capture.py artifacts/native-qa/native-layout.png

The first command uses disposable Git repositories, PTYs, Pi profiles and a local HTTP model fixture. It tests actual file reading and tool-result delivery, persisted sessions, graphical input, legacy session migration, resource reloading, model settings and discovery and invocation of a genuine stdio MCP tool through the model API. A graphical regression sends a prompt through a real worker, switches sessions, checks the background notification and opens it from the inbox. On macOS the separate notifications.py test minimizes a real window and operates the independent native popup. Cloud model providers, OAuth and the full upstream desktop test suite have separate acceptance requirements.

On macOS the resource comparison runs both real applications, alternating their order. It requires a built copy of the reference Electron app in out/ with matching Electron and better-sqlite3 dependencies. Build the separate test-input executable before the active scenario. Production builds omit the test input driver.

    cargo build --release --locked --features qa-input
    cp target/release/pi-desktop target/release/pi-desktop-qa
    python3 native/build.py
    /usr/bin/python3 native/qa/notifications.py
    python3 native/qa/browser.py
    python3 native/qa/html_preview.py --binary target/release/pi-desktop-qa
    python3 native/build.py --app
    /usr/bin/python3 native/qa/browser_resources.py --pairs 3 --seconds 15 --warmup 7 --output artifacts/native-qa/browser.json
    /usr/bin/python3 native/qa/resources.py --scenario idle --pairs 3 --seconds 15 --warmup 7 --output artifacts/native-qa/idle.json
    /usr/bin/python3 native/qa/resources.py --scenario turn --pairs 3 --seconds 15 --warmup 7 --output artifacts/native-qa/turn.json
    /usr/bin/python3 native/qa/resources.py --scenario terminal --pairs 3 --seconds 15 --warmup 7 --output artifacts/native-qa/terminal.json
    /usr/bin/python3 native/qa/resources.py --scenario history --pairs 3 --seconds 15 --warmup 7 --output artifacts/native-qa/history.json

The sampler verifies actual windows, measures the full visible descendant process tree and saves individual readings. The terminal scenario runs the same 2,048-line ANSI workload through the actual integrated terminals, verifies its file on disk and observes the final marker in both displayed terminal grids. The turn scenario sends the same prompt through each application's composer and checks that the second local model request includes the contents of the requested file. Both must persist the final assistant response. The history scenario writes the same 1,000-turn Pi session, opens it from each sidebar, verifies the last question, steps back through seven questions and jumps to the latest one. Each expected question must enter the visible scroll viewport. CPU is cumulative CPU time divided by observation time, in percent of one core. Sampling can miss very short-lived children. Summed RSS can count shared pages more than once. Darwin physical footprint is recorded separately.

## Port status

| Area | Working in the Rust desktop | Remaining acceptance work |
| --- | --- | --- |
| Conversation | Isolated workers with a capacity limit and idle reclamation, streaming, steering, queued follow-ups, restoring pending messages, stopping a turn, retry and persisted failure banners, expandable reasoning, tool calls and results, basic attachments, file tools, reopened history, on-demand image thumbnails, filename and slash-command completion, native command routing and local model selection | Editing pending items by index, extension-driven interactions, supported providers, recovery under load |
| Session management | Project index, incremental JSONL scans, message copy, rewind during a turn, fork with the original draft preserved, grouped worktrees, pinned sessions, scoped search, collapsed session trees, branch navigation, v1 preview and migration, labels, clone, rename, HTML export, four-pane layouts with drag, resize, keyboard focus and restoration, configurable history windows and pointer/keyboard conversation navigation | additional project and session menu actions |
| Workspace | Expandable project tree, filename search, tabbed image/Markdown/source previews, isolated interactive HTML previews, Markdown file references with line navigation, line citations, safe create/rename, Git status, diff, partial staging, branch switching with stash recovery, worktree creation/removal and turn/session filters, side-by-side diffs, persistent line comments and resizable PTY splits with ANSI colors, selection and scrollback search | Whole-turn Git capture, platform image formats and remaining terminal interaction parity |
| Desktop settings | Twelve upstream appearance presets, independent light and dark slots, local fonts and chat typography, preview and save, theme-string and JSON pack import/export, root CSS color and size overrides, per-mode background images with independently filtered panes, language selection, custom provider models, active tools, skills, prompt files, global and trusted-project MCP configuration with connection checks, a completion inbox with unread state, delay, privacy filters, quiet hours and independent popup windows, and indexed token/cost usage grouped by model, project, session, day and hour | Animated image coverage, stylesheet snippets, advanced materials, provider login, percentile and throughput reports, system notification delivery on installed OS identities, runtime switching and per-project overrides |
| Extensions | SDK loading, interactive slash commands, native prompts, tool rendering and 43 bundled adapter declarations with project and user overrides | Dedicated adapter panels, widget interactions and full protocol coverage |
| Embedded browser | Lazy system webview with ordinary and private tabs, page navigation, search engines, page search and zoom, editable bookmarks and HTML import, downloads with collision-safe publication, and tab pinning | Additional profiles, browser settings, annotation, request diagnostics, agent interactions and platform acceptance |
| Additional clients and platforms | Local macOS application bundle, DMG and ZIP with Apple Silicon tests | Android remote client and pairing, canvas, WSL, Windows and Linux acceptance |
| Performance | Paired idle, browser navigation, local file-tool, 1,000-turn history navigation and 2,048-line integrated terminal scenarios on Apple Silicon | Repeat after each material feature addition, evaluate Git-heavy projects, parallel workers and every supported platform |

The appearance regression opens Settings, applies Claude to both color modes, saves, restarts, and checks cancellation. To capture the native window with the same preset in an isolated profile, run either command.

    python3 native/qa/capture.py artifacts/native-qa/claude-light.png --preset claude --mode light
    python3 native/qa/capture.py artifacts/native-qa/claude-dark.png --preset claude --mode dark

The reference theme test uses a text-only selector for the icon that opens Settings. On the pinned macOS build the icon has the accessible name Settings. Using its button role and name allows the upstream light, dark and serif assertions to pass on the same build.

The paired browser workload opens the panel from an idle workspace and loads two local pages in succession. Each verifies CSS grid layout for 1,000 articles. On the Apple Silicon host the three-run median for Rust was 248.47 MiB RSS, 225.35 MiB physical footprint and 4.325% of one CPU core. The Electron medians were 795.09 MiB, 531.27 MiB and 6.783%. Rust used more CPU in the first pair. The Mac was screen-locked during this run, so the check measured layout completion. Visible animation needs a separate unlocked run. The native totals include its WebContent, Networking and GPU services attributed by Darwin process responsibility. The ordinary idle comparison measured a median 147.72 MiB RSS for Rust and 681.04 MiB for Electron with the browser closed. See the individual runs in native/qa/results.

The native browser test opens two loopback pages in a private WKWebView, reads their actual titles, finds three text matches, zooms, navigates history, switches tabs and verifies a downloaded file byte for byte. Native Linux X11 and Windows use child webviews. The Wayland backend uses a GTK window. Cross-platform browser acceptance remains pending.

The upstream macOS terminal scenario on this reference ran a shell and split panes. Its Control+Shift+W assertion retained two panes where the test expected one. The upstream README documents Command+W on macOS. Both cases belong in keyboard compatibility testing.
