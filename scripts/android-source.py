#!/usr/bin/env python3
"""Verify and collect the exact Android runtime dependency source for a release.

The reviewed inventory is licenses/android-source.json. Source archives are
downloaded only for --bundle; --check is an offline inventory/coverage check.
No Android SDK, Gradle build, credentials, or third-party Python modules are used.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import zipfile


ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path("licenses/android-source.json")
README = Path("licenses/android-source-README.md")
HEX256 = re.compile(r"[0-9a-f]{64}")
SUPPORTED_ABIS = ("arm64-v8a", "x86_64")


def sha256(path):
    with Path(path).open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def runtime_packages():
    inventory = json.loads((ROOT / "licenses/android-dependencies.json").read_text(encoding="utf-8"))
    return {
        package["id"]: package
        for package in inventory["packages"]
        if "releaseRuntimeClasspath" in package["scopes"]
    }


def safe_relative(value):
    path = PurePosixPath(value)
    if path.is_absolute() or not path.parts or "\\" in value or ":" in value or any(part in ("", ".", "..") for part in path.parts):
        raise ValueError(f"Invalid source bundle path: {value}")
    return path


def validate_manifest(manifest, packages):
    if manifest.get("format_version") != 1:
        raise ValueError("Unsupported Android source manifest")
    records = {record["id"]: record for record in manifest["packages"]}
    if len(records) != len(manifest["packages"]) or set(records) != set(packages):
        raise ValueError("Android source coverage differs from the locked runtime graph; review/update licenses/android-source.json")
    sources = {source["id"]: source for source in manifest["sources"]}
    if len(sources) != len(manifest["sources"]):
        raise ValueError("Duplicate Android source archive ID")
    paths = set()
    referenced = set()
    for identity, package in packages.items():
        record = records[identity]
        if record["artifacts"] != package["artifacts"]:
            raise ValueError(f"Runtime artifact changed without a source review: {identity}")
        disposition = record["disposition"]
        if disposition == "metadata-only":
            if package["artifacts"] or record["sources"]:
                raise ValueError(f"A binary component cannot be metadata-only: {identity}")
        elif disposition == "empty-artifact":
            if not package["artifacts"] or record.get("verified_code_entries") != 0 or not record.get("note"):
                raise ValueError(f"Missing empty-artifact verification: {identity}")
        elif disposition != "source-provided" or not record["sources"]:
            raise ValueError(f"Missing runtime source: {identity}")
        for source_id in record["sources"]:
            if source_id not in sources:
                raise ValueError(f"Unresolved source archive {source_id} for {identity}")
            referenced.add(source_id)
    if referenced != set(sources):
        raise ValueError("Source manifest contains unreferenced archives")
    for source in sources.values():
        path = safe_relative(source["path"]).as_posix()
        if path in paths:
            raise ValueError(f"Duplicate source archive path: {path}")
        paths.add(path)
        if not source["url"].startswith("https://") or not HEX256.fullmatch(source["sha256"]):
            raise ValueError(f"Source URL/hash is not pinned: {source['id']}")
        if not isinstance(source["bytes"], int) or not 0 < source["bytes"] < 512 * 1024**2:
            raise ValueError(f"Invalid source size: {source['id']}")
        if source["kind"] not in ("maven-sources", "upstream-source"):
            raise ValueError(f"Unknown source kind: {source['id']}")
        if source["kind"] == "upstream-source":
            revision = source.get("revision", "")
            if not re.fullmatch(r"[0-9a-f]{40}", revision) or revision not in source["url"]:
                raise ValueError(f"Native/upstream source must use an immutable revision: {source['id']}")
        normalization = source.get("normalization")
        if normalization is not None:
            if normalization != "canonical-tar" or source["kind"] != "upstream-source":
                raise ValueError(f"Unsupported archive normalization: {source['id']}")
            file_paths = set()
            for entry in source["files"]:
                relative = safe_relative(entry["path"]).as_posix()
                if relative in file_paths or not HEX256.fullmatch(entry["sha256"]):
                    raise ValueError(f"Invalid pinned source file: {relative}")
                if not isinstance(entry["bytes"], int) or entry["bytes"] < 0 or entry["mode"] not in (0o644, 0o755):
                    raise ValueError(f"Invalid source file size/mode: {relative}")
                file_paths.add(relative)
            if not set(source["required_files"]) <= file_paths:
                raise ValueError(f"Required build sources absent from canonical archive: {source['id']}")
    libraries = manifest["native_libraries"]
    if "libcinlum_core.so" not in libraries:
        raise ValueError("Source manifest must account for the Cinlum native core")
    for library, info in libraries.items():
        if not re.fullmatch(r"lib[A-Za-z0-9_.-]+\.so", library):
            raise ValueError(f"Invalid native library name: {library}")
        for source_id in info.get("sources", []):
            if source_id not in sources:
                raise ValueError(f"No source archive for native library {library}")
        if library != "libcinlum_core.so" and not info.get("sources"):
            raise ValueError(f"Missing native source: {library}")
    return manifest


def load_manifest():
    manifest = json.loads((ROOT / MANIFEST).read_text(encoding="utf-8"))
    validate_manifest(manifest, runtime_packages())
    settings = (ROOT / "apps/android/settings.gradle.kts").read_text(encoding="utf-8")
    if manifest["rustls_maven_repository"] not in settings:
        raise ValueError("Rustls Maven repository differs from the reviewed source manifest")
    return manifest


def verify_archive(path, source):
    if Path(path).stat().st_size != source["bytes"] or sha256(path) != source["sha256"]:
        raise ValueError(f"Source bytes/hash differ from the reviewed manifest: {source['id']}")
    if source["kind"] == "maven-sources":
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
            count = sum(name.endswith((".java", ".kt", ".c", ".cc", ".cpp", ".h", ".rs")) for name in names)
            if count != source["source_files"]:
                raise ValueError(f"Source content differs for {source['id']}")
    else:
        with tarfile.open(path, "r:*") as archive:
            names = {member.name for member in archive.getmembers() if member.isfile()}
            for required in source["required_files"]:
                if required not in names:
                    raise ValueError(f"Missing upstream source/build file {required} in {source['id']}")


def canonicalize_tar(downloaded, destination, source):
    """Gitiles sets download-time tar metadata; pin and preserve every file byte.

    Only archive metadata is replaced. A portable uncompressed USTAR avoids
    compression-library differences; the surrounding release tar is compressed.
    """
    expected = {entry["path"]: entry for entry in source["files"]}
    contents = {}
    with tarfile.open(downloaded, "r:gz") as archive:
        for member in archive.getmembers():
            name = safe_relative(member.name).as_posix()
            if member.isdir():
                continue
            if not member.isfile() or name not in expected or name in contents:
                raise ValueError(f"Unexpected native source archive entry: {member.name}")
            entry = expected[name]
            if member.size != entry["bytes"] or member.mode & 0o777 != entry["mode"]:
                raise ValueError(f"Source file size/mode changed: {name}")
            data = archive.extractfile(member).read()
            if hashlib.sha256(data).hexdigest() != entry["sha256"]:
                raise ValueError(f"Native source file content changed: {name}")
            contents[name] = data
    if set(contents) != set(expected):
        raise ValueError("Pinned native source archive is missing source/build files")
    with tarfile.open(destination, "w", format=tarfile.USTAR_FORMAT) as archive:
        for name in sorted(contents):
            info = tarfile.TarInfo(name)
            info.size = len(contents[name])
            info.mode = expected[name]["mode"]
            info.mtime = 0
            archive.addfile(info, io.BytesIO(contents[name]))


def collect(source, cache):
    cached = cache / source["sha256"]
    if cached.is_file():
        verify_archive(cached, source)
        return cached
    last_error = None
    for attempt in range(3):
        temporary = None
        try:
            request = urllib.request.Request(source["url"], headers={"User-Agent": "Cinlum-source-collector/1"})
            with urllib.request.urlopen(request, timeout=60) as response:
                with tempfile.NamedTemporaryFile(dir=cache, prefix="download-", delete=False) as handle:
                    temporary = Path(handle.name)
                    received = 0
                    while chunk := response.read(1024 * 1024):
                        received += len(chunk)
                        if received > source.get("max_download_bytes", source["bytes"]):
                            raise ValueError(f"Source download exceeds pinned size: {source['id']}")
                        handle.write(chunk)
            if source.get("normalization") == "canonical-tar":
                normalized = temporary.with_suffix(".canonical")
                try:
                    canonicalize_tar(temporary, normalized, source)
                except BaseException:
                    normalized.unlink(missing_ok=True)
                    raise
                temporary.unlink()
                temporary = normalized
            verify_archive(temporary, source)
            temporary.replace(cached)
            return cached
        except (OSError, urllib.error.URLError) as error:
            last_error = error
            if attempt < 2:
                time.sleep(2**attempt)
        finally:
            if temporary is not None:
                temporary.unlink(missing_ok=True)
    raise ValueError(f"Cannot collect required runtime source {source['id']}: {last_error}")


def bundle(destination, manifest, cache=None):
    destination = destination.resolve()
    if destination == ROOT or destination.is_relative_to(ROOT / "licenses"):
        raise ValueError("Choose a separate source staging directory")
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="cinlum-android-source-cache-") as temporary:
        cache = (cache or Path(temporary)).resolve()
        cache.mkdir(parents=True, exist_ok=True)
        def copy_source(source):
            downloaded = collect(source, cache)
            target = destination / safe_relative(source["path"])
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(downloaded, target)
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(copy_source, manifest["sources"]))
    shutil.copyfile(ROOT / MANIFEST, destination / "manifest.json")
    shutil.copyfile(ROOT / README, destination / "README.md")
    size = sum(source["bytes"] for source in manifest["sources"])
    print(f"Collected {len(manifest['sources'])} verified Android source archives ({size} bytes) for {len(manifest['packages'])} runtime components.")


def verify_apk(apk, manifest):
    expected = {f"lib/{abi}/{library}" for abi in SUPPORTED_ABIS for library in manifest["native_libraries"]}
    with zipfile.ZipFile(apk) as archive:
        actual = {name for name in archive.namelist() if name.startswith("lib/") and name.endswith(".so")}
    if actual != expected:
        raise ValueError("APK native libraries differ from verified source coverage: "
                         + ", ".join(sorted(actual ^ expected)))
    print(f"Verified source coverage for all {len(expected)} APK native library/ABI pairs.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--check", action="store_true")
    modes.add_argument("--bundle", type=Path, metavar="DESTINATION")
    modes.add_argument("--verify-apk", type=Path, metavar="APK")
    parser.add_argument("--cache", type=Path, help="Optional verified download cache for --bundle")
    args = parser.parse_args()
    if args.cache and not args.bundle:
        parser.error("--cache is used only with --bundle")
    manifest = load_manifest()
    if args.bundle:
        bundle(args.bundle, manifest, args.cache)
    elif args.verify_apk:
        verify_apk(args.verify_apk, manifest)
    else:
        print(f"Verified Android source manifest for {len(manifest['packages'])} locked runtime components.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, tarfile.TarError, zipfile.BadZipFile) as error:
        sys.exit(f"Android source error: {error}")
