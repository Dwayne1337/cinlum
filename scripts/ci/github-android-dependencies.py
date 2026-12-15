#!/usr/bin/env python3
"""Prepare GitHub's Android dependency snapshot from one verified main commit.

This program makes no network requests and never builds contributor code. The
separate main-only workflow submits its output after the exact commit passes CI.
"""

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = "apps/android/app/build.gradle.kts"
LOCKFILE = "apps/android/app/gradle.lockfile"
INVENTORY = "licenses/android-dependencies.json"
SCOPES = frozenset({
    "releaseRuntimeClasspath", "debugUnitTestRuntimeClasspath", "debugAndroidTestRuntimeClasspath",
})
MAVEN_PART = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._-]{0,255}\Z")
MAVEN_VERSION = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+~-]{0,255}\Z")
# AGP locks internal tooling configurations such as _internal-unified-test-platform-core.
# Only exact names in SCOPES are published.
GRADLE_SCOPE = re.compile(r"[A-Za-z_][A-Za-z0-9_-]*\Z")


def coordinate_parts(identifier):
    if not isinstance(identifier, str):
        raise ValueError("Maven coordinates must be strings")
    fields = identifier.split(":")
    if (len(fields) != 3 or not all(MAVEN_PART.fullmatch(value) for value in fields[:2])
            or not MAVEN_VERSION.fullmatch(fields[2]) or fields[2].endswith("+")
            or fields[2] in {"latest.release", "latest.integration"}):
        raise ValueError(f"Invalid or unresolved Maven coordinate: {identifier!r}")
    return fields


def locked_scopes(text):
    """Return every locked package's membership in the inventoried classpaths."""
    if not isinstance(text, str):
        raise ValueError("Gradle lockfile must be text")
    result = {}
    seen = set()
    empty_scopes = set()
    populated_scopes = set()
    for line in text.splitlines():
        if not line or line.startswith("#"):
            continue
        identifier, separator, raw_scopes = line.partition("=")
        scopes = raw_scopes.split(",") if raw_scopes else []
        if (not separator or identifier in seen or len(scopes) != len(set(scopes))
                or not all(GRADLE_SCOPE.fullmatch(scope) for scope in scopes)):
            raise ValueError("Malformed or duplicate Gradle lockfile entry")
        seen.add(identifier)
        if identifier == "empty":
            empty_scopes = set(scopes)
            continue
        coordinate_parts(identifier)
        if not scopes:
            raise ValueError("A locked dependency has no classpath")
        populated_scopes.update(scopes)
        included = set(scopes) & SCOPES
        if included:
            result[identifier] = included
    if not result or empty_scopes & populated_scopes:
        raise ValueError("Gradle lockfile is empty or has contradictory classpaths")
    return result


def resolved_dependencies(inventory, lock_text):
    if (not isinstance(inventory, dict) or type(inventory.get("format_version")) is not int
            or inventory["format_version"] != 1 or not isinstance(inventory.get("packages"), list)
            or not inventory["packages"]):
        raise ValueError("Android dependency inventory is missing or has an unsupported format")
    actual_scopes = {}
    resolved = {}
    for package in inventory["packages"]:
        if not isinstance(package, dict):
            raise ValueError("Android dependency inventory contains an invalid package")
        fields = [package.get(key) for key in ("group", "name", "version")]
        if not all(isinstance(value, str) for value in fields):
            raise ValueError("Android dependency inventory contains incomplete coordinates")
        identifier = ":".join(fields)
        coordinate_parts(identifier)
        if package.get("id") != identifier or identifier in actual_scopes:
            raise ValueError("Android dependency inventory contains mismatched or duplicate coordinates")
        scopes = package.get("scopes")
        if (not isinstance(scopes, list) or not scopes or not all(isinstance(scope, str) for scope in scopes)
                or len(scopes) != len(set(scopes)) or not set(scopes) <= SCOPES):
            raise ValueError("Android dependency inventory contains invalid classpaths")
        actual_scopes[identifier] = set(scopes)
        group, name, version = (quote(value, safe="") for value in fields)
        resolved[identifier] = {
            "package_url": f"pkg:maven/{group}/{name}@{version}",
            "scope": "runtime" if "releaseRuntimeClasspath" in scopes else "development",
        }
    expected_scopes = locked_scopes(lock_text)
    if actual_scopes != expected_scopes:
        raise ValueError("Android inventory differs from the committed Gradle lockfile; refresh credits and locks")
    # The inventory records resolved versions, not graph edges or directness.
    return dict(sorted(resolved.items()))


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"Duplicate JSON key in Android inventory: {key}")
        result[key] = value
    return result


def validate_context(repository, sha, ref, run_id, run_attempt):
    if not isinstance(repository, str) or not re.fullmatch(
        r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9][A-Za-z0-9._-]*", repository
    ):
        raise ValueError("Expected an owner/repository GitHub name")
    if not isinstance(sha, str) or not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("Expected the full lowercase Git commit SHA")
    if ref != "refs/heads/main":
        raise ValueError("Android dependency snapshots are restricted to main")
    if not all(isinstance(value, str) and re.fullmatch(r"[1-9][0-9]*", value)
               for value in (run_id, run_attempt)):
        raise ValueError("Expected positive GitHub run and attempt identifiers")


def snapshot(inventory_bytes, lock_bytes, *, repository, sha, ref, run_id, run_attempt):
    validate_context(repository, sha, ref, run_id, run_attempt)
    inventory = json.loads(inventory_bytes.decode("utf-8"), object_pairs_hook=unique_object)
    resolved = resolved_dependencies(inventory, lock_bytes.decode("utf-8"))
    return {
        "version": 0,
        "sha": sha,
        "ref": ref,
        "job": {
            "id": f"{run_id}/{run_attempt}",
            "correlator": "cinlum-android-main",
            "html_url": f"https://github.com/{repository}/actions/runs/{run_id}/attempts/{run_attempt}",
        },
        "detector": {
            "name": "cinlum-android-locked-inventory",
            "version": "1.0.0",
            "url": f"https://github.com/{repository}/blob/{sha}/scripts/ci/github-android-dependencies.py",
        },
        "scanned": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "manifests": {
            MANIFEST: {
                "name": MANIFEST,
                "file": {"source_location": MANIFEST},
                "metadata": {
                    "inventory": INVENTORY,
                    "inventory_sha256": hashlib.sha256(inventory_bytes).hexdigest(),
                    "lockfile": LOCKFILE,
                    "lockfile_sha256": hashlib.sha256(lock_bytes).hexdigest(),
                },
                "resolved": resolved,
            },
        },
    }


def git(root, *arguments):
    return subprocess.check_output(["git", "-C", str(root), *arguments], stderr=subprocess.PIPE)


def committed_snapshot(root, **context):
    validate_context(**context)
    sha = context["sha"]
    if git(root, "rev-parse", "HEAD").decode("ascii").strip() != sha:
        raise ValueError("Checked-out HEAD does not match the selected main commit")
    if not git(root, "show", f"{sha}:{MANIFEST}").strip():
        raise ValueError("The selected commit has no Android build manifest")
    # Read committed blobs, so mutable workspace files cannot change the graph
    # associated with this SHA. Normal CI separately verifies actual resolution.
    inventory_bytes = git(root, "show", f"{sha}:{INVENTORY}")
    lock_bytes = git(root, "show", f"{sha}:{LOCKFILE}")
    return snapshot(inventory_bytes, lock_bytes, **context)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--ref", required=True)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--run-attempt", required=True)
    parser.add_argument("--repository-root", type=Path, default=ROOT)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    result = committed_snapshot(
        args.repository_root, repository=args.repository, sha=args.sha, ref=args.ref,
        run_id=args.run_id, run_attempt=args.run_attempt,
    )
    args.output.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    count = len(result["manifests"][MANIFEST]["resolved"])
    print(f"Prepared {count} exact Android Maven versions from main commit {args.sha}.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Android dependency snapshot could not be prepared: {error}") from error
