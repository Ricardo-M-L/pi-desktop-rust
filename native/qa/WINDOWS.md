# Windows x64 distributions

On a Windows x64 build host, install Rust with the MSVC toolchain and its C++ build tools, Python 3, Git, NSIS 3 and 7-Zip. Run these commands from the repository root in PowerShell. The build reads Cargo's locked production dependencies and initializes the pinned worker submodule.

```powershell
python native/build.py --windows-dist
Get-Content target/release/dist/*.sha256
Get-FileHash target/release/dist/*.exe -Algorithm SHA256
```

For custom tool locations set `MAKENSIS` and `SEVENZIP` to their executable paths. The installer and portable launcher carry the x64 desktop, sibling worker, project icon and license texts. The packager reads direct and delay-load PE imports recursively and verifies each extracted payload against its source SHA-256. Supply non-inbox runtime directories using `windows_dist.package(..., extra_search=[...])` when building with a custom toolchain. Windows 10/11 supplies the Win32 libraries. The embedded browser and HTML preview need the Microsoft Edge WebView2 Evergreen Runtime. [Microsoft's WebView2 deployment guide](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)

The interactive installer defaults to a per-user folder under LocalAppData and accepts a different destination. It creates Start menu and Desktop shortcuts and a per-user uninstall entry for pi Desktop Native. The portable launcher extracts into a private temporary directory, forwards its arguments and waits for the desktop to exit. Both launchers use NSIS's x86 Unicode bootstrap on x64 Windows. The shipped app, worker and dependent DLLs use PE32+ x64.

## On an interactive Windows test machine

Use a clean disposable user account and an unlocked desktop. The test installs into a temporary path with spaces, renders the installed app, runs the worker against a local scripted provider, reinstalls, checks uninstallation and opens the portable GUI. The uninstall step checks that an unrelated file in the chosen installation folder survives. No provider credentials are required.

```powershell
$setup = (Get-ChildItem target/release/dist/*-Setup-*-x64.exe).FullName
$portable = (Get-ChildItem target/release/dist/*-Portable-*-x64.exe).FullName
python native/qa/windows_install_smoke.py $setup $portable
```

The x64 Setup and Portable artifacts passed this workflow in a disposable Wine 10 guest. The report records the artifact hashes, shortcut and uninstall checks, installed worker RPC, and before/after toolbar captures. A Windows 10 or 11 host is still needed to validate platform-specific WebView2 and driver behavior. [Wine installation results](results/windows-x64-installer-wine-2026-11-28.json)

## Worker and Node interoperability

With Node on PATH, run the following in the same Windows account. The native runtime forks itself and stock Node, and Node forks the native runtime. Each pair exchanges a 160 KB message in JSON and advanced mode, hands a real TCP connection to the child, reads the reply over that connection and disconnects. Additional checks exercise inherited fd 3, shell execution, a quoted argument and process termination.

```powershell
python native/qa/windows_ipc_smoke.py target/release/pi-runtime.exe
```

The path comparison runs the same inputs through Node 24.20.0 and the desktop worker, including drive-relative paths, UNC shares, namespace prefixes, Unicode file URLs and error codes. It also writes a file through its URL, reads it back and loads it as a CommonJS module in a temporary directory.

```powershell
python native/qa/windows_paths.py target/release/pi-runtime.exe --node "C:\path\to\node.exe"
```

The [Wine IPC and console results](results/windows-ipc-console-wine-2026-11-28.json) cover the shipped Windows worker, stock Node and the Win32 console backend in a Debian Wine guest.

The TUI also has a console test that allocates its own console and manipulates that console's input, output and event queue. Run it as a separate process after preparing the worker sources with the command above.

```powershell
$sdk = python -c "import sys; sys.path.insert(0,'native'); from build import runtime_source; print(runtime_source())"
cargo test --manifest-path "$sdk/Cargo.toml" -p pi-tui terminal::win::tests
cargo test --manifest-path "$sdk/Cargo.toml" -p pi-tui terminal::win::tests::uses_and_restores_a_private_console -- --exact --ignored --test-threads=1
```

## Cross-host archive test

Put LLVM-MinGW's `bin` directory, NSIS and 7-Zip on PATH. Run `python native/qa/windows_dist_smoke.py`. This builds real x64 and x86 fixture executables, tests normal and delayed imports plus a transitive DLL and checks the two NSIS archives. The fixture is removed when the test finishes. This command can run on macOS and Linux. Installation, shortcut, Windows window and worker execution require the separate Windows test above.

The project icon is generated from `resources/icon.svg`. WebView2 license and notices come from the [Microsoft.Web.WebView2 1.0.3800.47 SDK](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47). The loader in that SDK has SHA-256 `86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5`. Builds that import winpthreads carry its [upstream license](https://github.com/mingw-w64/mingw-w64/blob/v13.0.0/mingw-w64-libraries/winpthreads/COPYING).

## GitHub dock and refreshed installers

The x64 release from `83b21c3c` includes the GitHub dock, worktree actions and right-panel preferences. In an isolated Wine 10 account, Setup, same-version reinstall, uninstall and Portable passed the installer workflow above. The installed worker completed a two-request model turn with a file read and restored five messages. The package report lists the Setup and Portable hashes and every imported DLL. [Windows release results](results/windows-x64-refresh-2026-11-28.json)

Two launches of the production GUI used Git for Windows to identify a local fixture project. Against a loopback test endpoint, the first launch rejected an unknown certificate authority. The second negotiated TLS 1.3, sent its authenticated PR search and displayed PR #17. The Linux-side driver runs inside a network namespace with only loopback and a private Xvfb display. It requires Wine with an initialized disposable prefix, OpenSSL, Git for Windows and a sibling native worker. Pillow supports the optional screenshot. [GitHub dock screenshot](results/windows-x64-github-tls-2026-11-28.png)

```sh
python3 native/qa/windows_github_tls.py ./pi-desktop.exe ./MinGit/cmd/git.exe ./wineprefix --screenshot github.png
```

Validation on native Windows 10 or 11 remains open for WebView2 rendering, operating-system trust policies, SmartScreen, native device drivers, cross-version upgrades and CPU or memory comparisons with Electron. The tested executables are unsigned.

## Optional WSL worker

An x64 package can carry the patched Linux worker for use by the WSL runtime selection in Settings. Build the Linux worker from the same checkout with `python3 native/build.py` on x86-64 Linux. Keep the generated `pi-runtime.wsl.json` beside `pi-runtime` and pass `--wsl-worker /path/to/pi-runtime` alongside `--windows-dist` on the Windows build. For a separately built binary, create its receipt with `python3 native/wsl_worker_artifact.py /path/to/pi-runtime --built-from /path/to/actual/patched/sdk` immediately after building it. On x86-64 Linux this step also asks the worker to list extensions and preview a saved conversation in a temporary profile. The packager checks the ELF architecture, SDK revision, every common patch hash, desktop protocol markers and binary SHA-256.

A standard Windows package can omit the Linux asset. In the Runtime tab choose the distribution and enter an absolute Linux path to a compatible worker, or use `pi-runtime` on that distribution's PATH. With an asset, the first distribution check installs a verified executable in the selected user's `~/.cache/pi-desktop/runtime/<sha256>/`. Windows does not need to mark the installed ELF executable on its own filesystem.

The 2026-11-28 packaging check used Windows desktop/worker revision `83b21c3c` and the matching six common patches at `299ae47d`. A Debian 13 amd64 guest exercised this ELF through a real two-request loopback tool turn before packaging. Both NSIS archives were extracted and compared byte-for-byte against their inputs. The packaged ELF SHA-256 was `fade7a562c63f4077712245572620d4596a5978f470cd1ea58fac840d2b25959`. Setup SHA-256 was `e6b11626232bb7acae0b33d47d86292a9cffa0e09e16bcb9482edb02573cbb1b` and portable SHA-256 was `d8df36a64137bce03a790d204733f033785231dfd4fae73c0c2044896f5463f2`. These frozen packages verified the payload. Their Windows GUI predates the runtime switch. Any newer SDK patch set requires a fresh Linux worker and receipt.

To check the production transport directly on Windows, set `PI_WSL_TEST_DISTRO` to an existing distribution name and `PI_WSL_TEST_WORKER` to the corresponding absolute Linux executable path. Run `cargo test --locked --bin pi-desktop installed_windows_distribution_runs_native_worker_rpc -- --ignored`. This enumerates distributions and requests SDK state over a real `wsl.exe` child using a temporary profile and project.

On macOS, `/usr/bin/python3 native/qa/wsl_runtime.py /path/to/qa-input/pi-desktop /path/to/pi-runtime` drives two real desktop windows with an isolated launcher that implements the WSL argument contract. On 2026-11-28 this exercised UTF-16 distribution enumeration, a non-default distro, spaced paths, a captured login PATH, a two-request loopback file-read turn, refusal to switch during the turn, model discovery in the guest profile, a follow-up request after reopening the same transcript, and restoration of the host profile. The Windows x64 production and test code also passed cross-target `cargo check`. A real Windows kernel and WSL distribution were unavailable for this run.

Review and worktree commands use the selected distribution's Git for its `\\wsl.localhost\Distro` and `\\wsl$\Distro` workspaces. Windows drive repositories continue to use host Git, including when the agent runs in WSL. The transport passes the distro, working directory, Git executable and arguments separately to `wsl.exe`. Linux worktree paths are translated before the desktop checks their directories, and hunk staging writes patch bytes directly to Git's stdin.

`cargo test --locked --release --bin pi-desktop review_and_worktrees_use_guest_git_for_the_selected_share_only` runs a real Git executable through a recording launcher on Unix. The regression opens the native Review panel, checks a tracked and an untracked diff, stages and unstages a hunk and a whole file, then creates, lists and removes a fixture worktree. It verifies literal argv for filenames with spaces and Git pathspec characters, mapped worktree paths and continued host routing for drive repositories.
