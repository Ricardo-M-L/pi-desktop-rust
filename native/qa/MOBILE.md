# Android companion pairing

Open Settings → Mobile. For a phone on the same private network, select the desktop's LAN address before enabling access. The initial address is loopback. Create a pairing code, then scan the QR image or paste its link in the original Pi mobile companion. Each code expires after five minutes. Replacing a code invalidates the previous one.

The desktop implements the v1 companion handshake, encrypted host identification and heartbeat. A device appears online after it proves possession of its client key. Unpair disconnects active sessions for that device and denies subsequent connections. Forget removes the revoked device. Under Shared workspaces, select each project or linked Git worktree whose saved chats the paired phones may read. A new profile shares no projects. The phone can list allowed sessions, open the active branch and page through older turns. The desktop retains control over grants. Live turn subscriptions, remote editing and sending prompts are pending.

The desktop stores its own host key in the platform credential store, scoped to its native profile. Public device records and access preferences live in `native-mobile.json`. An unavailable credential store gives the running service a temporary identity, as indicated in the settings page. Existing device records survive this temporary session.

## Reproduce on macOS

Install the upstream Node dependencies and build the normal Rust worker using the instructions in [the native README](../README.md). Run the following commands from the repository root.

```sh
cargo test --locked --release --features qa-input --bin pi-desktop mobile::
cargo build --locked --release --features qa-input --bin pi-desktop
/usr/bin/python3 native/qa/mobile_pairing.py target/release/pi-desktop target/release/pi-runtime
```

The window test uses a temporary profile and loopback port, an ephemeral host key and the original Node protocol client. It decodes the displayed QR image from the native window and compares it with the copied link. It checks replacement, handshake, host identification, encrypted heartbeat, disconnect, reconnect, active revocation, forgetting and listener shutdown. The Rust tests use the shared Android/desktop crypto vectors and an in-memory credential store. For the read-only catalog acceptance test run `/usr/bin/python3 native/qa/mobile_library.py target/release/pi-desktop target/release/pi-runtime`. It creates a real isolated Git worktree and verifies approved sessions, saved tool activity, older pages, CLI workspace aliases, hidden worktrees and permission removal from an existing connection. Physical Android scanning and production OS credential-store recovery require separate acceptance.
