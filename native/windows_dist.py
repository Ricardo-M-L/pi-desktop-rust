"""Build and inspect the two NSIS distributions for the native x64 Windows client."""
from collections import deque
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile

# Windows 10/11 inbox libraries used by Rust, Win32, DirectX, WinRT and the WebView2 loader.
# Redistributable runtimes (including MSVC, MinGW and the WebView2 loader) are resolved as files.
SYSTEM_DLLS = set("""
advapi32 avrt bcrypt bcryptprimitives cabinet cfgmgr32 clbcatq combase comctl32 comdlg32
coremessaging crypt32 cryptbase cryptsp d2d1 d3d9 d3d11 d3d12 d3dcompiler_47 dcomp dbghelp
dbgcore dnsapi dwmapi dwrite dxcore dxgi dxguid fwpuclnt gdi32 gdi32full glu32 hid imm32
iphlpapi kernel32 kernelbase ksuser mmdevapi mpr msacm32 msimg32 msvcrt mswsock ncrypt netapi32 normaliz
ntdll ole32 oleacc oleaut32 opengl32 powrprof profapi propsys psapi rasapi32 rpcrt4 secur32
setupapi shcore shell32 shlwapi sspicli ucrtbase uiautomationcore urlmon user32 userenv usp10 uxtheme version
wevtapi windowscodecs windowsapp winhttp wininet winmm winnsi winscard winspool wintrust
winusb wldap32 ws2_32 wtsapi32 xinput1_4 xmllite
""".split())
NAME = re.compile(r"[A-Za-z0-9_+.\-]+\.(dll|drv)$", re.I)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as file:
        for data in iter(lambda: file.read(1024 * 1024), b""):
            h.update(data)
    return h.hexdigest()


def pe(path):
    """Inspect the IMAGE_IMPORT_DESCRIPTOR and delay-import tables of the linked image."""
    try:
        with path.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as image:
            def u16(at):
                return struct.unpack_from("<H", image, at)[0]
            def u32(at):
                return struct.unpack_from("<I", image, at)[0]
            header = u32(0x3c)
            if image[:2] != b"MZ" or image[header:header + 4] != b"PE\0\0":
                raise ValueError("missing PE headers")
            machine, count = struct.unpack_from("<HH", image, header + 4)
            flags = u16(header + 22)
            if not flags & 2:
                raise ValueError("not an executable image")
            optional = header + 24
            magic = u16(optional)
            if magic not in (0x10b, 0x20b):
                raise ValueError("invalid PE optional header")
            wide = magic == 0x20b
            dirs = optional + (112 if wide else 96)
            image_base = struct.unpack_from("<Q" if wide else "<I", image, optional + (24 if wide else 28))[0]
            section = optional + u16(header + 20)
            sections = [struct.unpack_from("<IIII", image, section + i * 40 + 8) for i in range(count)]
            def locate(rva):
                for _, start, size, offset in sections:
                    if start <= rva < start + size and offset + rva - start < len(image):
                        return offset + rva - start
                raise ValueError(f"invalid RVA {rva:#x}")
            imports = set()
            for directory, stride in ((1, 20), (13, 32)):
                if directory >= u32(dirs - 4):
                    continue
                rva, size = struct.unpack_from("<II", image, dirs + 8 * directory)
                if not rva:
                    continue
                start = locate(rva)
                for descriptor in range(start, start + size, stride):
                    row = image[descriptor:descriptor + stride]
                    if len(row) != stride:
                        raise ValueError("truncated import descriptor")
                    if not any(row):
                        break
                    if directory == 1:
                        name_rva = u32(descriptor + 12)
                    else:
                        name_rva = u32(descriptor + 4)
                        if not u32(descriptor) & 1:
                            name_rva -= image_base
                    pos = locate(name_rva)
                    end = image.find(b"\0", pos, pos + 260)
                    if end < 0:
                        raise ValueError("unterminated import name")
                    name = image[pos:end].decode("ascii").lower()
                    if not NAME.fullmatch(name):
                        raise ValueError(f"invalid DLL name {name!r}")
                    imports.add(name)
            return {"machine": machine, "pe32_plus": wide, "dll": bool(flags & 0x2000),
                    "imports": sorted(imports), "qa_input": image.find(b"PI_DESKTOP_QA_INPUT") >= 0}
    except (struct.error, UnicodeError, OSError, ValueError) as exc:
        raise ValueError(f"Cannot inspect {path}: {exc}") from exc


def check_x64(path, dll=False):
    info = pe(path)
    if (info["machine"], info["pe32_plus"], info["dll"]) != (0x8664, True, dll):
        raise ValueError(f"Expected an x64 PE32+ {'DLL' if dll else 'executable'}: {path}")
    return info


def system_dll(name):
    return name.startswith(("api-ms-win-", "ext-ms-win-")) or name[:-4] in SYSTEM_DLLS


def collect_dependencies(desktop, worker, extra_search=()):
    """Resolve only direct and transitive imports, preferring explicitly supplied redistributables."""
    search = [desktop.parent, worker.parent, *map(Path, extra_search)]
    search.extend(sorted((desktop.parent / "build").glob("webview2-com-sys-*/out/x64")))
    indexes = [{p.name.lower(): p for p in folder.iterdir() if p.is_file() and NAME.fullmatch(p.name)}
               for folder in dict.fromkeys(search) if folder.is_dir()]
    payload = {"pi-desktop.exe": desktop, "pi-runtime.exe": worker}
    todo = deque(payload.items())
    metadata = {}
    while todo:
        name, path = todo.popleft()
        info = check_x64(path, dll=name.endswith((".dll", ".drv")))
        if name == "pi-desktop.exe" and info["qa_input"]:
            raise ValueError("Package the production build without the qa-input feature")
        metadata[name] = info
        for dep in info["imports"]:
            if system_dll(dep) or dep in payload:
                continue
            provider = next((files[dep] for files in indexes if dep in files), None)
            if provider is None:
                raise ValueError(f"{name} imports {dep}; supply its x64 redistributable directory in extra_search")
            payload[dep] = provider
            todo.append((dep, provider))
    return payload, metadata


def tool(name, alternatives, dirs=()):
    for candidate in (os.environ.get(name), *(shutil.which(x) for x in alternatives), *dirs):
        if candidate and Path(candidate).is_file():
            return str(Path(candidate).resolve())
    raise RuntimeError(f"Install {alternatives[0]} or set {name} to its executable")


def get_tools():
    pf = Path(os.environ.get("ProgramFiles", "C:/Program Files"))
    pf32 = Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)"))
    return (tool("MAKENSIS", ("makensis", "makensis.exe"), (pf / "NSIS/makensis.exe", pf32 / "NSIS/makensis.exe")),
            tool("SEVENZIP", ("7zz", "7z", "7za"), (pf / "7-Zip/7z.exe",)))


def nsis_quote(value):
    return '"' + str(value).replace("$", "$$").replace('"', '$\\"') + '"'


def payload_files(root, binaries):
    files = {**binaries, "licenses/pi-desktop-LICENSE.txt": root / "LICENSE",
             "licenses/pi-rs-README.md": root / "native/runtime/README.md",
             "licenses/QuickJS-LICENSE.txt": root / "native/runtime/vendor/rquickjs-sys/quickjs/LICENSE"}
    # The SDK license also applies when MSVC links the WebView2 loader statically.
    files["pi-desktop.ico"] = root / "native/windows/pi-desktop.ico"
    for name in ("WebView2-LICENSE.txt", "WebView2-NOTICE.txt"):
        files["licenses/" + name] = root / "native/windows" / name
    files["licenses/egui-winit-LICENSE.txt"] = root / "native/vendor/egui-winit/LICENSE-MIT"
    files["licenses/GeistMono-OFL.txt"] = root / "native/desktop/fonts/GeistMono-OFL.txt"
    files["licenses/vt100-LICENSE.txt"] = root / "native/vendor/vt100/LICENSE"
    if "libwinpthread-1.dll" in binaries:
        files["licenses/winpthreads-LICENSE.txt"] = root / "native/windows/winpthreads-LICENSE.txt"
    for name, path in binaries.items():
        if name in {"libunwind.dll", "libc++.dll", "libomp.dll"}:
            notice = next((p / "LICENSE.TXT" for p in path.parents if (p / "LICENSE.TXT").is_file()), None)
            if not notice:
                raise ValueError(f"Missing the LLVM distribution LICENSE.TXT for {path}")
            files["licenses/LLVM-LICENSE.txt"] = notice
    return files


def verify_archive(seven, artifact, expected):
    """Inspect each archive's extracted regular files without launching either installer."""
    with tempfile.TemporaryDirectory(prefix=".verify-nsis-", dir=artifact.parent) as scratch:
        subprocess.run([seven, "x", "-y", "-bso0", "-o" + scratch, str(artifact)], check=True)
        root = Path(scratch)
        matches = list(root.rglob("pi-desktop.exe"))
        if len(matches) != 1:
            raise ValueError(f"{artifact.name} does not contain exactly one desktop")
        payload = matches[0].parent
        for name, source in expected.items():
            extracted = payload / name
            if not extracted.is_file() or digest(extracted) != digest(source):
                raise ValueError(f"Incorrect archived bytes for {name} in {artifact.name}")


def package(root, desktop, worker, out_dir, extra_search=(), *, wsl_worker=None):
    root, desktop, worker, out_dir = (Path(p).resolve() for p in (root, desktop, worker, out_dir))
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=root))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "pi-desktop-native")
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.+-]+)?", version):
        raise ValueError(f"Invalid native package version {version}")
    binaries, _ = collect_dependencies(desktop, worker, extra_search)
    files = payload_files(root, binaries)
    from wsl_worker_artifact import NAME, verify, receipt_path
    if wsl_worker is not None:
        guest = verify(root, Path(wsl_worker).resolve())
        files[NAME] = guest
        files[NAME + ".wsl.json"] = receipt_path(guest)
    nsis, seven = get_tools()
    out_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".pi-windows-", dir=out_dir) as scratch:
        work = Path(scratch)
        install, remove = [], []
        if NAME not in files:
            # An in-place update to the host-only package must not retain a previously
            # bundled guest worker from a different desktop protocol revision.
            install.extend(['Delete "$INSTDIR\\' + name + '"' for name in (NAME, NAME + ".wsl.json")])
        for name, source in sorted(files.items()):
            dst = work / "payload" / name
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, dst)
            parent = Path(name).parent
            relative = "" if str(parent) == "." else "\\" + str(parent).replace("/", "\\")
            install.extend([f'SetOutPath "$INSTDIR{relative}"', "File " + nsis_quote("payload/" + name)])
            remove.append('Delete "$INSTDIR\\' + name.replace("/", "\\") + '"')
        remove.append('RMDir "$INSTDIR\\licenses"')
        for name, lines in [("install-files.nsh", install), ("remove-files.nsh", remove)]:
            (work / name).write_text("\n".join(lines) + "\n", encoding="utf-8")
        numeric = ".".join(version.split("-")[0].split("+")[0].split(".") + ["0"])
        (work / "version.nsh").write_text(f'!define APP_VERSION "{version}"\nVIProductVersion "{numeric}"\n'
            f'VIAddVersionKey "FileVersion" "{version}"\nVIAddVersionKey "ProductVersion" "{version}"\n'
            'VIAddVersionKey "ProductName" "pi Desktop"\nVIAddVersionKey "FileDescription" "pi Desktop for Windows"\n'
            'VIAddVersionKey "LegalCopyright" "See included licenses"\n', encoding="utf-8")
        artifacts = []
        for kind in ("setup", "portable"):
            script = f"{kind}.nsi"
            shutil.copyfile(root / "native/windows" / script, work / script)
            flag = "/V2" if os.name == "nt" else "-V2"
            subprocess.run([nsis, flag, script], cwd=work, check=True)
            archive = work / "pi-distribution.exe"
            wrapper = pe(archive)
            if wrapper["machine"] not in (0x14c, 0x8664) or wrapper["dll"]:
                raise ValueError("Expected an NSIS Windows executable launcher")
            verify_archive(seven, archive, files)
            artifact = work / f"pi-Desktop-{kind.title()}-{version}-x64.exe"
            archive.rename(artifact)
            artifacts.append(artifact)
        sums = work / f"pi-Desktop-{version}-x64.sha256"
        sums.write_text("".join(f"{digest(a)}  {a.name}\n" for a in artifacts), encoding="utf-8")
        for product in [*artifacts, sums]:
            product.replace(out_dir / product.name)
            print(out_dir / product.name)
    return [out_dir / a.name for a in artifacts]
