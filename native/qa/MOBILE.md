# Android companion pairing

Open Settings → Mobile. For a phone on the same private network, select the desktop's LAN address before enabling access. The initial address is loopback. Create a pairing code, then tap **Scan to connect** in the Rust Android companion and point the camera at the desktop code. You can also open or paste the pairing link. Returning to the pairing page or putting the app in the background releases the camera. Each code expires after five minutes. Replacing a code invalidates the previous one.

The desktop implements the v1 companion handshake, encrypted host identification and heartbeat. A device appears online after it proves possession of its client key. Unpair disconnects active sessions for that device and denies subsequent connections. Forget removes the revoked device. Under Shared workspaces, select each project or linked Git worktree whose saved chats the paired phones may read. A new profile shares no projects. The phone can list allowed sessions, open the active branch and page through older turns. An open session list receives updates when a local worker starts or finishes, a saved session changes, or the desktop changes workspace sharing. A list may be scoped to one workspace. Unsubscribing ends updates on that connection. The desktop retains control over grants. An open conversation receives partial text, thinking, tool steps and completion from the desktop worker. Reopening with a valid cursor replays missed changes. An expired cursor requests a fresh snapshot. Removing the workspace grant clears its live content and ends the subscription. In Mobile settings, **Can send messages** controls each paired device. New pairings can send to explicitly shared sessions. Pairings saved by older Rust builds start read-only. Changing this setting takes effect on existing connections. Operators can send a prompt to a saved session, steer an active turn, queue a follow-up or stop generation. During generation, tap **Queued** to edit one pending message, remove it, or restore the whole queue. Recovered text appears above any unsent draft. Steering messages appear before follow-ups. Stop also returns queued text to the composer. Retrying the same message after a lost acknowledgment uses the original message ID.

In an operator session, tap **+** in the composer to choose files, select photos or open the device camera. Files appear above the message field. Once every attachment is ready, send them with a message or on their own. A failed upload stays in the draft with a retry button. Tap a posted filename to preview text or a photo thumbnail to see the larger image. Viewers can read files stored in the host's attachment directory. Only operators can add new files. Each file is limited to 10 MiB. The Android system picker and camera return through a Java NativeActivity callback. The Rust client owns the queue, transfer protocol, previews and interface.

Open **Review** in a shared conversation to inspect its Git working tree. Choose **This turn** for the latest turn, or tap a file under an earlier reply to inspect that turn’s edit and write operations. The list includes filenames, change status and line totals. Opening a file loads its numbered patch. Long-press a line and tap another to select a range. Save a comment and choose **Insert in message** to add its quoted lines to the draft. Operators can also choose **Generate commit** from the working-tree list to ask the agent to commit the changes. Read-only devices can browse both views.

Tap a message to read it full screen. An open reply updates as the answer arrives. **Copy all** copies the raw message, including Markdown. **Share** opens the Android system chooser. Long-press a message or tap **Actions** in the reader to see its available operations. When the session is idle, an operator can edit a saved prompt in the composer or choose **Rewind** to return to the point before that prompt. The confirmation shows how many later turns stay on the original branch. Use **Branches** to reopen a previous branch. Other connected viewers follow the change.

The desktop stores its own host key in the platform credential store, scoped to its native profile. Public device records and access preferences live in `native-mobile.json`. An unavailable credential store gives the running service a temporary identity, as indicated in the settings page. Existing device records survive this temporary session.

### Extension questions

Open the shared conversation to see a pending selection, confirmation, text field or editor. Operators can answer, skip, or leave the request open on the desktop. Viewers can follow the question. The first answer closes it on the other devices, and reconnecting restores the unanswered set. The session list shows the current question while the worker waits. Timed-out questions disappear automatically.

`native/qa/mobile_dialogs.py` runs an encrypted two-client exchange against a disposable desktop profile and the real extension worker. It checks an interactive slash command, desktop and phone replies, viewer permissions, expiry and reconnect. `native/qa/mobile_android_dialogs.py` drives the installed APK in English or Chinese with the Android keyboard. For performance comparisons use `resources.py --scenario mobile-questions` on macOS and `android_search_resources.py --scenario questions` on Android.

## Reproduce on macOS

Install the upstream Node dependencies and build the normal Rust worker using the instructions in [the native README](../README.md). Run the following commands from the repository root.

```sh
cargo test --locked --release --features qa-input --bin pi-desktop mobile::
cargo build --locked --release --features qa-input --bin pi-desktop
/usr/bin/python3 native/qa/mobile_pairing.py target/release/pi-desktop target/release/pi-runtime
```

The window test uses a temporary profile and loopback port, an ephemeral host key and the original Node protocol client. It decodes the displayed QR image from the native window and compares it with the copied link. It checks replacement, handshake, host identification, encrypted heartbeat, disconnect, reconnect, active revocation, forgetting and listener shutdown. The Rust tests use the shared Android/desktop crypto vectors and an in-memory credential store. For the read-only catalog acceptance test run `/usr/bin/python3 native/qa/mobile_library.py target/release/pi-desktop target/release/pi-runtime`. It creates a real isolated Git worktree and verifies approved sessions, saved tool activity, older pages, CLI workspace aliases, hidden worktrees and permission removal from an existing connection. Physical Android scanning and production OS credential-store recovery require separate acceptance.


Run `/usr/bin/python3 native/qa/mobile_library_watch.py target/release/pi-desktop target/release/pi-runtime` to exercise the original companion protocol client on two encrypted connections to a real desktop window. The test creates a chat through the desktop, waits for two requests to an isolated loopback model and checks the active and idle statuses. A CLI fixture deletes a saved session before the normal end-of-turn index refresh. The test verifies project filtering, withdrawal and restoration of sharing, unsubscribe and revocation across both connections. The Rust subscription test also exercises pending input and failed turns and checks that a disconnected feed does not scan its catalog or wake the GUI.

On 2026-11-28, all three window checks passed on macOS 27.2 arm64. Ten Rust mobile tests and the upstream gateway's 40 tests passed. The encrypted connection tests used the original Node client and a loopback provider. The verified QA executable SHA-256 was `a6e2b1b494ea99ef5cca5b3ba40cf3a2cb44e00595090fef44f35083b5024a10`, with worker `7a15c66b8da81a35be8253b24b59f07163b2cbefe4670c02521e288535c67cb7`.

## Rust Android companion

Run `/usr/bin/python3 native/qa/mobile_scanner_window.py DESKTOP RUNTIME MOBILE_LIB_TEST` on macOS to render a fresh pairing QR, feed its pixels into the Android client’s Rust decoder and request the project list over an authenticated connection. Build the mobile library test executable with `cargo test --release --manifest-path apps/mobile/rust/Cargo.toml --lib --no-run`.

For the Android camera lifecycle and performance comparison, run `/usr/bin/python3 native/qa/mobile_scanner_android.py UPSTREAM_APK RUST_APK OUTPUT --adb ADB --serial EMULATOR`. Use a disposable English-language API 30 AVD with `-camera-back emulated`. This check clears both app profiles, exercises camera permission and theme changes, and measures both foreground scanners over three alternating pairs.

The ARM64 APK opens shared projects, paginates saved conversations and displays tool output. An operator can select **New session** beside the project title. The phone shows the working directory and starts a desktop worker on first send. The list shows recent activity and highlights sessions waiting for input, running or failed. It follows new replies until the reader scrolls up. User prompts align to the right, and assistant replies render Markdown. Top-level fenced code samples have a copy action. Long-press a saved prompt and tap **Fork session** to open a separate conversation with the earlier history and the selected prompt ready to edit. The source conversation and its desktop selection stay intact. In a saved conversation, **Branches** shows the current branch, its last reply, turn count and update time. Other branches also show the first prompt after the split when it differs from the latest one. On first use, open the desktop pairing link on the phone or paste it into the pairing screen, then tap **Pair desktop**. Select a workspace in the desktop’s Mobile settings to make it visible. The phone reconnects on its next launch using an Android Keystore-wrapped device identity. The pairing screen offers English and Simplified Chinese. The UI follows the system light or dark setting while a conversation or tool is open.

From the repository root, install the Rust Android target and build with the Android NDK, SDK Build Tools supporting 16 KiB alignment, a platform JAR and your own signing keystore. Set `PI_APK_STORE_PASSWORD` in the build environment first.

```sh
rustup target add aarch64-linux-android
python3 apps/mobile/rust/package_android.py \
  --ndk "$ANDROID_NDK_ROOT" --build-tools "$ANDROID_BUILD_TOOLS" \
  --android-jar "$ANDROID_PLATFORM_JAR" --keystore "$ANDROID_KEYSTORE" \
  --alias "$ANDROID_KEY_ALIAS" --output target/android/pi-remote-arm64.apk
```

To repeat the installed-app check on macOS, use an Android ARM64 test emulator, Android platform tools and Tesseract with English and Simplified Chinese recognition data.

```sh
/usr/bin/python3 native/qa/mobile_android_window.py \
  target/release/pi-desktop target/release/pi-runtime target/android/pi-remote-arm64.apk \
  target/qa/android-window --serial "$ANDROID_EMULATOR_SERIAL"
```

The December 2 Android 11 emulator run used the installed Rust APK and a real Rust desktop process. It verified bilingual pairing, 25 saved turns, tool details, a live theme change, continuity of the device identity after process termination and visible withdrawal of a shared session. The host was reachable via the emulator's reverse loopback port. Physical-device networking and scanning remain unverified. [Verification report and phone screenshots](results/android-arm64-ui-d0e8df55cd9e)

The corresponding macOS desktop was also exercised in English, Simplified Chinese and a compact dark window. At 900 × 650 points, the right panel stays collapsed so the composer remains visible. [Desktop screenshots and window checks](results/macos-arm64-ui-screens-437ec8a4.json)

On the Apple M2 Pro, each scenario used three paired runs of Rust and the original Electron app. In an idle desktop window, median process-tree physical footprint was 173.49 MiB for Rust and 422.04 MiB for Electron. CPU utilization was 0.011% and 0.238% of one core respectively. In a 125 × 12 terminal rendering 2,048 ANSI lines, the corresponding active footprint was 199.92 MiB and 557.18 MiB. Active CPU was 2.91% and 14.72% of one core. [Idle measurements](results/macos-arm64-ui-idle-437ec8a4.json) · [Terminal measurements](results/macos-arm64-ui-terminal-437ec8a4.json)

The installed branch browser was checked against a shared session with two saved branches. The original Node client validates the complete Rust response against the upstream branch projector. The Android screen test opens the same list, returns to history and completes the permission-withdrawal and cold-launch checks. [Branch screen and verification report](results/android-arm64-branches-e8ce627b240f)

## Sending a turn from the companion

The idle composer keeps the message and Send side by side. During a run it shows Steer, Queue and Stop. Queued text is previewed above the editor. Long drafts scroll within the field. Both clients label fenced code with its language and copy the selected block, including internal blank lines.

Run the Android window check with `--live` to type a prompt, observe the streamed response, copy code to another app, queue a follow-up and recover its text after stopping.

To measure the desktop work for a mobile-authored turn on macOS, use the same authorized v1 client for both hosts. It opens a saved conversation, sends a prompt, receives the tool-backed reply and keeps its connection open for the whole sample. The provider and client run outside the desktop process tree.

```sh
/usr/bin/python3 native/qa/resources.py --scenario mobile-turn --pairs 3 --seconds 12 \
  --warmup 7 --binary target/release/pi-desktop --worker target/release/pi-runtime \
  --output target/qa/mobile-turn.json
```

## Live conversation acceptance

At revision `56784fbc136d`, the production macOS app rendered the Chinese desktop layouts, and the installed ARM64 APK received partial text before the local provider completed its response. The Android 11 emulator also copied a rendered shell command to the system clipboard and pasted it into a separate application. The original Node client exercised replay after disconnect, a live tool result longer than its preview, and sharing withdrawal while the provider was still running. [Screenshots and acceptance checks](results/mobile-timeline-56784fbc136d/verification.json)

The paired macOS resource test sends a prompt through the desktop and follows a tool call through completion. No phone is connected in this benchmark. [Three paired runs against Electron](results/mobile-timeline-56784fbc136d/macos-arm64-turn.json)

At revision `7fb9f6389274`, the signed local ARM64 APK passed 12 Android 11 emulator checks, including sending through the software keyboard, previewing a queued follow-up and restoring the draft on Stop. The macOS production app rendered the Chinese conversation in light and compact dark windows. Both archives launched independently. [Window captures and checks](results/mobile-control-7fb9f6389274/verification.json)

Three paired macOS runs of the mobile-turn scenario measured median desktop process-tree physical footprint of 163.16 MiB for Rust and 586.96 MiB for Electron. CPU was 4.10% and 13.59% of one core. Each of the six runs persisted its reply and made two model requests, including a real file read. [Paired measurements](results/mobile-control-7fb9f6389274/macos-arm64-mobile-turn.json)

The Android 11 emulator passed 14 installed-app checks at `566c99df78b1`, including opening a running session from the project list and creating a new session through the first saved reply. The phone, Node protocol client and isolated model exercised desktop revision `8abdd43b5231`. Unsent sessions stay in memory. [Device verification and screenshots](results/mobile-create-566c99df78b1/verification.json)

On Apple Silicon, three paired runs created a session, sent its first message and checked the file-tool reply. Median physical footprint was 162.35 MiB for Rust and 577.18 MiB for Electron. Median CPU usage was 4.14% and 13.66% of one core. The figures cover the desktop and its child processes. [Per-run samples](results/mobile-create-566c99df78b1/macos-arm64-mobile-create-turn.json)

The queue dialog supports touch editing, single-item removal and restoration of all pending text. Android 11 installed-app checks cover opening it during a running reply, editing a multi-line draft with the keyboard visible, switching themes and then finishing the same conversation. The desktop message menu follows the alignment of its message. [Android and macOS screenshots and verification](results/mobile-queue-68ae93768157/verification.json)

At desktop revision `ca25013230c7`, three paired Apple Silicon runs used the same protocol client to queue three messages, take the middle message, restore the other two, and finish a file-tool turn. Median desktop process-tree footprint was 163.30 MiB for Rust and 591.41 MiB for Electron. CPU use was 4.18% and 14.54% of one logical core. [All six measurement windows](results/mobile-queue-68ae93768157/macos-mobile-queue.json)

The Android sampler compares foreground, unpaired installs of both apps on a dedicated emulator. It clears the two package profiles, alternates launch order and samples proportional set size and process CPU ticks.

```sh
python3 native/qa/android_resources.py path/to/upstream.apk path/to/rust.apk target/android-idle/report.json \
  --adb path/to/adb --serial emulator-5554 --pairs 3 --seconds 12 --warmup 7
```

On the Android 11 ARM64 emulator the unpaired Rust screen used 25.44 MiB median PSS, compared with 58.39 MiB for the upstream v0.8.1 APK. The two builds each recorded zero CPU ticks during all three 12-second idle samples. The baseline release and the targeted upstream revision have the same Android source tree. [Android memory samples and CPU counters](results/mobile-queue-68ae93768157/android-unpaired.json)

The [installed Android navigation checks](results/mobile-navigation-3d4804c0b42e/verification.json) cover cancelling and confirming a rewind, restoring the selected prompt and reopening the original branch. The original encrypted client also exercises two simultaneous viewers, replay after reconnect, a cold historical session, an alternate turn, busy agents and permission withdrawal.

At revision `3d4804c0b42e`, [three paired macOS runs](results/mobile-navigation-3d4804c0b42e/macos-mobile-branch.json) completed a tool-backed send, rewind and return to the saved branch on each host. The median process-tree footprint was 163.74 MiB for Rust and 595.21 MiB for Electron. CPU accounted for 4.20% and 13.58% of one logical core. The [unpaired Android idle samples](results/mobile-navigation-3d4804c0b42e/android-unpaired.json) measured median PSS of 25.27 MiB for Rust and 57.53 MiB for the published v0.8.1 companion, with median CPU at zero for both. These measurements cover Apple Silicon and an Android 11 ARM64 emulator.

The [full-screen reader build](results/mobile-reader-56ca83ae50f2/verification.json) passed 18 installed checks on Android 11 ARM64. A live reply grew into a fenced code block while open, Android showed the original prompt in its share chooser, and a long press reopened message actions. The [light](results/mobile-reader-56ca83ae50f2/phone-reader-light-zh.png) and [dark](results/mobile-reader-56ca83ae50f2/phone-reader-dark-zh.png) captures show the installed Chinese reader. In [three alternating unpaired idle runs](results/mobile-reader-56ca83ae50f2/android-idle.json), median PSS was 25.13 MiB for this build and 57.05 MiB for the upstream APK. Both recorded zero CPU ticks in every 12-second sample.

At revision `c176ef644bf9`, a phone operator can fork a saved user message into its own conversation. The [19 installed-app checks](results/mobile-fork-c176ef644bf9/verification.json) exercise sending the recovered prompt. The [light menu](results/mobile-fork-c176ef644bf9/phone-fork-light-zh.png), [dark menu](results/mobile-fork-c176ef644bf9/phone-fork-dark-zh.png) and [edited draft with the software keyboard](results/mobile-fork-c176ef644bf9/phone-fork-keyboard-zh.png) show the Chinese Android UI. The original protocol client also checked ancestor history, metadata-only drafts, source file integrity and permission changes. The production [ZIP and DMG checks](results/mobile-fork-c176ef644bf9/archive-checks.json) cover both extracted apps and bundled workers.

In [three paired macOS runs](results/mobile-fork-c176ef644bf9/mobile-fork.json), each host completed a file-tool turn and forked the saved prompt. Median process-tree footprint was 161.78 MiB for Rust and 590.49 MiB for Electron. CPU including reaped children was 4.39% and 13.64% of one logical core. The [Android benchmark](results/mobile-fork-c176ef644bf9/android-idle.json) measures foreground idle at the unpaired screen. Median PSS was 25.18 MiB for Rust and 57.55 MiB for upstream.

Operators can rename a shared conversation from its pencil button or by holding the row. Saving updates the desktop title and subscribed lists on other devices. A running conversation keeps generating, and a draft retains its title when its first message is saved.

The [20 installed checks](results/mobile-rename-c03a8aac2019/verification.json) verify editing a saved CLI session and reopening it with its new title. The [session list](results/mobile-rename-c03a8aac2019/phone-sessions-light-zh.png) and [light](results/mobile-rename-c03a8aac2019/phone-rename-light-zh.png) and [dark](results/mobile-rename-c03a8aac2019/phone-rename-dark-zh.png) captures show the Chinese title editor with the system keyboard open.

In [three alternating macOS pairs](results/mobile-rename-c03a8aac2019/mobile-rename.json), each host renamed the saved session, ran a real file tool, renamed the session again and returned its history. Median process-tree footprint was 163.00 MiB for Rust and 580.26 MiB for Electron. CPU including reaped children was 4.42% and 14.53% of one core. On the [unpaired Android 11 screen](results/mobile-rename-c03a8aac2019/android-idle.json), median foreground PSS was 25.34 MiB for Rust and 57.79 MiB for the original APK. The [macOS ZIP and DMG checks](results/mobile-rename-c03a8aac2019/archive-checks.json) used fresh application extractions.

Search is available from the phone’s project picker and session list. A query matches the session title, first-message preview or project folder across shared worktrees. Opening a result preserves the query for the return trip. Project and session updates refresh the visible matches.

The [21 installed Android checks](results/mobile-search-c5da66779cd4/verification.json) include finding a session by its preview in another shared worktree, opening it and removing it from the current results when access is withdrawn. The [light](results/mobile-search-c5da66779cd4/phone-search-light-zh.png) and [dark](results/mobile-search-c5da66779cd4/phone-search-dark-zh.png) Chinese screens show the search field and matching sessions above the software keyboard.

In the [paired search benchmark](results/mobile-search-c5da66779cd4/search.json), both installed companions connected to equivalent Rust desktop fixtures with 130 shared sessions. Each typed the same five inputs during a 12-second window and displayed the title whose preview matched. Median Android PSS was 27.51 MiB for Rust and 70.39 MiB for the upstream companion, with CPU at 4.25% and 5.88% of one core. These three alternating pairs exclude the keyboard process and desktop host. The companion commit shares its desktop sources with the [macOS rename benchmark](results/mobile-rename-c03a8aac2019/mobile-rename.json). The [light](results/mobile-search-c5da66779cd4/desktop-review-light-zh.png) and [dark](results/mobile-search-c5da66779cd4/desktop-review-dark-zh.png) desktop views show an expanded working-tree diff alongside its conversation.

## Git and turn review verification

The [installed Android checks](results/mobile-review-54c2f16d5869/verification.json) cover both locales, dark and light rendering, line comments and draft insertion. The [Chinese desktop review](results/mobile-review-54c2f16d5869/desktop-review-light-zh.png) and [Android comment editor](results/mobile-review-54c2f16d5869/review-editor-dark-zh.png) show real fixtures. The Apple Silicon host passed its production DMG and ZIP launch checks.

For a 720-line file, both installed apps performed five vertical swipes per sample. Over three alternating pairs on Android 11 ARM64, median PSS was 27.95 MiB for Rust and 81.16 MiB for the upstream APK. Single-core CPU was 12.31% and 12.82%. [Android samples](results/mobile-review-54c2f16d5869/android-scroll.json)

On Apple Silicon, the independent paired client requested the changed-file list, a patch containing staged and unstaged edits, an untracked file and a review after a real file-tool turn. Across three pairs, median physical footprint was 161.60 MiB for Rust and 588.56 MiB for Electron. Single-core CPU including exited children was 5.07% and 15.09%. [macOS samples](results/mobile-review-54c2f16d5869/macos-review.json)


## Workspace files on Android

Open a shared session and tap `@` in the message composer. A viewer can open **Files** from the read-only session. Tap a folder to browse it, type in the search field to search the project, or tap **View** to open a file. Operators can select individual files across folders or long-press a folder, then tap **Insert**. In a source preview, long-press a line and tap another to select a range. **Cite** adds the line reference to the draft. **Comment** attaches an observation and up to twelve quoted lines.

The companion requests directory entries and file contents over the paired connection. File reads use the desktop's 8 MiB text preview limit. Binary files show a placeholder. A preview whose JSON encoding would exceed the transport limit is shortened before transmission. The desktop checks each request against the session's granted project. Both themes support horizontal scrolling with fixed line numbers.

Run `native/qa/mobile_library.py` for read-only and operator protocol coverage. Run `native/qa/mobile_android_files.py DESKTOP WORKER APK OUTPUT --adb ADB --adb-port PORT --serial EMULATOR` for installed UI coverage, adding `--zh` for Chinese. The desktop sampler accepts `--scenario mobile-files`, and the Android sampler accepts `--scenario files`.

The installed release-candidate APK ran the picker and source-link workflow in English and Chinese on the Android 11 ARM64 emulator. The same APK also passed 21 live conversation checks. [Evidence](results/mobile-files-1af0cf4e2f50/verification.json)

Across three alternating pairs, scrolling the same 720-line file used 27.29 MiB PSS and 10.96% of one CPU core in Rust. The original APK used 78.74 MiB and 15.07%. [Android measurements](results/mobile-files-1af0cf4e2f50/android-scroll.json)

On macOS, the project-list, source-preview, binary-preview and tool-backed message workload used 162.66 MiB physical footprint and 3.61% CPU in Rust. Electron used 577.06 MiB and 13.67% CPU. Pairing used disposable identities before sampling. [macOS measurements](results/mobile-files-1af0cf4e2f50/macos-files.json)

## Session model and thinking level

Open a shared conversation and tap **Model** next to **Branches**. Choose a model or use the **Thinking** tab to adjust its reasoning level. The picker groups configured models by credential source and enables search for registries with more than eight models. A read-only device can inspect the same catalog. Changes apply to the selected conversation, including a new conversation before its first prompt.

The Android checks exercise both languages, both themes, a model ID containing a slash, the search field, reasoning selection and a read-only device. The protocol checks also cover a second device without a timeline subscription, an unavailable model, worker-confirmed reasoning limits and unchanged global defaults. [Installed UI and protocol evidence](results/mobile-models-b9bbe10cc47d/verification.json)

Three alternating pairs measured a model search with 129 entries and five keyboard inputs. The installed Rust APK used a median 27.26 MiB PSS and 1.13% of one CPU core. The original Android app used 77.91 MiB and 4.24%. The macOS host workload switched models, set the reasoning level and used a file tool. Rust used 165.10 MiB physical footprint and 8.43% of one CPU core. Electron used 574.31 MiB and 13.23%. [Android measurements](results/mobile-models-b9bbe10cc47d/android-search.json) · [macOS measurements](results/mobile-models-b9bbe10cc47d/macos-session-models.json)

## Commands in the phone composer

Tap **/** beside the message field or type a slash at the start of a line. Search by command name or description. Selecting a prompt, extension or skill inserts text at the cursor. Send the draft to run it. The project must be trusted by Pi for the worker to expand a project-local prompt or skill. The phone can open the model and thinking selectors or create a session with the corresponding built-in commands. Use **/tools** to enable visual answers and Canvas for the current session or change the desktop-wide cache-warming mode. Viewers can inspect these settings. The Persona selector is still pending.

Run `native/qa/mobile_android_commands.py DESKTOP WORKER APK OUTPUT --serial EMULATOR` for installed-app coverage, adding `--zh` for Chinese. The independent protocol check is part of `mobile_library.py`. The desktop resource scenario is `mobile-commands`, and the Android search scenario is `commands`. [Screenshots and verification](results/mobile-commands-6d13fc126e40/verification.json)

Across three alternating pairs on the same ARM64 Android emulator, filtering 128 project prompts plus the shared catalog used 27.49 MiB PSS and 1.12% of one core in the Rust companion. The original used 78.18 MiB and 8.20%. [Android measurements](results/mobile-commands-6d13fc126e40/android-search.json)

Across three alternating pairs on Apple Silicon, listing commands and sending a trusted project template through a file-tool turn used 167.08 MiB physical footprint and 3.40% of one core in the Rust host and worker. Electron used 601.20 MiB and 12.94%. [macOS measurements](results/mobile-commands-6d13fc126e40/macos-commands.json)


### Inline visual answers

Saved and live assistant replies can contain `pi-ui` blocks. The Rust desktop and Android clients share renderers for cards, statistics, charts, tables, diffs, decision trees, quizzes and Gantt charts. Switching visual answers off removes their instructions from subsequent model requests. Existing replies keep their charts and controls. The native host currently reports browser automation as unavailable in the phone’s tool selector.

Run `python3 native/qa/capabilities.py /path/to/pi-runtime` to check live changes against a local provider and a resumed session. The `mobile-tools` desktop and `tools` Android benchmark scenarios exercise paired controls. The installed-app script `native/qa/mobile_android_tools.py` also checks the saved settings, read-only access, dark mode and a chart from an existing conversation.

In three alternating Apple Silicon pairs, enabling visual replies and Canvas and completing a file-tool turn used 161.67 MiB physical footprint and 3.87% of one core in Rust. Electron used 602.38 MiB and 12.76%. On the Android ARM64 emulator, toggling visual answers five times used 30.38 MiB PSS and 0.95% of one core in Rust. The Kotlin app used 79.56 MiB and 6.20%. Figures are medians for each workload. [Packages, screenshots and measurement receipts](results/mobile-tools-733bf18574ca/verification.json)


Android's share sheet accepts text, links and up to nine files at a time. In the inbox, open a writable session to add the pending content to its draft. Inside a conversation, choose **Add to draft** to append to existing text, or **Discard**. Files are staged in private temporary storage while the sender's read grant is valid. Pairing, dismissing the banner and entering a read-only session do not send a message.

## Attachment verification

`native/qa/mobile_android_attachments.py` uses an installed ARM64 APK and an ephemeral paired desktop. It selects a document through Android DocumentsUI, checks uploaded bytes, sends the file without a caption and opens it from the saved conversation. It also picks a PNG, checks the JPEG received by the host, opens its draft thumbnail and sends it. Use `--zh` for Chinese and `--camera` on an emulator with a configured camera. The companion benchmark uses `android_search_resources.py --scenario attachment` to open and close the same chart in the original and Rust APKs. The desktop benchmark uses `resources.py --scenario mobile-attachment` for an encrypted 64 KiB upload, readback and worker turn.


For Android share-intent acceptance, build the separate sender app with `python3 native/qa/android-share-sender/build.py sender.apk <build-tools> <android.jar>` and install it on the test emulator. The fixture has its own application UID and a private content provider. `mobile_android_incoming.py` verifies text and multi-file shares, revocation of both URI grants before session selection, preserved drafts and cancellation. Run `android_search_resources.py --scenario incoming` with the same sender installed to compare both receiver packages. Fresh sender builds have a temporary test signing key.

## Structured questionnaires

The installed `@juicesharp/rpiv-ask-user-question` extension can open a paged questionnaire on the desktop and on a paired phone. Operators can choose options, inspect preview text, enter their own answers and submit. A viewer can navigate the form. Returning to an unanswered card preserves the phone's edits.

To reproduce the extension checks, unpack `@juicesharp/rpiv-ask-user-question@2.16.0` and `@juicesharp/rpiv-config@2.16.0` into adjacent directories named `rpiv-ask-user-question` and `rpiv-config`. Run `python3 native/qa/questionnaire.py WORKER QUESTION_PACKAGE CONFIG_PACKAGE`. On macOS, run `native/qa/questionnaire_desktop.py DESKTOP WORKER PARENT_DIRECTORY OUTPUT` to select options and check the published extension’s response. For the installed Android client use `native/qa/questionnaire_android.py DESKTOP WORKER APK QUESTION_PACKAGE CONFIG_PACKAGE OUTPUT --serial DEVICE` with the QA desktop. The resource drivers accept `--scenario mobile-questionnaire` on macOS and `--scenario questionnaire` on Android, both with `--questionnaire-packages PARENT_DIRECTORY`.
