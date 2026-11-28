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
