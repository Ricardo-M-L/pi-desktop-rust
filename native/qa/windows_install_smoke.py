"""Check real Setup, worker RPC and Portable on an interactive, clean Windows x64 user account."""
import argparse
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import rpc_turn


def until(check, message, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if result := check():
            return result
        time.sleep(0.15)
    raise RuntimeError(message)


def registry(location):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, location, 0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as key:
            return winreg.QueryValueEx(key, "InstallLocation")[0]
    except FileNotFoundError:
        return None


def shell_folder(csidl):
    result = ctypes.create_unicode_buffer(260)
    if ctypes.windll.shell32.SHGetFolderPathW(None, csidl, None, 0, result):
        raise OSError("Could not locate this user's shell folder")
    return Path(result.value)


def close_app(launcher):
    """Find windows belonging to this launcher or its own surviving direct child."""
    ps = f"@(Get-CimInstance Win32_Process -Filter 'ParentProcessId={launcher.pid}' | ForEach-Object ProcessId) | ConvertTo-Json -Compress"
    result = subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", ps], text=True).strip()
    child = json.loads(result or "[]")
    pids = {launcher.pid, *(child if isinstance(child, list) else [child])}
    ui = ctypes.windll.user32
    windows = []
    callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    @callback
    def visit(hwnd, _):
        pid = wintypes.DWORD()
        ui.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if pid.value in pids and ui.IsWindowVisible(hwnd):
            title = ctypes.create_unicode_buffer(256)
            ui.GetWindowTextW(hwnd, title, len(title))
            if title.value == "pi Desktop":
                windows.append(hwnd)
        return True
    ui.EnumWindows(visit, 0)
    if not windows:
        raise RuntimeError(f"No visible pi Desktop window in test process tree {pids}")
    ui.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
    for window in windows:
        if not ui.PostMessageW(window, 0x0010, 0, 0):  # WM_CLOSE
            raise ctypes.WinError()


def render(executable, work):
    agent, project, profile = rpc_turn.seed(work, 1)
    screenshot = work / "window.png"
    env = rpc_turn.fixture_env(agent)
    env.update(PI_DESKTOP_SCREENSHOT=str(screenshot))
    # Relative arguments deliberately verify the portable launcher's working directory.
    proc = subprocess.Popen([str(executable), "--project", project.name, "--agent-dir", agent.name,
                             "--data-dir", profile.name], cwd=work, env=env)
    try:
        def image():
            if proc.poll() is not None:
                raise RuntimeError(f"{executable.name} exited before rendering: {proc.returncode}")
            return screenshot.is_file() and screenshot.stat().st_size > 8192
        until(image, "No window capture produced", timeout=90)
        assert screenshot.read_bytes()[:8] == b"\x89PNG\r\n\x1a\n"
        close_app(proc)
        assert proc.wait(timeout=30) == 0
    finally:
        if proc.poll() is None:
            subprocess.run(["taskkill.exe", "/T", "/F", "/PID", str(proc.pid)], check=False)


def check(setup, portable):
    keys = [r"Software\pi Desktop Native", r"Software\Microsoft\Windows\CurrentVersion\Uninstall\com.pi.desktop.native"]
    links = [shell_folder(0x10) / "pi Desktop Native.lnk", shell_folder(2) / "pi Desktop Native" / "pi Desktop.lnk"]
    if any(registry(k) is not None for k in keys) or any(p.exists() for p in links):
        raise RuntimeError("Use a clean disposable Windows account without an existing native installation")
    with tempfile.TemporaryDirectory(prefix="pi-win-package-") as temp:
        work = Path(temp).resolve()
        dest = work / "Custom Install"
        command = f'"{setup}" /S /D={dest}'  # NSIS /D consumes the unquoted remainder of the command.
        subprocess.run(command, check=True, timeout=180)
        uninstall = dest / "Uninstall.exe"
        if not uninstall.is_file():
            raise RuntimeError("NSIS did not install in the requested directory")
        sentinel = dest / "user-owned.txt"
        sentinel.write_text("keep me")
        try:
            assert all(Path(registry(k)) == dest for k in keys)
            assert all(p.is_file() for p in links)
            assert (dest / "licenses" / "QuickJS-LICENSE.txt").is_file()
            installed = work / "installed-test"
            installed.mkdir()
            render(dest / "pi-desktop.exe", installed)
            rpc_turn.check(dest / "pi-runtime.exe")
            subprocess.run(command, check=True, timeout=180)
            assert sentinel.read_text() == "keep me"
        finally:
            subprocess.run([uninstall, "/S"], check=True, timeout=90)
            until(lambda: not uninstall.exists() and all(registry(k) is None for k in keys),
                  "Uninstaller did not finish removing the installed product")
        assert all(not p.exists() for p in links)
        assert set(dest.iterdir()) == {sentinel}
        assert sentinel.read_text() == "keep me"
        portable_test = work / "portable-test"
        portable_test.mkdir()
        render(portable, portable_test)
        assert all(registry(k) is None for k in keys) and all(not p.exists() for p in links)
    print("Verified Setup, shortcuts, installed window and RPC, reinstall, uninstall and portable window.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("setup", type=Path)
    parser.add_argument("portable", type=Path)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("The install and window tests require Windows.")
    check(args.setup.resolve(strict=True), args.portable.resolve(strict=True))
