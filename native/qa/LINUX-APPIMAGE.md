# Linux AppImage

Build the Rust desktop and worker on a Linux host with the native GTK 3 and WebKitGTK 4.1 development packages. The packaging step uses Python 3.11+, squashfs-tools with Zstandard support, desktop-file-utils and rsvg-convert. The two Linux formats can share one release build.

```sh
python3 native/build.py --linux-appimage --linux-deb
cd target/release/dist
sha256sum -c *.AppImage.sha256
./pi-Desktop-0.8.1-x64.AppImage --version
```

The type-2 runtime opens a read-only SquashFS containing the desktop, its sibling worker, desktop entry, SVG and PNG icons and license notices. AppRun preserves the caller’s working directory and forwards the original arguments. Machines without usable FUSE can run the same file with `--appimage-extract-and-run`. [Upstream AppImage runtime](https://github.com/AppImage/type2-runtime)

The image uses the destination distribution’s WebKitGTK 4.1 and its matching subprocesses, GTK 3, graphics stack and desktop services. On Debian install the runtime dependencies listed by the matching package with `dpkg-deb -f pi-desktop_0.8.1_amd64.deb Depends`. Git-backed workspaces use the system Git executable. A build on a newer distribution can require a newer glibc than an older one provides.

The packager downloads an upstream runtime by its immutable GitHub asset ID and verifies a pinned SHA-256. For offline use set `PI_APPIMAGE_RUNTIME` to that exact runtime. The x64 and ARM64 pins are in [linux_appimage.py](../linux_appimage.py).

Run the packaging regression on a matching Linux host with a C compiler. It launches both ELF programs, checks that the sibling worker reads a relative path containing spaces, compares two independently built images, and checks that invalid inputs preserve a previously published artifact.

```sh
python3 native/qa/linux_appimage_smoke.py "$PI_APPIMAGE_RUNTIME"
```

## Production window tests

In a disposable Linux session, run the checks with Xvfb, xauth, xdotool, xclip, dbus-run-session, Mesa software GL and Pillow available. The first command opens the image through its normal FUSE launcher, pastes a PNG, sends it to a local provider and checks the persisted reply. The second opens the embedded browser and verifies that the loaded page runs JavaScript.

```sh
python3 native/qa/linux_window_smoke.py --desktop target/release/dist/pi-Desktop-0.8.1-x64.AppImage
python3 native/qa/linux_webkit_smoke.py target/release/dist/pi-Desktop-0.8.1-x64.AppImage
```

The Debian 13.8 x64 run verified both production formats, the installed worker, session restoration and the browser's loopback request. [Recorded results](results/debian-13-x64-2026-11-28.json) · [Captured window](results/debian-13-x64-2026-11-28.png)

## Wayland

The Weston check needs the same Xvfb tools, x11-utils, Weston with its X11 backend and Pillow with XCB support. Xvfb provides an isolated virtual output for Weston. The tested application receives only the private Wayland socket. The script verifies two native xdg-shell windows, a tool-backed chat, WebKit's JavaScript callback, and the color of the web page on the compositor output.

```sh
python3 native/qa/linux_wayland_smoke.py ./pi-Desktop-0.8.1-x64.AppImage ./wayland-results
```

The desktop shell passed the complete sequence. The fullscreen kiosk-shell run on revision `d36a1484` opened the browser window but timed out waiting for the page. Run the same command with `--shell kiosk` to test this case. [Wayland results](results/debian-13-x64-wayland-2026-11-28.json) · [Weston screenshot](results/debian-13-x64-wayland-browser-2026-11-28.png)
