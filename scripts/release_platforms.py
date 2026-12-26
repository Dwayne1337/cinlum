#!/usr/bin/env python3
"""Shared, fail-closed platform selection for nightly packaging and CI."""
from __future__ import annotations

import argparse
import json
import os
import sys

# Full CI and packaging use the same runner matrix.
DESKTOP = (
    {"platform": "linux-x64", "runner": "ubuntu-24.04", "name": "Linux x64"},
    {"platform": "linux-arm64", "runner": "ubuntu-24.04-arm", "name": "Linux ARM64"},
    {"platform": "windows-x64", "runner": "windows-2025", "name": "Windows x64"},
    {"platform": "macos-arm64", "runner": "macos-26", "name": "macOS Apple silicon"},
)
ALL_OS = ("macos", "windows", "linux", "android")
PR_SCOPES = ("desktop", "apple", "android")
# Build helpers also run on device architectures. Ordinary shared-core changes
# keep the standard PR matrix without unsigned device compiles.
PR_SELECTIONS = (*PR_SCOPES, "apple-device")
ALL_KINDS = {item["platform"] for item in DESKTOP} | {"android", "source"}
OS_NAMES = {"macos": "macOS", "windows": "Windows", "linux": "Linux", "android": "Android"}
DOWNLOAD_NAMES = {
    "macos": "macOS Apple silicon",
    "windows": "Windows x64",
    "linux": "Linux x64/ARM64",
    "android": "a signed Android APK",
}
CI_JOBS = {
    "dependency-audit", "plan", "quality", "desktop", "desktop-package",
    "apple-simulator", "apple-device", "android", "android-emulator",
}


def validate_platforms(value: object) -> list[str]:
    if (not isinstance(value, list) or not value
            or any(not isinstance(item, str) or item not in ALL_OS for item in value)
            or len(set(value)) != len(value)):
        raise ValueError("Select at least one valid OS (macos, windows, linux, android), without duplicates")
    return [item for item in ALL_OS if item in value]


def release_platforms(data: dict) -> list[str]:
    # Old manifests did not have this field and must still contain every asset.
    selected = validate_platforms(data.get("platforms", list(ALL_OS)))
    if data.get("channel") == "stable" and selected != list(ALL_OS):
        raise ValueError("Stable releases must include all platforms")
    return selected


def source_nightly_platforms(data: dict) -> list[str]:
    if data.get("source_nightly"):
        if data.get("channel") != "stable":
            raise ValueError("Only a stable release can record its source nightly platforms")
        return validate_platforms(data.get("source_nightly_platforms", list(ALL_OS)))
    if data.get("source_nightly_platforms", []) != []:
        raise ValueError("Source nightly platforms require a selected source nightly")
    return []


INSTALLERS = {"macos-arm64": ".pkg", "windows-x64": ".exe",
              "linux-x64": ".AppImage", "linux-arm64": ".AppImage"}


# Velopack installs to %LOCALAPPDATA%/<id>. Cinlum's profile already lives
# under %LOCALAPPDATA%/cinlum, which is the same directory on Windows.
WINDOWS_PACKAGE_ID = "Cinlum.Desktop"


def package_id(data: dict, platform: str) -> str:
    if platform == "windows-x64" and "windows_package_id" in data:
        if data["windows_package_id"] != WINDOWS_PACKAGE_ID:
            raise ValueError("Unknown Windows package ID")
        return WINDOWS_PACKAGE_ID
    # Published 1.0.0 manifests used the same ID on all platforms.
    return "Cinlum"


def artifact_name(data: dict, kind: str) -> str:
    """Map new installers and archived release manifests to exact GitHub filenames."""
    version = data["version"]
    if data.get("desktop_format") == "velopack":
        if kind.endswith("-feed"):
            return f"releases.{kind.removesuffix('-feed')}.json"
        if kind.endswith("-update"):
            platform = kind.removesuffix("-update")
            return f"{package_id(data, platform)}-{version}-{platform}-full.nupkg"
        if kind in INSTALLERS:
            return f"Cinlum-{version}-{kind}{INSTALLERS[kind]}"
    return f"Cinlum-{version}-{kind}{artifact_suffix(kind)}"


def artifact_suffix(kind: str) -> str:
    if kind not in ALL_KINDS and kind != "macos-x64":
        raise ValueError(f"Unknown release artifact kind: {kind}")
    if kind == "android":
        return ".apk"
    if kind == "source" or kind.startswith("linux-"):
        return ".tar.gz"
    return ".zip"


def expected_kinds(data: dict) -> set[str]:
    selected = release_platforms(data)
    kinds = {item["platform"] for item in DESKTOP if item["platform"].split("-")[0] in selected} | (
        {"android"} if "android" in selected else set()
    ) | {"source"}
    if "desktop_format" in data:
        if data["desktop_format"] != "velopack":
            raise ValueError("Unknown desktop release format")
        kinds.update({f"{platform}-{role}" for platform in kinds & INSTALLERS.keys()
                      for role in ("feed", "update")})
    return kinds


def historical_kinds(manifest: dict) -> set[str]:
    """Read frozen drafts and releases independently of the current Mac runner matrix."""
    kinds = expected_kinds(manifest)
    if "macos" in release_platforms(manifest):
        kinds.add("macos-arm64")
        if "macos_architectures" not in manifest:
            kinds.add("macos-x64")
        elif manifest["macos_architectures"] == ["arm64"]:
            kinds.discard("macos-x64")
        else:
            raise ValueError("Invalid macOS release architectures")
    return kinds


def ci_selection(platforms: list[str], pull_request: bool) -> list[str]:
    if not pull_request or platforms == list(ALL_OS):
        return validate_platforms(platforms)
    if platforms == ["metadata"]:
        return platforms
    if (not isinstance(platforms, list) or not platforms
            or any(item not in PR_SELECTIONS for item in platforms)
            or ("apple-device" in platforms and "apple" not in platforms)
            or len(set(platforms)) != len(platforms)):
        raise ValueError("Invalid PR scope")
    return [item for item in PR_SELECTIONS if item in platforms]


def plan(platforms: list[str], *, pull_request: bool = False) -> dict:
    selected = ci_selection(platforms, pull_request)
    full = selected == list(ALL_OS)
    fast = pull_request and not full
    desktop = []
    for item in DESKTOP:
        if fast:
            if "desktop" not in selected or item["platform"] == "linux-arm64":
                continue
        elif item["platform"].split("-")[0] not in selected:
            continue
        desktop.append({**item, "media": item["platform"] in ("linux-x64", "macos-arm64")})
    # Keep macOS packaging on the test runner to avoid another Apple queue.
    bundles = [] if fast else [row for row in desktop if row["platform"] != "macos-arm64"]
    return {
        "desktop_matrix": {"include": desktop},
        "bundle_matrix": {"include": bundles},
        "has_bundles": bool(bundles),
        "android_apis": [33, 36],
        "has_desktop": bool(desktop),
        "has_android": "android" in selected,
        "full": full,
        "fast": fast,
        "has_apple": full or "apple" in selected,
        "has_apple_device": full or "apple-device" in selected,
    }


def required_ci_jobs(platforms: list[str], *, pull_request: bool = False) -> set[str]:
    scope = plan(platforms, pull_request=pull_request)
    required = {"dependency-audit", "plan", "quality"}
    if scope["has_desktop"]:
        required.add("desktop")
    if scope["has_bundles"]:
        required.add("desktop-package")
    if scope["has_apple"]:
        required.add("apple-simulator")
    if scope["has_apple_device"]:
        required.add("apple-device")
    if scope["has_android"]:
        required.update(("android", "android-emulator"))
    return required


def verify_ci_results(platforms: list[str], jobs: dict, *, pull_request: bool = False) -> None:
    if set(jobs) != CI_JOBS:
        raise ValueError("CI job set differs from the expected platform gate")
    required = required_ci_jobs(platforms, pull_request=pull_request)
    failures = [name for name, result in jobs.items()
                if result.get("result") != ("success" if name in required else "skipped")]
    if failures:
        raise ValueError("CI jobs did not finish in their expected state: " + ", ".join(sorted(failures)))


def output_value(value) -> str:
    if isinstance(value, (list, dict, bool)):
        return json.dumps(value, separators=(",", ":"))
    return str(value)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    matrix = sub.add_parser("plan")
    matrix.add_argument("--platforms", required=True)
    matrix.add_argument("--github-output", action="store_true")
    verify = sub.add_parser("verify-ci")
    verify.add_argument("--platforms", required=True)
    verify.add_argument("--results", required=True)
    args = parser.parse_args()
    pull_request = os.environ.get("GITHUB_EVENT_NAME") == "pull_request"
    selected = ci_selection(json.loads(args.platforms), pull_request)
    if args.command == "plan":
        scope = plan(selected, pull_request=pull_request)
        if args.github_output:
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
                for key, value in {"platforms": selected, **scope}.items():
                    handle.write(f"{key}={output_value(value)}\n")
        print(json.dumps({"platforms": selected, **scope}, indent=2))
    else:
        verify_ci_results(selected, json.loads(args.results), pull_request=pull_request)
        print("Every required platform check passed; only unselected jobs were skipped.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError) as error:
        sys.exit(f"Platform selection error: {error}")
