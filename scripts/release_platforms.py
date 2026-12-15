#!/usr/bin/env python3
"""Shared, fail-closed platform selection for nightly packaging and CI."""
from __future__ import annotations

import argparse
import json
import os
import sys

# Keep the release and CI desktop runner matrices identical.
DESKTOP = (
    {"platform": "linux-x64", "runner": "ubuntu-24.04", "name": "Linux x64"},
    {"platform": "linux-arm64", "runner": "ubuntu-24.04-arm", "name": "Linux ARM64"},
    {"platform": "windows-x64", "runner": "windows-2025", "name": "Windows x64"},
    {"platform": "macos-arm64", "runner": "macos-26", "name": "macOS Apple silicon"},
    {"platform": "macos-x64", "runner": "macos-15-intel", "name": "macOS Intel"},
)
ALL_OS = ("macos", "windows", "linux", "android")
ALL_KINDS = {item["platform"] for item in DESKTOP} | {"android", "source"}
OS_NAMES = {"macos": "macOS", "windows": "Windows", "linux": "Linux", "android": "Android"}
DOWNLOAD_NAMES = {
    "macos": "macOS Apple silicon/Intel",
    "windows": "Windows x64",
    "linux": "Linux x64/ARM64",
    "android": "a signed Android APK",
}
CI_JOBS = {
    "dependency-audit", "quality", "desktop", "media-integration",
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


def artifact_suffix(kind: str) -> str:
    if kind not in ALL_KINDS:
        raise ValueError(f"Unknown release artifact kind: {kind}")
    if kind == "android":
        return ".apk"
    if kind == "source" or kind.startswith("linux-"):
        return ".tar.gz"
    return ".zip"


def expected_kinds(data: dict) -> set[str]:
    selected = release_platforms(data)
    return {item["platform"] for item in DESKTOP if item["platform"].split("-")[0] in selected} | (
        {"android"} if "android" in selected else set()
    ) | {"source"}


def ci_selection(platforms: list[str]) -> list[str]:
    # These scopes must never be accepted as release OS selections.
    if platforms in (["metadata"], ["apple"]):
        return platforms
    return validate_platforms(platforms)


def plan(platforms: list[str]) -> dict:
    selected = ci_selection(platforms)
    desktop = [item for item in DESKTOP if item["platform"].split("-")[0] in selected]
    media = [runner for os_name, runner in (("macos", "macos-26"), ("linux", "ubuntu-24.04"))
             if os_name in selected]
    full = selected == list(ALL_OS)
    return {
        "desktop_matrix": {"include": desktop},
        "media_matrix": {"runner": media},
        "has_desktop": bool(desktop),
        "has_media": bool(media),
        "has_android": "android" in selected,
        "full": full,
        "has_apple": full or selected == ["apple"],
    }


def required_ci_jobs(platforms: list[str]) -> set[str]:
    scope = plan(platforms)
    required = {"dependency-audit", "quality"}
    if scope["has_desktop"]:
        required.add("desktop")
    if scope["has_media"]:
        required.add("media-integration")
    if scope["has_apple"]:
        required.update(("apple-simulator", "apple-device"))
    if scope["has_android"]:
        required.update(("android", "android-emulator"))
    return required


def verify_ci_results(platforms: list[str], jobs: dict) -> None:
    if set(jobs) != CI_JOBS:
        raise ValueError("CI job set differs from the expected platform gate")
    required = required_ci_jobs(platforms)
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
    validate = ci_selection if os.environ.get("GITHUB_EVENT_NAME") == "pull_request" else validate_platforms
    selected = validate(json.loads(args.platforms))
    if args.command == "plan":
        scope = plan(selected)
        if args.github_output:
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as handle:
                for key, value in {"platforms": selected, **scope}.items():
                    handle.write(f"{key}={output_value(value)}\n")
        print(json.dumps({"platforms": selected, **scope}, indent=2))
    else:
        verify_ci_results(selected, json.loads(args.results))
        print("Every required platform check passed; only unselected jobs were skipped.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError) as error:
        sys.exit(f"Platform selection error: {error}")
