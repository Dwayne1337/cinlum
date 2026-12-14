#!/usr/bin/env python3
"""Verify an APK's public signer and preserve the published Android update identity."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from release_notes import history_manifest
from release_platforms import expected_kinds

CERTIFICATE_FIELD = "android_signing_certificate_sha256"
SHA256 = re.compile(r"[0-9a-f]{64}")


def sha256_file(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def fingerprint(value: object) -> str:
    if not isinstance(value, str) or not SHA256.fullmatch(value):
        raise ValueError("Android signer must be one lowercase SHA-256 certificate fingerprint")
    return value


def certificate_from_output(output: str) -> str:
    # Multiple signers/key rotation need an explicitly reviewed upgrade strategy.
    # Do not silently accept the first signer or an unrelated digest from the tool.
    matches = re.findall(r"^Signer #(\d+) certificate SHA-256 digest: ([0-9a-fA-F]+)\s*$",
                         output, re.MULTILINE)
    if len(matches) != 1 or matches[0][0] != "1":
        raise ValueError("Expected exactly one verified APK signing certificate")
    return fingerprint(matches[0][1].lower())


def inspect_apk(apk: Path, apksigner: Path) -> dict:
    result = subprocess.run([str(apksigner), "verify", "--verbose", "--print-certs", str(apk)],
                            check=True, capture_output=True, text=True, encoding="utf-8")
    return {"schema_version": 1, "certificate_sha256": certificate_from_output(result.stdout),
            "apk_sha256": sha256_file(apk)}


def validate_identity(identity: object, apk: Path) -> str:
    if (not isinstance(identity, dict)
            or set(identity) != {"schema_version", "certificate_sha256", "apk_sha256"}
            or type(identity.get("schema_version")) is not int or identity["schema_version"] != 1):
        raise ValueError("Missing or invalid verified Android signing identity")
    certificate = fingerprint(identity["certificate_sha256"])
    if fingerprint(identity["apk_sha256"]) != sha256_file(apk):
        raise ValueError("Android signing identity belongs to a different APK")
    return certificate


def validate_manifest_signer(repository, manifest: dict) -> None:
    """Fail closed if any published Android release establishes another signer.

    The first Android publication establishes the public identity. Subsequent
    builds and final publication compare all retained published manifests, so
    selecting an older nightly or a macOS-only latest release cannot reset it.
    Repository administrators remain able to change/delete repository history.
    """
    if "android" not in expected_kinds(manifest):
        if CERTIFICATE_FIELD in manifest:
            raise ValueError("A release without Android cannot claim an APK signer")
        return
    certificate = fingerprint(manifest.get(CERTIFICATE_FIELD))
    for previous in repository.releases():
        if previous.get("draft") is not False or not previous.get("published_at"):
            continue
        assets = previous.get("assets", [])
        has_apk = any(str(asset.get("name", "")).lower().endswith(".apk") for asset in assets)
        if not any(asset.get("name") == "release-manifest.json" for asset in assets):
            if has_apk:
                raise ValueError("A published APK lacks its signer manifest; verify its historical identity first")
            continue
        prior = history_manifest(repository, previous)
        if not isinstance(prior, dict):
            raise ValueError("Invalid published release manifest while checking Android signer")
        if "android" not in expected_kinds(prior):
            if has_apk or CERTIFICATE_FIELD in prior:
                raise ValueError("Published Android asset/signer disagrees with its platform manifest")
            continue
        if (prior.get("name") != "Cinlum" or prior.get("tag") != previous.get("tag_name")
                or not has_apk):
            raise ValueError("Published Android release identity is incomplete or inconsistent")
        if fingerprint(prior.get(CERTIFICATE_FIELD)) != certificate:
            raise ValueError("APK signer differs from the published Android update identity; restore the established key")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    inspect = commands.add_parser("inspect-apk")
    inspect.add_argument("--apk", type=Path, required=True)
    inspect.add_argument("--apksigner", type=Path, required=True)
    inspect.add_argument("--output", type=Path, required=True)
    history = commands.add_parser("verify-history")
    history.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = parser.parse_args()
    from release_channel import GitHubRepository
    repository = GitHubRepository(args.repository, Path.cwd())
    if args.command == "inspect-apk":
        identity = inspect_apk(args.apk, args.apksigner)
        validate_manifest_signer(repository, {"channel": "nightly", "platforms": ["android"],
                                              CERTIFICATE_FIELD: identity["certificate_sha256"]})
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(identity, indent=2) + "\n", encoding="utf-8")
        print("Verified Android signer: " + identity["certificate_sha256"])
    else:
        manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
        validate_manifest_signer(repository, manifest)
        print("Android signer agrees with published release history")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"Android signing identity error: {error}")
