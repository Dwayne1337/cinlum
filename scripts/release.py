#!/usr/bin/env python3
"""Package Cinlum release artifacts from a validated, stamped checkout."""
from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

from android_signing import CERTIFICATE_FIELD, validate_identity as validate_android_signing_identity
from check_python import require_python
from release_notes import FULL_NOTES, manifest_bytes, notes_digest, publication_notes
from release_platforms import ALL_KINDS, DESKTOP, artifact_suffix, expected_kinds, source_nightly_platforms
from version import base_version, stamp

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = tuple(item["platform"] for item in DESKTOP)
REQUIRED_KINDS = ALL_KINDS


def run(args: list[str], cwd: Path = ROOT, **kwargs):
    return subprocess.run(args, cwd=cwd, check=True, **kwargs)


def metadata(root: Path = ROOT) -> dict:
    data = json.loads((root / "release-version.json").read_text(encoding="utf-8"))
    if data["name"] != "Cinlum" or data["channel"] not in {"stable", "nightly"}:
        raise ValueError("Invalid release metadata")
    expected_kinds(data)
    source_nightly_platforms(data)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True, encoding="utf-8").strip()
    if data["commit"] != head:
        raise ValueError("Release stamp does not match the checked-out commit")
    run([sys.executable, "scripts/version.py", "check"], root)
    return data


def digest(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def validate_identity(actual: dict, expected: dict, platform: str) -> None:
    for field in ("name", "version", "commit", "build", "channel"):
        if actual.get(field) != expected[field]:
            raise ValueError(f"Built binary {field} differs from release stamp")
    system, architecture = platform.split("-", 1)
    architecture = "aarch64" if architecture == "arm64" else "x86_64"
    if actual.get("os") != system or actual.get("arch") != architecture:
        raise ValueError("Built binary OS/architecture differs from the artifact name")


def verify_binary(binary: Path, data: dict, platform: str, root: Path) -> None:
    actual = json.loads(subprocess.check_output([str(binary), "--version", "--json"], cwd=root, text=True, encoding="utf-8"))
    validate_identity(actual, data, platform)


def verify_android(apk: Path, data: dict, root: Path = ROOT) -> None:
    sdk = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    if not sdk:
        raise ValueError("ANDROID_HOME is required to verify the release APK")
    build_tools = Path(sdk) / "build-tools/36.0.0"
    suffix = ".bat" if os.name == "nt" else ""
    run([str(build_tools / ("apksigner" + suffix)), "verify", "--verbose", str(apk)])
    output = subprocess.check_output([str(build_tools / ("aapt.exe" if os.name == "nt" else "aapt")), "dump", "badging", str(apk)], text=True, encoding="utf-8")
    package_line = next((line for line in output.splitlines() if line.startswith("package:")), "")
    fields = dict(re.findall(r"(\w+)='([^']*)'", package_line))
    if fields.get("name") != "com.cinlum.android" or fields.get("versionName") != data["version"] or fields.get("versionCode") != str(data["build"]):
        raise ValueError("APK package/version differs from the release stamp")
    with zipfile.ZipFile(apk) as archive:
        names = set(archive.namelist())
        for abi in ("arm64-v8a", "x86_64"):
            if f"lib/{abi}/libcinlum_core.so" not in names:
                raise ValueError(f"APK is missing the {abi} native core")
        for notice in ("LICENSE", "COPYRIGHT", "CREDITS.md", "THIRD_PARTY_NOTICES.md", "TRADEMARKS.md"):
            if f"assets/{notice}" not in names:
                raise ValueError(f"APK is missing {notice}")
    run([sys.executable, "scripts/android-source.py", "--verify-apk", str(apk)], root)


def write_identity(directory: Path, data: dict) -> None:
    (directory / "release-version.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    (directory / "SOURCE.txt").write_text(
        f"Cinlum {data['version']}\n"
        f"Source commit: {data['commit']}\n"
        f"Source tag: {data['tag']}\n"
        f"https://github.com/Dwayne1337/cinlum/tree/{data['commit']}\n"
        "The matching source archive is attached to the same GitHub Release.\n",
        encoding="utf-8",
    )


def zip_directory(source: Path, destination: Path) -> None:
    # Explorer normally adds an outer directory named after the ZIP. Leave room
    # for a 20-character account name in Downloads, without requiring long-path
    # support in the extractor. Windows counts UTF-16 units, including the NUL.
    extraction_root = PureWindowsPath("C:/Users") / ("u" * 20) / "Downloads" / destination.stem
    # Keep the release version in the outer name only.
    files = [(path, Path("Cinlum") / path.relative_to(source))
             for path in sorted(source.rglob("*")) if path.is_file()]
    for _, relative in files:
        extracted = str(extraction_root / PureWindowsPath(relative.as_posix()))
        if len(extracted.encode("utf-16-le")) // 2 + 1 > 260:
            raise ValueError(f"Windows archive path exceeds the Downloads extraction budget: {relative.as_posix()}")
    with zipfile.ZipFile(destination, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for path, relative in files:
            archive.write(path, relative)


def start_here(platform: str) -> str:
    requirements = {
        "macos-arm64": "Apple silicon, macOS 14+. Install mpv with: brew install mpv",
        "macos-x64": "Intel macOS 14+. Install mpv with: brew install mpv",
        "linux-x64": "x86_64 Linux. Install libmpv and X11/Wayland/fontconfig runtime libraries.",
        "linux-arm64": "ARM64 Linux. Install libmpv and X11/Wayland/fontconfig runtime libraries.",
        "windows-x64": "x64 Windows. Place a compatible libmpv-2.dll beside cinlum.exe.",
    }
    return (
        "Cinlum\n\n" + requirements[platform] + "\n\n"
        "The desktop archive does not bundle libmpv. The runtime keeps its own license.\n"
        "Keep all licenses and shader resources with the application.\n"
        "Installation and signature guidance: https://github.com/Dwayne1337/cinlum/blob/main/docs/INSTALLING.md\n"
        "Project website: https://cinlum.com\n"
    )


def package(platform: str, root: Path = ROOT) -> Path:
    data = metadata(root)
    if platform not in expected_kinds(data) - {"source"}:
        raise ValueError(f"Platform was not selected for this release: {platform}")
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    name = f"Cinlum-{data['version']}-{platform}"
    output = dist / (name + artifact_suffix(platform))
    # Cargo runs from root, even when the packaging caller has a different cwd.
    build = (root / os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "release"
    if platform == "android":
        source = root / "apps/android/app/build/outputs/apk/release/app-release.apk"
        if not source.is_file():
            raise ValueError("Expected signed app-release.apk; unsigned APKs are never released")
        verify_android(source, data, root)
        shutil.copy2(source, output)
        return output
    if platform not in PLATFORMS:
        raise ValueError(f"Unknown desktop platform: {platform}")
    staging_root = root / "target/release-staging"
    staging_root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=platform + "-", dir=staging_root) as temporary:
        stage = Path(temporary) / name
        stage.mkdir()
        if platform.startswith("macos-"):
            app = build / "Cinlum.app"
            if not (app / "Contents/MacOS/Cinlum").is_file():
                raise ValueError("Missing production Cinlum.app")
            binary = app / "Contents/MacOS/Cinlum"
            verify_binary(binary, data, platform, root)
            with (app / "Contents/Info.plist").open("rb") as handle:
                info = plistlib.load(handle)
            if (info.get("CFBundleIdentifier"), info.get("CFBundleShortVersionString"), info.get("CFBundleVersion")) != ("com.cinlum.desktop", data["base_version"], str(data["build"])):
                raise ValueError("macOS bundle identity/version differs from the release stamp")
            min_versions = re.findall(r"\bminos\s+(\d+)\.(\d+)", subprocess.check_output(["vtool", "-show-build", str(binary)], text=True, encoding="utf-8"))
            if not min_versions or any(tuple(map(int, item)) > (14, 0) for item in min_versions):
                raise ValueError("macOS binary does not meet the advertised macOS 14 minimum")
            run(["codesign", "--verify", "--deep", "--strict", str(app)], root)
            run([sys.executable, "scripts/lib/verify-no-debug-bridge.py",
                 str(app / "Contents/MacOS/Cinlum")], root)
            shutil.copytree(app, stage / "Cinlum.app", symlinks=True)
        else:
            executable = "cinlum.exe" if platform.startswith("windows") else "cinlum"
            source = build / executable
            verify_binary(source, data, platform, root)
            run([sys.executable, "scripts/lib/verify-no-debug-bridge.py", str(source)], root)
            shutil.copy2(source, stage / executable)
            shutil.copytree(root / "assets/shaders", stage / "shaders")
            if platform.startswith("linux"):
                applications = stage / "share/applications"
                icons = stage / "share/icons/hicolor/scalable/apps"
                applications.mkdir(parents=True)
                icons.mkdir(parents=True)
                shutil.copy2(root / "assets/com.cinlum.desktop.desktop", applications / "com.cinlum.desktop.desktop")
                shutil.copy2(root / "assets/cinlum.svg", icons / "cinlum.svg")
        run([sys.executable, "scripts/credits.py", "--bundle", str(stage / "licenses")], root)
        write_identity(stage, data)
        (stage / "START_HERE.txt").write_text(start_here(platform), encoding="utf-8")
        if platform.startswith("linux"):
            with tarfile.open(output, "w:gz") as archive:
                archive.add(stage, arcname=name)
        else:
            if platform.startswith("macos"):
                run(["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", str(stage), str(output)], root)
            else:
                zip_directory(stage, output)
        return output


def source_member(member: tarfile.TarInfo) -> tarfile.TarInfo:
    # Preserve executable files and symlink targets, independent of host user,
    # umask and the times at which generated files and vendor inputs arrived.
    member.uid = member.gid = member.mtime = 0
    member.uname = member.gname = ""
    if member.isdir() or member.isfile():
        member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
    return member


def source_archive(root: Path = ROOT) -> Path:
    require_python()
    data = metadata(root)
    run([sys.executable, "scripts/credits.py", "--check"], root)
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    target = root / "target"
    target.mkdir(exist_ok=True)
    name = f"Cinlum-{data['version']}-source"
    output = dist / (name + artifact_suffix("source"))
    with tempfile.TemporaryDirectory(prefix="cinlum-source-", dir=target) as temporary:
        temp = Path(temporary)
        source = temp / name
        source.mkdir()
        git_archive = temp / "tracked.tar"
        with git_archive.open("wb") as handle:
            run(["git", "archive", "--format=tar", data["commit"]], root, stdout=handle)
        with tarfile.open(git_archive) as archive:
            archive.extractall(source, filter="data")
        # Apply the reviewed stamp to the tracked files, independent of any
        # unrelated changes in the build checkout's version mirrors.
        if base_version(source) != data["source_version"]:
            raise ValueError("Release stamp source version differs from the archived commit")
        stamp(data, source)
        # Ship the exact resolved Rust source, including Git dependencies.
        config = subprocess.check_output(
            ["cargo", "vendor", "--locked", "--versioned-dirs", str(source / "vendor")],
            cwd=source, text=True, encoding="utf-8",
        )
        config = config.replace(str(source / "vendor"), "vendor")
        (source / ".cargo").mkdir(exist_ok=True)
        (source / ".cargo/config.toml").write_text(
            "# Vendored sources for this exact release; no Git history or credentials.\n" + config,
            encoding="utf-8",
        )
        # Verify the distributed source itself, with no global registry/Git cache.
        # This also proves notice generation works with Cargo's vendor layout.
        source_env = dict(os.environ, CARGO_NET_OFFLINE="true", CARGO_HOME=str(temp / "cargo-home"))
        run([sys.executable, "scripts/version.py", "check"], source, env=source_env)
        run([sys.executable, "scripts/credits.py", "--check"], source, env=source_env)
        run([sys.executable, "scripts/android-source.py", "--bundle", str(source / "android-source")], source)
        write_identity(source, data)
        (source / "REBUILD.txt").write_text(
            "See docs/BUILDING.md for native SDK/runtime prerequisites.\n"
            "Rust dependency source is included in vendor/ and configured in .cargo/config.toml.\n"
            "Use bash scripts/build-desktop.sh (macOS/Linux) or scripts/build-desktop.ps1 (Windows) after installing native build prerequisites.\n"
            "Those scripts load the release identity automatically; vendored Cargo sources prevent registry/Git dependency fetches.\n"
            "The release-version.json file records the exact channel, commit, version and build number.\n"
            "Matching Android runtime sources are included in android-source/ with the pinned manifest and native rebuild provenance.\n"
            "Android build tools/test dependencies and Apple SDK/media dependencies use the pinned coordinates documented in licenses/.\n"
            "No Apple mobile binaries are distributed by this release workflow.\n",
            encoding="utf-8",
        )
        with output.open("wb") as raw, gzip.GzipFile(
            filename="", fileobj=raw, mode="wb", mtime=0, compresslevel=9,
        ) as compressed, tarfile.open(fileobj=compressed, mode="w") as archive:
            archive.add(source, arcname=name, filter=source_member)
    return output


def classify(filename: str, version: str) -> str | None:
    prefix = f"Cinlum-{version}-"
    if not filename.startswith(prefix):
        return None
    rest = filename[len(prefix):]
    for kind in sorted(REQUIRED_KINDS):
        if rest == kind + artifact_suffix(kind):
            return kind
    return None


def finalize(directory: Path, data: dict, android_identity: dict | None = None, *, notes: str | Path) -> dict:
    """Bind the final notes. A workflow notes file also receives the verified history fields."""
    required = expected_kinds(data)
    source_nightly_platforms(data)
    files = sorted(path for path in directory.iterdir() if path.is_file())
    artifacts = []
    kinds = set()
    for path in files:
        kind = classify(path.name, data["version"])
        if kind is None or kind not in required:
            raise ValueError(f"Unexpected release asset: {path.name}")
        if kind in kinds:
            raise ValueError(f"Duplicate release platform: {kind}")
        if not 0 < path.stat().st_size < 2 * 1024**3:
            raise ValueError(f"Empty or oversized release asset: {path.name}")
        kinds.add(kind)
        artifacts.append({"file": path.name, "kind": kind, "bytes": path.stat().st_size, "sha256": digest(path)})
    if kinds != required:
        raise ValueError("Missing release assets: " + ", ".join(sorted(required - kinds)))
    manifest = dict(data)
    if "android" in required:
        apk = next(directory / entry["file"] for entry in artifacts if entry["kind"] == "android")
        manifest[CERTIFICATE_FIELD] = validate_android_signing_identity(android_identity, apk)
    elif android_identity is not None or CERTIFICATE_FIELD in data:
        raise ValueError("A release without Android cannot include its signing identity")
    if isinstance(notes, Path):
        markdown = notes.read_bytes()
        body, companion = publication_notes(markdown, manifest, os.environ.get("GITHUB_REPOSITORY", "Dwayne1337/cinlum"))
        if companion:
            manifest["full_release_notes"] = companion
            path = directory / FULL_NOTES
            path.write_bytes(markdown)
            files.append(path)
    else:
        body = notes
    manifest.update(artifacts=artifacts, release_notes_sha256=notes_digest(body))
    manifest_path = directory / "release-manifest.json"
    manifest_path.write_bytes(manifest_bytes(manifest))
    checksum_files = sorted([*files, manifest_path])
    (directory / "SHA256SUMS").write_text("".join(f"{digest(path)}  {path.name}\n" for path in checksum_files), encoding="utf-8")
    if isinstance(notes, Path):
        notes.write_bytes(body.encode("utf-8"))
    return manifest


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Validated source checkout to package")
    sub = parser.add_subparsers(dest="command", required=True)
    pack = sub.add_parser("package")
    pack.add_argument("platform", choices=(*PLATFORMS, "android"))
    sub.add_parser("source")
    finish = sub.add_parser("finalize")
    finish.add_argument("--notes", required=True, type=Path, help="Markdown body to index and publish")
    finish.add_argument("--android-signing-identity", type=Path)
    args = parser.parse_args()
    args.root = args.root.resolve()
    if args.command == "package":
        print(package(args.platform, args.root))
    elif args.command == "source":
        print(source_archive(args.root))
    else:
        data = metadata(args.root)
        identity = (json.loads(args.android_signing_identity.read_text(encoding="utf-8"))
                    if args.android_signing_identity else None)
        finalize(args.root / "dist", data, identity, notes=args.notes)
        print("Verified selected release set, manifest and checksums")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError) as error:
        sys.exit(f"Release error: {error}")
