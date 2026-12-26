"""Scope PR checks using the complete merge diff, falling back to all platforms."""
from __future__ import annotations

import json
import re
import subprocess
import sys

from release_platforms import ALL_OS, PR_SCOPES, PR_SELECTIONS

APPLE_BUILD_FILES = {
    "scripts/ci/github-apple.sh", "scripts/ci/github-xcodegen.sh", "scripts/apple-codecs.py",
}
ANDROID_FILES = {
    "scripts/android-dependencies.init.gradle", "scripts/ci/github-android-setup.sh",
    "licenses/android-dependencies.json", "licenses/android-overrides.json",
    "licenses/android-source.json", "licenses/android-source-README.md",
}
METADATA = {
    "README.md", "CONTRIBUTING.md", "SECURITY.md",
    # Runner declarations and release notes are not inputs to native builds.
    "build-manifest.json", ".github/release.yml",
    "scripts/release_notes.py", "scripts/tests/test_release_notes.py",
    # The Download site workflow validates these paths on every matching PR.
    ".github/workflows/download-site.yml", "scripts/tests/download-site.test.cjs",
    "scripts/github_triage.py", "scripts/pr_metadata.py",
    "scripts/tests/test_github_triage.py", "scripts/tests/test_pr_metadata.py",
    "scripts/tests/test_github_ci.py",
    ".github/workflows/pr-metadata-event.yml", ".github/workflows/pr-size.yml",
    ".github/workflows/pr-vouch.yml", ".github/workflows/triage.yml",
    ".github/workflows/triage-item.yml",
}
WORKFLOWS = {".github/workflows/ci.yml", ".github/workflows/release.yml"}
# These actions are used exclusively by Android jobs in these two workflows.
PIN = re.compile(rb"^( +\- uses: (?:actions/setup-java|gradle/actions/setup-gradle)@)"
                 rb"[0-9a-f]{40}(?: +# [^\n]*)?$", re.MULTILINE)


def only_android_pins(before: bytes, after: bytes) -> bool:
    return before != after and PIN.sub(rb"\1", before) == PIN.sub(rb"\1", after)


def select(base: str, head: str = "HEAD") -> list[str]:
    def git(*args: str) -> bytes:
        return subprocess.check_output(["git", *args])

    # Include both sides of renames and avoid Git's path quoting and API file limits.
    paths = git("diff", "--no-renames", "--name-only", "-z", base, head, "--")
    scopes = set()
    for raw in paths.split(b"\0"):
        path = raw.decode("utf-8", "surrogateescape")
        if not path:
            continue
        if path in METADATA or path.startswith("site/") or (path.startswith("docs/") and path.endswith(".md")):
            scopes.add("metadata")
        elif path == "CREDITS.md":
            scopes.add("credits")
        elif path in WORKFLOWS:
            if not only_android_pins(git("show", f"{base}:{path}"), git("show", f"{head}:{path}")):
                return list(ALL_OS)
            scopes.add("android")
        elif path in ANDROID_FILES or path.startswith(
                ("apps/android/", "licenses/android/", "licenses/android-upstream/")):
            scopes.add("android")
        elif path in APPLE_BUILD_FILES:
            scopes.update(("apple", "apple-device"))
        elif path == "scripts/ci/github-test-results.py":
            # Shared by XCTest and both JUnit checks.
            scopes.update(("apple", "android"))
        elif path.startswith("apps/apple/") or path in {
                "scripts/check-home-loading.sh", "scripts/tests/home_loading.swift", "scripts/ci/github-simulator.py",
                "scripts/ci/github-ios-products.sh"}:
            scopes.add("apple")
        elif (path.startswith(("crates/cinlum-desktop/src/", "crates/cinlum-desktop/tests/"))
              or re.fullmatch(r"scripts/tests/desktop_[A-Za-z0-9_]+[.]py", path)):
            scopes.add("desktop")
        elif path.startswith(("crates/cinlum-core/src/", "crates/cinlum-core/tests/")):
            scopes.update(PR_SCOPES)
        else:
            return list(ALL_OS)

    if scopes == {"metadata"}:
        return ["metadata"]
    scopes.discard("metadata")
    if "android" in scopes:
        scopes.discard("credits")
    if not scopes or "credits" in scopes:
        return list(ALL_OS)
    return [scope for scope in PR_SELECTIONS if scope in scopes]


if __name__ == "__main__":
    try:
        selected = select(sys.argv[1])
    except subprocess.CalledProcessError:
        print("Cannot compare PR trees, running all platforms", file=sys.stderr)
        selected = list(ALL_OS)
    print(json.dumps(selected, separators=(",", ":")))
