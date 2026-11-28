# Android companion pairing

Open Settings → Mobile. For a phone on the same private network, select the desktop's LAN address before enabling access. The initial address is loopback. Create a pairing code, then scan the QR image or paste its link in the original Pi mobile companion. Each code expires after five minutes. Replacing a code invalidates the previous one.

The desktop implements the v1 companion handshake, encrypted host identification and heartbeat. A device appears online after it proves possession of its client key. Unpair disconnects active sessions for that device and denies subsequent connections. Forget removes the revoked device. Under Shared workspaces, select each project or linked Git worktree whose saved chats the paired phones may read. A new profile shares no projects. The phone can list allowed sessions, open the active branch and page through older turns. An open session list receives updates when a local worker starts or finishes, a saved session changes, or the desktop changes workspace sharing. A list may be scoped to one workspace. Unsubscribing ends updates on that connection. The desktop retains control over grants. Live turn subscriptions, remote editing and sending prompts are pending.

The desktop stores its own host key in the platform credential store, scoped to its native profile. Public device records and access preferences live in `native-mobile.json`. An unavailable credential store gives the running service a temporary identity, as indicated in the settings page. Existing device records survive this temporary session.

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
