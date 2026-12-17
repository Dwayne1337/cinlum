#!/usr/bin/env python3
"""Synchronize Cinlum's version mirrors and stamp immutable release builds.

VERSION is the only hand-edited version. Run set X.Y.Z to update all mirrors.
A release stamp changes the build workspace only; it is never committed.
"""
from __future__ import annotations

import argparse
import contextlib
import datetime as dt
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
import tomllib

from release_platforms import (ALL_OS, WINDOWS_PACKAGE_ID, output_value, release_platforms,
                               source_nightly_platforms, validate_platforms)

ROOT = Path(__file__).resolve().parents[1]
SEMVER = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
SHA = re.compile(r"[0-9a-f]{40}")
VERSION_CODE = r"^        versionCode = ([0-9]+)[ \t]*$"
WORKSPACE_PACKAGES = {"cinlum-core", "cinlum-desktop", "uniffi-bindgen"}


def base_version(root: Path = ROOT) -> str:
    version = (root / "VERSION").read_text(encoding="utf-8").strip()
    return validate_base(version)


def validate_base(version: str) -> str:
    match = SEMVER.fullmatch(version)
    if not match or any(int(part) > 65535 for part in match.groups()):
        raise ValueError("VERSION must be X.Y.Z, without leading zeros; each part <= 65535")
    return version


def mirror_edits(version: str, build: int, base: str | None, root: Path) -> dict[Path, str]:
    base = base or version
    # Stage all edits in memory so a missing or ambiguous marker leaves the
    # checkout intact, including files with multiple independent markers.
    edits = {}

    def replace_exact(path: Path, pattern: str, replacement: str, count: int) -> None:
        text = edits[path] if path in edits else path.read_text(encoding="utf-8")
        result, matches = re.subn(pattern, lambda _: replacement, text, flags=re.MULTILINE)
        if matches != count:
            raise ValueError(f"{path}: expected {count} version markers, found {matches}")
        edits[path] = result

    replace_exact(
        root / "Cargo.toml",
        r'(?<=\[workspace\.package\]\n)version = "[^"]+"',
        f'version = "{version}"', 1,
    )
    lock_path = root / "Cargo.lock"
    lock = lock_path.read_text(encoding="utf-8")
    for package in sorted(WORKSPACE_PACKAGES):
        pattern = rf'(\[\[package\]\]\nname = "{re.escape(package)}"\nversion = ")[^"]+(")'
        lock, matches = re.subn(pattern, lambda m: m[1] + version + m[2], lock)
        if matches != 1:
            raise ValueError(f"Cargo.lock must contain exactly one {package} package")
    edits[lock_path] = lock
    replace_exact(
        root / "apps/apple/project.yml",
        r'        MARKETING_VERSION: "[^"]+"',
        f'        MARKETING_VERSION: "{base}"', 2,
    )
    replace_exact(
        root / "apps/apple/project.yml",
        r'        CURRENT_PROJECT_VERSION: "[^"]+"',
        f'        CURRENT_PROJECT_VERSION: "{build}"', 2,
    )
    replace_exact(
        root / "apps/android/app/build.gradle.kts",
        VERSION_CODE, f"        versionCode = {build}", 1,
    )
    replace_exact(
        root / "apps/android/app/build.gradle.kts",
        r'        versionName = "[^"]+"', f'        versionName = "{version}"', 1,
    )
    replace_exact(
        root / "scripts/build-desktop.sh",
        r"    <key>CFBundleShortVersionString</key>\n    <string>[^<]+</string>",
        f"    <key>CFBundleShortVersionString</key>\n    <string>{base}</string>", 1,
    )
    replace_exact(
        root / "scripts/build-desktop.sh",
        r"    <key>CFBundleVersion</key>\n    <string>[^<]+</string>",
        f"    <key>CFBundleVersion</key>\n    <string>{build}</string>", 1,
    )
    edits[root / "VERSION"] = base + "\n"
    return edits


def restore_original(path: Path, original: bytes, mode: int) -> None:
    # Never truncate before writing. A failed open or first write must leave
    # the installed file intact. Retry a transient failure from the beginning.
    for attempt in range(2):
        try:
            with path.open("r+b" if path.exists() else "xb", buffering=0) as handle:
                remaining = memoryview(original)
                while remaining:
                    written = handle.write(remaining)
                    if not written:
                        raise OSError("No progress writing original contents")
                    remaining = remaining[written:]
                handle.truncate(len(original))
            path.chmod(mode)
            if path.read_bytes() != original:
                raise OSError("Restored contents differ from the original")
            return
        except OSError:
            if attempt:
                raise


@contextlib.contextmanager
def install_edits(edits: dict[Path, str | None]):
    # Stage only new contents beside their destinations so each rename is
    # atomic. Keep original bytes in memory until all checks and outputs finish.
    originals = {}
    staged = {}
    installed = []
    try:
        for path, content in edits.items():
            if path.exists():
                mode = stat.S_IMODE(path.stat().st_mode)
                # A writable parent may permit replacing a read-only file, but
                # restoring its original contents in place would then fail.
                if not mode & 0o222 or not os.access(path, os.W_OK):
                    raise PermissionError(f"Version file is not writable: {path}")
                originals[path] = (path.read_bytes(), mode)
            if content is None:
                continue
            with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                             delete=False) as handle:
                staged[path] = Path(handle.name)
                handle.write(content)
            if path in originals:
                staged[path].chmod(originals[path][1])

        # Validate the staged files and close any workflow output before
        # replacing even the first original. Only installation can need repair.
        yield staged
        for path, content in edits.items():
            if content is None:
                path.unlink(missing_ok=True)
            else:
                os.replace(staged[path], path)
            installed.append(path)
    except BaseException as error:
        for path in reversed(installed):
            try:
                if path in originals:
                    restore_original(path, *originals[path])
                else:
                    path.unlink(missing_ok=True)
            except OSError as restore_error:
                error.add_note(f"Could not restore {path}: {restore_error}")
        raise
    finally:
        for temporary in staged.values():
            temporary.unlink(missing_ok=True)


def sync(version: str, build: int = 1, base: str | None = None, root: Path = ROOT) -> None:
    with install_edits(mirror_edits(version, build, base, root)):
        pass


def check(root: Path = ROOT, *, staged: dict[Path, Path] | None = None) -> None:
    def mirror(relative: str) -> Path:
        path = root / relative
        return path if staged is None else staged[path]

    base = validate_base(mirror("VERSION").read_text(encoding="utf-8").strip())
    stamp_path = root / "release-version.json"
    if staged is not None:
        stamp_path = staged.get(stamp_path)
    stamp = None
    if stamp_path is not None and stamp_path.exists():
        stamp = json.loads(stamp_path.read_text(encoding="utf-8"))
        if not isinstance(stamp, dict):
            raise ValueError("Release stamp must be a JSON object")
        if not isinstance(stamp.get("commit"), str) or not SHA.fullmatch(stamp["commit"]):
            raise ValueError("Release stamp requires a full lowercase Git commit SHA")
        if stamp.get("channel") not in ("stable", "nightly"):
            raise ValueError("Release stamp channel must be stable or nightly")
        release_platforms(stamp)
        source_nightly_platforms(stamp)
    version = stamp["version"] if stamp is not None else base
    build = stamp["build"] if stamp is not None else 1
    if stamp is not None and stamp["base_version"] != base:
        raise ValueError("Release stamp base differs from VERSION")
    cargo = tomllib.loads(mirror("Cargo.toml").read_text(encoding="utf-8"))
    if cargo["workspace"]["package"]["version"] != version:
        raise ValueError("Cargo.toml version differs from VERSION/stamp")
    lock = tomllib.loads(mirror("Cargo.lock").read_text(encoding="utf-8"))
    for name in WORKSPACE_PACKAGES:
        versions = [p["version"] for p in lock["package"] if p["name"] == name]
        if versions != [version]:
            raise ValueError(f"Cargo.lock {name} differs from VERSION/stamp")
    xcode = mirror("apps/apple/project.yml").read_text(encoding="utf-8")
    if re.findall(r'MARKETING_VERSION: "([^"]+)"', xcode) != [base, base]:
        raise ValueError("Apple marketing versions differ from VERSION")
    if re.findall(r'CURRENT_PROJECT_VERSION: "([^"]+)"', xcode) != [str(build), str(build)]:
        raise ValueError("Apple build numbers differ from expected build")
    gradle = mirror("apps/android/app/build.gradle.kts").read_text(encoding="utf-8")
    if re.findall(r'versionName = "([^"]+)"', gradle) != [version]:
        raise ValueError("Android version differs from VERSION/stamp")
    if re.findall(VERSION_CODE, gradle, re.MULTILINE) != [str(build)]:
        raise ValueError("Android versionCode differs from expected build")
    desktop = mirror("scripts/build-desktop.sh").read_text(encoding="utf-8")
    for key, expected in (("CFBundleShortVersionString", base), ("CFBundleVersion", str(build))):
        actual = re.findall(rf"<key>{key}</key>\s*<string>([^<]+)</string>", desktop)
        if actual != [expected]:
            raise ValueError(f"macOS {key} differs from VERSION/stamp")
    print(f"Version mirrors agree: {version} (build {build})")


def describe(channel: str, build: int, sha: str, date: str | None = None, root: Path = ROOT,
             *, base: str | None = None, source_nightly: str = "", previous_tag: str = "",
             previous_commit: str = "", workflow_sha: str | None = None, platforms: list[str] | None = None,
             nightly_platforms: list[str] | None = None, nightly_identity: dict | None = None) -> dict:
    if channel not in {"stable", "nightly"}:
        raise ValueError("channel must be stable or nightly")
    if not 1 <= build <= 2_100_000_000:
        raise ValueError("build must fit Android's positive versionCode range")
    if not SHA.fullmatch(sha):
        raise ValueError("sha must be a full lowercase Git commit SHA")
    workflow_sha = workflow_sha or sha
    if not SHA.fullmatch(workflow_sha):
        raise ValueError("workflow sha must be a full lowercase Git commit SHA")
    date = date or dt.datetime.now(dt.timezone.utc).strftime("%Y%m%d")
    if not re.fullmatch(r"20[0-9]{6}", date):
        raise ValueError("date must be YYYYMMDD")
    dt.datetime.strptime(date, "%Y%m%d")
    source_version = base_version(root)
    base = validate_base(base) if base is not None else source_version
    if tuple(map(int, base.split("."))) < tuple(map(int, source_version.split("."))):
        raise ValueError("Release base cannot be older than the source VERSION")
    if source_nightly and (channel != "stable" or not re.fullmatch(
        rf"v{re.escape(base)}-nightly\.20[0-9]{{6}}\.[1-9][0-9]*", source_nightly
    )):
        raise ValueError("Stable source nightly must preview the selected base version")
    if previous_tag and not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-nightly\.20[0-9]{6}\.[1-9][0-9]*)?", previous_tag):
        raise ValueError("Previous release must be a Cinlum version tag")
    if bool(previous_tag) != bool(previous_commit) or (previous_commit and not SHA.fullmatch(previous_commit)):
        raise ValueError("Previous release requires both its tag and a full lowercase commit SHA")
    version = base if channel == "stable" else f"{base}-nightly.{date}.{build}"
    if nightly_identity is not None and (not isinstance(nightly_identity, dict)
                                         or bool(nightly_identity) != bool(source_nightly)):
        raise ValueError("Source nightly identity must match the selected nightly")
    scope = {"channel": channel, "source_nightly": source_nightly,
             "platforms": list(ALL_OS) if platforms is None else platforms}
    if nightly_platforms is not None:
        scope["source_nightly_platforms"] = nightly_platforms
    return {
        "name": "Cinlum", "version": version, "base_version": base, "desktop_format": "velopack",
        "windows_package_id": WINDOWS_PACKAGE_ID,
        "platforms": release_platforms(scope),
        "source_nightly_platforms": source_nightly_platforms(scope),
        "source_nightly_identity": nightly_identity or {},
        "build": build, "channel": channel, "commit": sha,
        "date": date, "tag": f"v{version}", "website": "https://cinlum.com",
        "source_version": source_version, "source_nightly": source_nightly,
        "previous_tag": previous_tag, "previous_commit": previous_commit, "workflow_commit": workflow_sha,
    }


def write_output(metadata: dict, handle) -> None:
    for key, value in metadata.items():
        line = f"{key}={output_value(value)}\n"
        if handle.write(line) != len(line):
            raise OSError("Incomplete GitHub output write")


def stamp(metadata: dict, root: Path = ROOT, *, output: str | None = None) -> None:
    # Reject invalid scope before mutating any files.
    release_platforms(metadata)
    source_nightly_platforms(metadata)
    # Release versions are stamped only in the build checkout, never pushed to main.
    edits = mirror_edits(metadata["version"], metadata["build"], metadata["base_version"], root)
    stamp_path = root / "release-version.json"
    if stamp_path.exists():
        raise ValueError("Checkout is already stamped. Use a fresh source checkout.")
    if output is not None:
        destination = Path(output)
        if (destination.resolve() == stamp_path.resolve()
                or destination.exists() and any(destination.samefile(path) for path in edits)):
            raise ValueError("GitHub output must be separate from version files")
    edits[stamp_path] = json.dumps(metadata, indent=2) + "\n"
    with install_edits(edits) as staged:
        check(root, staged=staged)
        if output is not None:
            with open(output, "a", encoding="utf-8") as handle:
                write_output(metadata, handle)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Source checkout to stamp or validate")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    setter = commands.add_parser("set")
    setter.add_argument("version")
    for command in ("describe", "stamp"):
        sub = commands.add_parser(command)
        sub.add_argument("--channel", choices=("stable", "nightly"), required=True)
        sub.add_argument("--build", type=int, required=True)
        sub.add_argument("--sha", required=True)
        sub.add_argument("--date")
        sub.add_argument("--base-version", help="Resolved nightly candidate's numeric release version")
        sub.add_argument("--source-nightly", default="", help="Published nightly promoted to stable")
        sub.add_argument("--previous-tag", default="", help="Previous release used for the change list")
        sub.add_argument("--previous-commit", default="", help="Exact commit of the previous release tag")
        sub.add_argument("--workflow-sha", help="Reviewed release tooling commit; may be newer than the app source")
        sub.add_argument("--platforms", default=json.dumps(list(ALL_OS)))
        sub.add_argument("--source-nightly-platforms", help="JSON OS list of the promoted nightly")
        sub.add_argument("--source-nightly-identity", help="Frozen release ID and GitHub asset digests/IDs")
        sub.add_argument("--github-output", action="store_true")
    args = parser.parse_args()
    args.root = args.root.resolve()
    if args.command == "check":
        check(args.root)
    elif args.command == "set":
        edits = mirror_edits(validate_base(args.version), 1, None, args.root)
        with install_edits({**edits, args.root / "release-version.json": None}) as staged:
            check(args.root, staged=staged)
    else:
        metadata = describe(args.channel, args.build, args.sha, args.date, args.root,
                            base=args.base_version, source_nightly=args.source_nightly,
                            previous_tag=args.previous_tag, previous_commit=args.previous_commit,
                            workflow_sha=args.workflow_sha,
                            platforms=validate_platforms(json.loads(args.platforms)),
                            nightly_identity=json.loads(args.source_nightly_identity)
                            if args.source_nightly_identity is not None else None,
                            nightly_platforms=json.loads(args.source_nightly_platforms)
                            if args.source_nightly_platforms is not None else None)
        output = os.environ.get("GITHUB_OUTPUT") if args.github_output else None
        if args.github_output and not output:
            raise ValueError("GITHUB_OUTPUT is required")
        if args.command == "stamp":
            stamp(metadata, args.root, output=output)
        elif output is not None:
            with open(output, "a", encoding="utf-8") as handle:
                write_output(metadata, handle)
        if output is None:
            print(json.dumps(metadata, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError) as error:
        for note in getattr(error, "__notes__", ()):
            print(note, file=sys.stderr)
        sys.exit(f"Version error: {error}")

