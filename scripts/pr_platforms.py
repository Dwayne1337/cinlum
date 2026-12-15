"""Limit PR checks only when the complete merge diff is Android-specific."""
from __future__ import annotations

import json
import re
import subprocess
import sys

from release_platforms import ALL_OS

ANDROID_FILES = {
    "scripts/android-dependencies.init.gradle", "scripts/ci/github-android-setup.sh",
    "licenses/android-dependencies.json", "licenses/android-overrides.json",
    "licenses/android-source.json", "licenses/android-source-README.md",
}
COMPANIONS = {"CREDITS.md", "docs/BUILDING.md", "docs/CI.md"}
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
    android = False
    for raw in paths.split(b"\0"):
        path = raw.decode("utf-8", "surrogateescape")
        if not path or path in COMPANIONS:
            continue
        if path in WORKFLOWS:
            if not only_android_pins(git("show", f"{base}:{path}"), git("show", f"{head}:{path}")):
                return list(ALL_OS)
        elif path not in ANDROID_FILES and not path.startswith(
                ("apps/android/", "licenses/android/", "licenses/android-upstream/")):
            return list(ALL_OS)
        android = True
    return ["android"] if android else list(ALL_OS)


if __name__ == "__main__":
    try:
        selected = select(sys.argv[1])
    except subprocess.CalledProcessError:
        print("Cannot compare PR trees, running all platforms", file=sys.stderr)
        selected = list(ALL_OS)
    print(json.dumps(selected, separators=(",", ":")))
