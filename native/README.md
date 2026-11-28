# Native Pi Desktop

This is the in-progress Rust port of justhil/pi-app at Git commit 3bad5f9527e94c8b7035b8144e3c5d25b6aff75a. The Electron desktop, its tests and the Android client in this checkout provide the behavioral reference. The native desktop renders with egui and runs each active conversation in a separate Rust process. Its pinned Pi implementation is lassejlv/pi-rs at 55983736a80235036c468132db99dfee40426c34. DesktopSession requests in patches/desktop-session.patch use that implementation's session manager, settings manager and resource loader. The original desktop bundles the TypeScript Pi SDK. SDK version numbers and extension compatibility differ.

## Build and run

Run these commands at the repository root with Git, Python 3 and a current stable Rust toolchain. The end-to-end test reuses the upstream echo MCP fixture and requires Node on PATH. The build initializes the pinned submodule when necessary.

    python3 native/build.py
    target/release/pi-desktop --project /path/to/project

On macOS, `python3 native/build.py --app` produces the locally signed application at `target/release/pi Desktop.app`. Run `python3 native/build.py --mac-dist` to create a DMG, a ZIP and SHA-256 checksums in `target/release/dist`. The packager verifies both application signatures, extracts the ZIP, mounts the DMG read-only and checks the Applications shortcut. The packaged worker is required next to the desktop executable. The build on Apple Silicon uses the installed Command Line Tools. The macOS package uses an ad-hoc signature. Apple notarization and a Rust Android package are pending.

On Debian, run `python3 native/build.py --linux-deb` to build the GUI and worker for the host architecture and package them in `target/release/dist`. The Debian 13.8 ARM64 package at revision `a6a5a585` was installed in a clean VM. An X11 window test used an image-only clipboard, invoked the read tool through a local model, and checked the image and persisted reply. See the [test report](qa/results/debian-13-arm64-2026-11-28.json) and the [captured window](qa/results/debian-13-arm64-2026-11-28.png). Debian x64, Wayland desktop acceptance and testing on Microsoft Windows remain open.

The Windows x64 installer and portable executable from revision `f29727d4` passed install, launch and cleanup checks under Wine 10. The tests opened a real application window, used its packaged worker to read a fixture, and checked that uninstall preserved the user profile. See the [Windows package report](qa/results/windows-x64-installer-wine-2026-11-28.json).

The desktop reads the Pi CLI's local JSONL sessions and agent settings. Use --agent-dir, --data-dir, --project and --session to keep a test profile isolated. The bundled Rust worker can run JavaScript extensions through its embedded runtime. Existing extensions that customize Pi's terminal interface additionally depend on the desktop adapters.

## Verification

    python3 native/qa/check.py
    python3 native/qa/capture.py artifacts/native-qa/native-layout.png
    python3 native/qa/capture.py artifacts/native-qa/dock-split.png --right-dock split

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
| Conversation | Isolated workers with a capacity limit and idle reclamation, streaming, steering, queued follow-ups, restoring pending messages, stopping a turn, retry and persisted failure banners, expandable reasoning, tool calls and results, files and screenshots pasted at the selection with undo and redo, file tools, reopened history, on-demand embedded and local image thumbnails in saved conversations, filename and slash-command completion, native command routing and local model selection | Extension-driven interactions, supported providers and recovery under load |
| Session management | Project index, incremental JSONL scans, message copy, rewind during a turn, fork with the original draft preserved, grouped worktrees, pinned sessions, scoped search, collapsed session trees, branch navigation, v1 preview and migration, labels, clone, rename, workspace aliases, scoped session and worktree removal, HTML export, four-pane layouts with drag, resize, keyboard focus and restoration, configurable history windows and pointer/keyboard conversation navigation | accessibility and large-project acceptance across operating systems |
| Workspace | Tabbed and vertically split right panels with workspace recall, expandable project tree, filename search, tabbed image/Markdown/source previews, isolated interactive HTML previews, Markdown file references with line navigation, line citations, safe create/rename, Git status, diff, partial staging, branch switching with stash recovery, worktree creation/removal and turn/session filters, side-by-side diffs, persistent line comments and resizable PTY splits with ANSI colors, selection and scrollback search | Platform image formats and remaining terminal interaction parity |
| Desktop settings | Twelve upstream appearance presets, independent light and dark slots, local fonts and chat typography, preview and save, theme-string and JSON pack import/export, root CSS color and size overrides, per-mode background images with independently filtered panes and animated GIF, WebP, APNG and AVIF support, language selection, provider and model editing with SDK validation, model discovery, session defaults and per-model thinking levels, active tools, skills, prompt files, global and trusted-project MCP configuration with connection checks, a completion inbox with unread state, delay, privacy filters, quiet hours and independent popup windows, and indexed token/cost usage grouped by model, project, session, day and hour, with P50/P90 first-token latency, weighted output and generation throughput, and cache cost breakdowns | Cross-platform animated image acceptance, stylesheet snippets, advanced materials, provider login, system notification delivery on installed OS identities, runtime switching and per-project overrides |
| Canvas | Session-scoped tool enablement, background calls, pinned surfaces, single and grid layouts, live delegation trees, eight interactive UI blocks, watched Markdown, SVG and Mermaid, image galleries, original-file export, comparisons and quoting selected files, offline React/TSX prototypes in a system webview, on-demand JPEG capture of visible native surfaces, and first-use migration of the packaged Electron localStorage profile | Physical-device streaming and control, HTML subview capture and broader cross-platform visual acceptance |
| Extensions | SDK loading, interactive slash commands, native prompts, tool rendering and 43 bundled adapter declarations with project and user overrides | Dedicated adapter panels, widget interactions and full protocol coverage |
| Embedded browser | Lazy system webview with ordinary and private tabs, page navigation, search engines, page search and zoom, editable bookmarks and HTML import, downloads with collision-safe publication, and tab pinning | Additional profiles, browser settings, annotation, request diagnostics, agent interactions and platform acceptance |
| Additional clients and platforms | Local macOS application bundle, DMG and ZIP with Apple Silicon tests, installed Debian ARM64 package, Windows x64 installer and portable packages containing both native executables | Android remote client and pairing, WSL, Windows and additional Linux acceptance |
| Performance | Paired idle, browser navigation, image paste and file reads, Git hunk staging, 1,000-turn history navigation and 2,048-line integrated terminal scenarios on Apple Silicon | Repeat after each material feature addition, evaluate additional Git workloads, parallel workers and every supported platform |

Review reads the current Git index and worktree. Its Turn and Session scopes use paths from direct and nested codemode write, edit and insert calls on the selected conversation branch. Files touched by the agent can remain in these scopes after their diff disappears. Unrelated staged or unstaged files remain visible in the Git scope. The [two-turn window regression](qa/review_turn.py) checks the live panel while the provider is still running and again after reopening the saved session.

The model settings workload opened the settings window in a warmed app, renamed a provider and changed two model limits. Each run checked the saved file and the untouched second provider. On Apple Silicon, three alternating pairs at Rust revision `9786387e` used median single-core CPU of 4.20% for Rust and 11.63% for Electron. Median RSS was 154.62 and 722.84 MiB. Median physical footprint was 171.09 and 607.99 MiB. Median time to verified save was 0.580 and 0.521 seconds. The [paired samples](qa/results/macos-arm64-model-settings-2026-11-28.json) predate the models.dev catalogue changes.

The appearance regression opens Settings, applies Claude to both color modes, saves, restarts, and checks cancellation. To capture the native window with the same preset in an isolated profile, run either command.

    python3 native/qa/capture.py artifacts/native-qa/claude-light.png --preset claude --mode light
    python3 native/qa/capture.py artifacts/native-qa/claude-dark.png --preset claude --mode dark

The reference theme test uses a text-only selector for the icon that opens Settings. On the pinned macOS build the icon has the accessible name Settings. Using its button role and name allows the upstream light, dark and serif assertions to pass on the same build.

The paired browser workload opens the panel from an idle workspace and loads two local pages in succession. Each verifies CSS grid layout for 1,000 articles. On the Apple Silicon host the three-run median for Rust was 248.47 MiB RSS, 225.35 MiB physical footprint and 4.325% of one CPU core. The Electron medians were 795.09 MiB, 531.27 MiB and 6.783%. Rust used more CPU in the first pair. The Mac was screen-locked during this run, so the check measured layout completion. Visible animation needs a separate unlocked run. The native totals include its WebContent, Networking and GPU services attributed by Darwin process responsibility. The ordinary idle comparison measured a median 147.72 MiB RSS for Rust and 681.04 MiB for Electron with the browser closed. See the individual runs in native/qa/results.

The native browser test opens two loopback pages in a private WKWebView, reads their actual titles, finds three text matches, zooms, navigates history, switches tabs and verifies a downloaded file byte for byte. Native Linux X11 and Windows use child webviews. The Wayland backend uses a GTK window. Cross-platform browser acceptance remains pending.

The upstream macOS terminal scenario on this reference ran a shell and split panes. Its Control+Shift+W assertion retained two panes where the test expected one. The upstream README documents Command+W on macOS. Both cases belong in keyboard compatibility testing.


The image-paste comparison used a 384 × 256 PNG and an isolated local model server. Both editors received the same HTML clipboard fixture and caption. The first model request referred to the saved file. The model requested a read and received the original PNG bytes on its second request. The six runs verified the saved file, tool result and visible reply. On Apple Silicon the three-run medians were 213.91 MiB RSS, 206.38 MiB physical footprint and 2.31% single-core CPU for Rust, and 1186.80 MiB, 646.43 MiB and 20.95% for Electron. Each sample covered 12 seconds after warmup and excluded application startup, OS clipboard access and the model server. The screen was locked, so reply visibility was measured from viewport layout. See [individual samples](qa/results/macos-arm64-paste-image-2026-11-28.json) for the tested revisions and byte digests.

Native clipboard tests use a private, independently named macOS pasteboard. The chat editor preserves supported compressed images up to 8 MiB and writes images atomically under the desktop profile. The saved path remains available to Pi's file tools after sending. Startup cleanup removes stale generated files after seven days.


The Canvas table comparison used 2,000 rows. Both applications sorted ascending, sorted descending and paged forward. Each run checked the first visible cell at all four stages. On Apple Silicon the three-run median Rust and Electron results were 84.62 and 383.33 MiB RSS, 168.53 and 507.51 MiB physical footprint, and 1.14% and 4.84% of one CPU core. The measured interaction sequence took 0.520 and 0.472 seconds respectively, including the input drivers' polling. The window was screen-locked during sampling. See the [individual measurements and methodology](qa/results/macos-arm64-canvas-ui-block-2026-11-28.json).

The macOS Canvas prototype check opens a watched TSX document with nested imports in WKWebView. It exercises React state, rendered icons and computed styles, verifies that external resources stay blocked, and checks that static HTML remains readable with scripts disabled. The desktop compiles the document in Rust and loads the bundled React runtime only for a preview that requests it. Run [the prototype check](qa/canvas_prototype.py) with a QA-enabled native build.

The Windows x64 release worker completed 3,196 Windows path and file URL comparisons against Node 24.20.0 under Wine 10. A local model also requested a real file read over RPC and the response persisted to the isolated session. The installer and portable archive were each unpacked and their payloads compared with the input binaries. See the [Windows build and testing guide](qa/WINDOWS.md) for the separate Windows 10/11 desktop acceptance checks.
