"""Build native Cinlum installers and full Velopack update packages on each platform."""
import sys
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import urllib.request
import zipfile

from release_platforms import WINDOWS_PACKAGE_ID, artifact_name, package_id


def run(*args):
    subprocess.run(args, check=True)


def output(*args):
    return subprocess.check_output(args, text=True)


def mac_runtime(folder):
    # Resolve each Homebrew reference before rewriting it to be bundle-relative.
    pending = [Path("/opt/homebrew/opt/mpv/lib/libmpv.2.dylib")]
    seen = {}
    while pending:
        lib = pending.pop()
        if lib.name in seen:
            if not lib.samefile(seen[lib.name]):
                raise ValueError(f"Conflicting media libraries: {lib.name}")
            continue
        seen[lib.name] = lib
        keg = next(parent for parent in lib.resolve().parents if (parent / "INSTALL_RECEIPT.json").exists())
        notices = folder.parent / "Resources" / "media" / keg.parent.name / keg.name
        if not notices.exists():
            notices.mkdir(parents=True)
            for item in keg.iterdir():
                if item.is_file() and item.name.lower().startswith(("license", "copying", "copyright", "notice", "sbom.spdx")):
                    shutil.copy(item, notices)
            for recipe in (keg / ".brew").glob("*.rb"):
                shutil.copy(recipe, notices)
        dest = folder / lib.name
        shutil.copyfile(lib, dest)
        edits = ["-id", "@loader_path/" + lib.name]
        for line in output("otool", "-L", lib).splitlines()[2:]:
            dep = line.strip().split(" (compatibility")[0]
            if dep.startswith(("/usr/lib/", "/System/Library/")):
                continue
            if dep.startswith("@rpath/"):
                path = lib.parent / dep.removeprefix("@rpath/")
            elif dep.startswith("@loader_path/"):
                path = lib.parent / dep.removeprefix("@loader_path/")
            elif dep.startswith("/opt/homebrew/"):
                path = Path(dep)
            else:
                raise ValueError((lib, dep))
            pending.append(path)
            edits.extend(["-change", dep, "@loader_path/" + path.name])
        run("install_name_tool", *edits, dest)
        run("codesign", "--force", "--sign", "-", dest)
    return folder / "libmpv.2.dylib"


def download_windows_mpv(directory):
    url = ("https://github.com/zhongfly/mpv-winbuild/releases/download/"
           "2026-12-16-9880c3f7a5/mpv-dev-x86_64-20261216-git-9880c3f7a5.7z")
    archive = directory / "mpv.7z"
    urllib.request.urlretrieve(url, archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != "6bbd57c7b7d0a3ca2c19318e98fbbd2542e102e83fb2b332c3fd3843fc5dc284":
        raise ValueError("Unexpected mpv archive hash")
    unpacked = directory / "mpv"
    run("7z", "x", archive, f"-o{unpacked}")
    dll, = unpacked.rglob("libmpv-2.dll")
    return url, dll


def windows_runtime(stage):
    url, dll = download_windows_mpv(stage.parent)
    for notice in ("Copyright", "LICENSE.GPL", "LICENSE.LGPL"):
        urllib.request.urlretrieve(
            "https://raw.githubusercontent.com/mpv-player/mpv/9880c3f7a5071cc4a7808b8f24e33cc14c63b93a/" + notice,
            stage / "licenses" / ("mpv-" + notice))
    for item in (stage.parent / "mpv").rglob("*"):
        if item.is_file() and item.name.lower().startswith(("license", "copying", "copyright")):
            shutil.copy(item, stage / "licenses")
    (stage / "licenses/mpv-build.txt").write_text(
        url + "\nhttps://github.com/zhongfly/mpv-winbuild/actions/runs/49791683067\n"
        "https://github.com/mpv-player/mpv/tree/9880c3f7a5071cc4a7808b8f24e33cc14c63b93a\n")
    return shutil.copy(dll, stage / dll.name)


def linux_runtime(stage, platform):
    arch = "aarch64" if platform == "linux-arm64" else "x86_64"
    mpv = Path(f"/usr/lib/{arch}-linux-gnu/libmpv.so.2")
    # Keep glibc and the host graphics driver stack on the host.
    host = re.compile(r"lib(c|m|pthread|resolv|dl|rt|util|mvec|GL.*|EGL.*|vulkan|drm.*|gbm)\.so")
    libs = {mpv.name: mpv}
    for line in output("ldd", mpv).splitlines():
        if "not found" in line:
            raise ValueError(line)
        if " => /" in line:
            name, _, path, *_ = line.split()
            if not host.match(name):
                libs[name] = Path(path)
    sources = {}
    for name, path in libs.items():
        dest = stage / name
        shutil.copy(path, dest)
        run("patchelf", "--set-rpath", "$ORIGIN", dest)
        package = output("dpkg-query", "-S", "*/" + path.resolve().name).split(":")[0]
        src, version = output("dpkg-query", "-W", "-f=${source:Package} ${source:Version}", package).split()
        sources[package] = f"https://launchpad.net/ubuntu/+source/{src}/{version}"
        notice = Path("/usr/share/doc") / package / "copyright"
        if notice.exists():
            shutil.copy(notice, stage / "licenses" / (package + ".copyright"))
    (stage / "licenses/media-sources.json").write_text(json.dumps(sources, indent=2))
    return stage / mpv.name


def verify_feed(directory, data, platform):
    """Reject an incomplete or mismatched update even if all filenames are present."""
    feed = directory / artifact_name(data, platform + "-feed")
    package = directory / artifact_name(data, platform + "-update")
    assets = json.loads(feed.read_bytes())["Assets"]
    if not isinstance(assets, list) or len(assets) != 1:
        raise ValueError(f"Expected exactly one full update for {platform}")
    with package.open("rb") as handle:
        digest = hashlib.file_digest(handle, "sha256").hexdigest()
    asset = assets[0]
    if (asset["PackageId"] != package_id(data, platform) or asset["Type"] != "Full"
            or asset["Version"] != data["version"] or asset["FileName"] != package.name
            or asset["Size"] != package.stat().st_size or asset["SHA256"].lower() != digest):
        raise ValueError(f"Invalid update feed for {platform}")


def make_installer(root, stage, platform, data, dist):
    assets = root / "assets"
    output_dir = stage.parent / "packages"
    if platform == "macos-arm64":
        app = stage / "Cinlum.app"
        runtime = mac_runtime(app / "Contents/Frameworks")
        args = ["-p", app, "-e", "Cinlum", "--noPortable", "--signAppIdentity=-", "-r", "osx-arm64"]
        extension = ".pkg"
    elif platform == "windows-x64":
        if package_id(data, platform) != WINDOWS_PACKAGE_ID:
            raise ValueError("Refusing to install into the Windows profile directory")
        runtime = windows_runtime(stage)
        # The Velopack CLI's .NET assembly check cannot inspect a native Rust executable.
        args = ["--packTitle", "Cinlum", "--packAuthors", "Cinlum",
                "-p", stage, "-e", "cinlum.exe", "-i", assets / "cinlum.ico",
                "--noPortable", "--skipVeloAppCheck", "-r", "win-x64"]
        extension = ".exe"
    else:
        runtime = linux_runtime(stage, platform)
        args = ["-p", stage, "-e", "cinlum", "-i", assets / "cinlum.png", "-r", platform]
        extension = ".AppImage"
    # Unload the runtime before deleting the temporary tree on Windows.
    run(sys.executable, "-c", "import ctypes, sys; "
        "sys.exit(not ctypes.CDLL(sys.argv[1]).mpv_client_api_version())", runtime)
    run("vpk", "pack", "-u", package_id(data, platform), "-v", data["version"], "-c", platform,
        "--delta", "None", "-o", output_dir, *args)
    installer, = output_dir.glob("*" + extension)
    package, = output_dir.glob("*.nupkg")
    feed = output_dir / artifact_name(data, platform + "-feed")
    with zipfile.ZipFile(package) as archive:
        if archive.testzip() is not None:
            raise ValueError("Corrupt Cinlum update package")
        if extension == ".AppImage":
            image, = [name for name in archive.namelist() if name.endswith(".AppImage")]
            with archive.open(image) as packaged, installer.open("rb") as original:
                if hashlib.file_digest(packaged, "sha256").digest() != hashlib.file_digest(original, "sha256").digest():
                    raise ValueError("AppImage differs from update payload")
        elif not any(name.endswith("/" + runtime.name) for name in archive.namelist()):
            raise ValueError("Missing playback runtime in update package")
    if extension == ".pkg":
        expanded = stage.parent / "expanded"
        run("pkgutil", "--expand-full", installer, expanded)
        bundle, = expanded.rglob("Cinlum.app")
        run("codesign", "--verify", "--deep", "--strict", bundle)
        run(bundle / "Contents/MacOS/Cinlum", "--version")
    # Keep the feed's canonical channel-specific filename unchanged.
    if package.name != artifact_name(data, platform + "-update"):
        raise ValueError(f"Unexpected Velopack filename: {package.name}")
    verify_feed(output_dir, data, platform)
    shutil.copyfile(installer, dist / artifact_name(data, platform))
    shutil.copyfile(package, dist / package.name)
    shutil.copyfile(feed, dist / feed.name)
