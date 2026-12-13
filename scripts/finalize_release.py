#!/usr/bin/env python3
"""Verify and publish an inspected existing draft without changing its assets.

Run from the manual main-branch workflow while holding cinlum-release-publication.
Only the final PATCH writes GitHub state; every preceding operation is read-only.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from android_signing import validate_manifest_signer
from release_channel import (GitHubRepository, ROOT, SHA, SHA256, numeric_version,
                             parsed_tag, validate_publication)
from release_platforms import expected_kinds

PREDICATE = "https://cinlum.com/attestations/release/v1"
PROVENANCE = "https://slsa.dev/provenance/v1"
MANIFEST = "release-manifest.json"
CHECKSUMS = "SHA256SUMS"


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def unique_object(pairs: list[tuple]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("Duplicate JSON key in release verification data")
        result[key] = value
    return result


def parse_json(value: str):
    return json.loads(value, object_pairs_hook=unique_object)


def asset_map(release: dict) -> dict[str, dict]:
    assets = release.get("assets")
    if not isinstance(assets, list) or not 4 <= len(assets) <= 9:
        raise ValueError("Draft must contain exactly the selected packages and integrity files")
    result, identifiers = {}, set()
    for asset in assets:
        if not isinstance(asset, dict):
            raise ValueError("Invalid draft asset record")
        name, identifier, size = asset.get("name"), asset.get("id"), asset.get("size")
        digest = asset.get("digest")
        if (not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", name)
                or name in result or type(identifier) is not int or identifier <= 0 or identifier in identifiers
                or type(size) is not int or not 0 < size < 2 * 1024**3
                or asset.get("state") != "uploaded" or not isinstance(digest, str)
                or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest)):
            raise ValueError("Draft has duplicate, incomplete, unsafe, or unhashed assets")
        if name == MANIFEST and size > 2 * 1024**2:
            raise ValueError("Draft manifest is too large")
        if name == CHECKSUMS and size > 64 * 1024:
            raise ValueError("Draft checksum file is too large")
        result[name] = asset
        identifiers.add(identifier)
    if MANIFEST not in result or CHECKSUMS not in result:
        raise ValueError("Draft is missing its manifest or checksums")
    return result


def draft_snapshot(release: dict, tag: str) -> dict:
    if (not isinstance(release, dict) or type(release.get("id")) is not int or release["id"] <= 0
            or release.get("tag_name") != tag or release.get("draft") is not True
            or release.get("published_at") is not None):
        raise ValueError("Select one existing unpublished release draft")
    # Download counters are intentionally omitted: our own verification changes them.
    fields = ("id", "tag_name", "name", "body", "target_commitish", "draft", "prerelease", "updated_at")
    asset_fields = ("id", "name", "size", "digest", "state", "created_at", "updated_at")
    return {**{key: release.get(key) for key in fields}, "assets": {
        name: {key: asset.get(key) for key in asset_fields}
        for name, asset in asset_map(release).items()
    }}


class FinalizationRepository(GitHubRepository):
    def draft(self, tag: str) -> dict:
        matches = [release for release in self.releases() if release.get("tag_name") == tag]
        if len(matches) != 1 or type(matches[0].get("id")) is not int or matches[0]["id"] <= 0:
            raise ValueError("Select exactly one existing release draft by its tag")
        return self.release(matches[0]["id"])

    def release(self, identifier: int) -> dict:
        return self.api(f"repos/{self.repository}/releases/{identifier}")

    def download(self, asset: dict, target: Path) -> None:
        # gh follows authenticated GitHub asset redirects without exposing tokens in URLs.
        with target.open("wb") as handle:
            result = subprocess.run(
                ["gh", "api", "-H", "Accept: application/octet-stream",
                 f"repos/{self.repository}/releases/assets/{asset['id']}"],
                cwd=self.root, stdout=handle, stderr=subprocess.PIPE, timeout=600,
            )
        if result.returncode:
            raise ValueError(f"Could not download draft asset {asset['name']}")

    def clear_tag_cache(self) -> None:
        self._tags.clear()

    def publish(self, release: dict) -> dict:
        payload = {"draft": False, "prerelease": release["prerelease"],
                   "make_latest": "false" if release["prerelease"] else "true"}
        result = subprocess.run(
            ["gh", "api", "--method", "PATCH", f"repos/{self.repository}/releases/{release['id']}",
             "--input", "-"], input=json.dumps(payload), cwd=self.root,
            text=True, encoding="utf-8", capture_output=True, timeout=120,
        )
        if result.returncode:
            raise ValueError("Draft publication request failed; inspect GitHub before retrying")
        return parse_json(result.stdout)


def download_verified(repository, asset: dict, target: Path) -> str:
    repository.download(asset, target)
    if target.stat().st_size != asset["size"]:
        raise ValueError(f"Downloaded size differs for {asset['name']}")
    digest = sha256_file(target)
    if "sha256:" + digest != asset["digest"]:
        raise ValueError(f"GitHub asset digest differs for {asset['name']}")
    return digest


def verify_attestations(repository, path: Path, manifest: dict, digest: str) -> None:
    # Checkout does not change the OIDC source identity. The original release job
    # signs at workflow_commit; its custom predicate binds the application commit.
    for predicate in (PROVENANCE, PREDICATE):
        command = [
            "gh", "attestation", "verify", str(path), "--repo", repository.repository,
            "--signer-workflow", repository.repository + "/.github/workflows/release.yml",
            "--signer-digest", manifest["workflow_commit"],
            "--source-digest", manifest["workflow_commit"], "--source-ref", "refs/heads/main",
            "--deny-self-hosted-runners", "--predicate-type", predicate, "--format", "json",
        ]
        result = subprocess.run(command, cwd=repository.root, text=True, encoding="utf-8",
                                capture_output=True, timeout=180)
        if result.returncode:
            raise ValueError(f"Missing or invalid {predicate} attestation for {path.name}")
        verified = parse_json(result.stdout)
        if not isinstance(verified, list) or not verified:
            raise ValueError(f"No verified attestation returned for {path.name}")
        matched = False
        for item in verified:
            statement = item.get("verificationResult", {}).get("statement", {})
            if (statement.get("predicateType") == predicate
                    and any(subject.get("digest", {}).get("sha256") == digest
                            for subject in statement.get("subject", []))
                    and (predicate != PREDICATE or statement.get("predicate") == manifest)):
                matched = True
        if not matched:
            raise ValueError(f"Verified attestation does not bind the inspected manifest for {path.name}")


def verify_artifact_inventory(manifest: dict, assets: dict[str, dict]) -> dict[str, dict]:
    required = expected_kinds(manifest)
    entries = manifest.get("artifacts")
    if not isinstance(entries, list) or len(entries) != len(required):
        raise ValueError("Manifest does not cover exactly the selected platform/source artifacts")
    result, kinds = {}, set()
    for entry in entries:
        if not isinstance(entry, dict):
            raise ValueError("Invalid manifest artifact")
        kind, size, digest = entry.get("kind"), entry.get("bytes"), entry.get("sha256")
        if not isinstance(kind, str) or kind not in required or kind in kinds:
            raise ValueError("Missing or duplicate manifest platform/source artifact")
        suffix = ".apk" if kind == "android" else ".tar.gz" if kind in {"source", "linux-x64", "linux-arm64"} else ".zip"
        name = f"Cinlum-{manifest['version']}-{kind}{suffix}"
        if (entry.get("file") != name or type(size) is not int or not 0 < size < 2 * 1024**3
                or not isinstance(digest, str) or not SHA256.fullmatch(digest)
                or name not in assets or assets[name]["size"] != size
                or assets[name]["digest"] != "sha256:" + digest):
            raise ValueError("Manifest artifact differs from the uploaded draft")
        kinds.add(kind)
        result[name] = entry
    if set(assets) != set(result) | {MANIFEST, CHECKSUMS}:
        raise ValueError("Draft asset set differs from its manifest")
    return result


def verify_checksums(path: Path, expected: dict[str, str]) -> None:
    found = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)", line)
        if not match or match[2] in found:
            raise ValueError("Invalid or duplicate release checksum entry")
        found[match[2]] = match[1]
    if found != expected:
        raise ValueError("Checksums differ from the inspected manifest and package digests")


def finalize(repository, tag: str, inspected_manifest: str, *, main_sha: str,
             publish: bool = False, verify=verify_attestations) -> dict:
    if (not isinstance(tag, str) or not (parsed_tag(tag, "nightly") or parsed_tag(tag, "stable"))
            or not isinstance(inspected_manifest, str) or not SHA256.fullmatch(inspected_manifest)
            or not isinstance(main_sha, str) or not SHA.fullmatch(main_sha)):
        raise ValueError("Supply an exact release tag, inspected manifest SHA-256, and main commit")
    release = repository.draft(tag)
    snapshot = draft_snapshot(release, tag)
    assets = asset_map(release)
    with tempfile.TemporaryDirectory(prefix="cinlum-finalize-") as folder:
        temporary = Path(folder)
        manifest_path = temporary / MANIFEST
        manifest_digest = download_verified(repository, assets[MANIFEST], manifest_path)
        if manifest_digest != inspected_manifest:
            raise ValueError("Draft manifest differs from the SHA-256 the maintainer inspected")
        manifest = parse_json(manifest_path.read_text(encoding="utf-8"))
        if not isinstance(manifest, dict):
            raise ValueError("Invalid release manifest")
        repository.clear_tag_cache()
        validate_publication(repository, manifest, existing_draft=release)
        if not repository.is_ancestor(manifest["workflow_commit"], main_sha):
            raise ValueError("Original release workflow is not in the current reviewed main history")
        source_version = repository.source_version(manifest["commit"])
        if (manifest.get("source_version") != source_version
                or numeric_version(manifest["base_version"]) < numeric_version(source_version)):
            raise ValueError("Manifest version differs from its exact source VERSION")
        entries = verify_artifact_inventory(manifest, assets)
        expected = {name: entry["sha256"] for name, entry in entries.items()}
        expected[MANIFEST] = manifest_digest
        checksum_path = temporary / CHECKSUMS
        checksum_digest = download_verified(repository, assets[CHECKSUMS], checksum_path)
        verify_checksums(checksum_path, expected)
        verify(repository, manifest_path, manifest, manifest_digest)
        verify(repository, checksum_path, manifest, checksum_digest)
        for name, entry in entries.items():
            path = temporary / name
            digest = download_verified(repository, assets[name], path)
            if digest != entry["sha256"]:
                raise ValueError(f"Package bytes differ from the inspected manifest: {name}")
            verify(repository, path, manifest, digest)
            path.unlink()  # One package on disk at a time; none is unpacked or executed.

    # The caller's publication concurrency lock covers verification and these fresh
    # checks. GitHub administrators can still edit releases outside that lock.
    current = repository.release(release["id"])
    if draft_snapshot(current, tag) != snapshot:
        raise ValueError("Draft changed during verification; inspect it again before publishing")
    repository.clear_tag_cache()
    validate_publication(repository, manifest, existing_draft=current)
    validate_manifest_signer(repository, manifest)
    final = repository.release(release["id"])
    if draft_snapshot(final, tag) != snapshot:
        raise ValueError("Draft changed before publication; inspect it again before publishing")
    if publish:
        result = repository.publish(final)
        if (not isinstance(result, dict) or result.get("id") != release["id"]
                or result.get("tag_name") != tag or result.get("draft") is not False
                or result.get("prerelease") is not release["prerelease"]):
            raise ValueError("Unexpected publication response; inspect GitHub before any retry")
    return manifest


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY", ""))
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--main-sha", required=True)
    parser.add_argument("--publish", action="store_true", help="Publish after verification (manual main workflow only)")
    args = parser.parse_args()
    if args.publish and (os.environ.get("GITHUB_EVENT_NAME") != "workflow_dispatch"
                         or os.environ.get("GITHUB_REF") != "refs/heads/main"
                         or os.environ.get("GITHUB_SHA") != args.main_sha):
        raise ValueError("Publication is only supported by the manual main-branch finalization workflow")
    manifest = finalize(FinalizationRepository(args.repository, args.root), args.tag, args.manifest_sha256,
                        main_sha=args.main_sha, publish=args.publish)
    result = "Published" if args.publish else "Verified"
    print(f"{result} {manifest['tag']} without rebuilding or changing any asset")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(f"## {result} inspected draft\n\n- Tag: `{manifest['tag']}`\n"
                         f"- Source: `{manifest['commit']}`\n"
                         f"- Original workflow: `{manifest['workflow_commit']}`\n"
                         f"- Inspected manifest SHA-256: `{args.manifest_sha256}`\n"
                         "- Existing package bytes and release notes retained.\n")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, AttributeError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"Draft finalization error: {error}")
