# Linux AppImage

Build the Rust desktop and worker on a Linux host with the GTK 3, WebKitGTK 4.1, ALSA and D-Bus development packages. Debian provides the audio and credential-store build headers in `libasound2-dev` and `libdbus-1-dev`. The packaging step uses Python 3.11+, squashfs-tools with Zstandard support, desktop-file-utils and rsvg-convert. The two Linux formats can share one release build.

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

The corrected Linux event loop passed both Weston shells with a real tool-backed chat and a fixed browser viewport. Page JavaScript reported 1280 × 800 CSS pixels under kiosk and 1280 × 799 in the ordinary window. The same release executable passed the X11 image-paste and embedded WebKit exercises. The tested production ELF includes the event-loop changes in `f8ddf6e7`. The earlier packaged AppImage identified in the first report was built from `d36a1484`. [Paired release results](results/debian-13-x64-wayland-glib-2026-11-28.json) · [Kiosk screenshot](results/debian-13-x64-wayland-kiosk-2026-11-28.png)

To repeat the fullscreen regression and measure static views on a desktop compositor, run the following commands with the release executable and its sibling worker.

```sh
python3 native/qa/linux_wayland_smoke.py ./pi-desktop ./kiosk --shell kiosk --fixed-viewport
python3 native/qa/linux_wayland_smoke.py ./pi-desktop ./idle --idle-seconds 4
```

Across three alternating pairs on the three-vCPU software-rendered guest, median static-browser process-group CPU fell from 279.72% to 0.25% of one guest core. Summed endpoint RSS fell from 622.89 to 618.93 MiB. The untouched main window measured 0.25% CPU with both builds and 175.66 versus 176.01 MiB RSS. The result JSON includes the individual samples and the clock and memory accounting.

## Linux file selection

The file chooser check runs the production desktop on three private X11 displays with separate session buses and synthetic workspaces. Install `xdg-desktop-portal`, `xdg-desktop-portal-gtk`, `zenity`, `strace` and `fuse3` along with the Xvfb smoke-test dependencies.

```sh
python3 native/qa/linux_file_chooser.py /usr/bin/pi-desktop --output chooser.json
```

Each available backend opens twice. The test cancels one file, accepts a different file, sends the draft and checks which attachment the local model receives. The third desktop has neither an activatable Portal nor a Zenity executable on the application's search path. The test traces the failed launch and verifies that the next chat turn completes.

The production desktop at `299ae47d` passed these three chooser scenarios after installing its amd64 Debian package on Debian 13.8. The installed desktop and the normally mounted AppImage both completed the image-paste chat. The installed X11 browser rendered a local WebKit page, and the AppImage on Weston kiosk displayed the fixed 1280 × 800 CSS viewport. The generated Debian package declares ALSA and D-Bus dependencies matching the GUI's ELF imports. [Integrated package results](results/debian-13-x64-integrated-2026-11-28.json) · [X11 application](results/debian-13-x64-integrated-2026-11-28.png) · [Wayland browser](results/debian-13-x64-integrated-kiosk-2026-11-28.png)
