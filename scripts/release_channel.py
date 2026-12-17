#!/usr/bin/env python3
"""Freeze a main snapshot for nightly, or promote a published nightly to stable.

This command only reads Git/GitHub state and writes the resolved candidate. It
does not create tags, publish releases, or change the checked-out source.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import threading

from release_notes import FULL_NOTES, history_manifest, resolve_tag_commit, verified_companion
from release_platforms import (ALL_KINDS, ALL_OS, artifact_name, expected_kinds, historical_kinds, output_value, plan,
                               release_platforms, source_nightly_platforms, validate_platforms)

ROOT = Path(__file__).resolve().parents[1]
VERSION = r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
STABLE_TAG = re.compile(r"v" + VERSION)
NIGHTLY_TAG = re.compile(r"v" + VERSION + r"-nightly\.(20[0-9]{6})\.([1-9][0-9]*)")
SHA = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")
MANIFEST = "release-manifest.json"
CHECKSUMS = "SHA256SUMS"
MAX_CHECKSUM_BYTES = 64 * 1024
MAX_MANIFEST_DOWNLOADS = 64
KINDS = ALL_KINDS
SIX_HOURS = dt.timedelta(hours=6)


def numeric_version(value: str) -> tuple[int, int, int]:
    match = re.fullmatch(VERSION, value)
    if not match or any(int(part) > 65535 for part in match.groups()):
        raise ValueError("Version must be numeric X.Y.Z with each part at most 65535")
    return tuple(int(part) for part in match.groups())


def parsed_tag(tag: str, channel: str) -> tuple[int, ...] | None:
    if not isinstance(tag, str):
        return None
    match = (NIGHTLY_TAG if channel == "nightly" else STABLE_TAG).fullmatch(tag)
    if not match:
        return None
    try:
        base = numeric_version(".".join(match.groups()[:3]))
        if channel == "nightly":
            dt.datetime.strptime(match[4], "%Y%m%d")
            build = int(match[5])
            if build > 2_100_000_000:
                return None
            return (*base, int(match[4]), build)
        return base
    except ValueError:
        # Invalid history entries are not Cinlum tags. Explicit selections
        # and candidate validation still reject them.
        return None


def publication_time(release: dict) -> dt.datetime:
    value = release.get("published_at")
    if not isinstance(value, str):
        raise ValueError("Published release is missing its publication time")
    result = dt.datetime.fromisoformat(value.replace("Z", "+00:00"))
    if result.tzinfo is None:
        raise ValueError("Release publication time must include a timezone")
    return result


def published(releases: list[dict], channel: str) -> list[dict]:
    result = []
    for release in releases:
        if (release.get("draft") is not False or not release.get("published_at")
                or release.get("prerelease") is not (channel == "nightly")):
            continue
        if parsed_tag(release.get("tag_name"), channel) is not None:
            publication_time(release)
            result.append(release)
    return sorted(result, key=lambda release: parsed_tag(release["tag_name"], channel), reverse=True)


def asset_map(release: dict) -> dict[str, dict]:
    assets = release.get("assets")
    # Four desktop installer/feed/package sets, Android, source, two integrity files and optional notes.
    if not isinstance(assets, list) or not 4 <= len(assets) <= 17:
        raise ValueError("Release must contain exactly the selected packages and integrity files")
    result, identifiers = {}, set()
    for asset in assets:
        if not isinstance(asset, dict):
            raise ValueError("Invalid release asset record")
        name, identifier, size = asset.get("name"), asset.get("id"), asset.get("size")
        digest = asset.get("digest")
        if (not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", name)
                or name in result or type(identifier) is not int or identifier <= 0 or identifier in identifiers
                or type(size) is not int or not 0 < size < 2 * 1024**3
                or asset.get("state") != "uploaded" or not isinstance(digest, str)
                or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest)):
            raise ValueError("Release has duplicate, incomplete, unsafe, or unhashed assets")
        if name == MANIFEST and size > 2 * 1024**2:
            raise ValueError("Release manifest is too large")
        if name == CHECKSUMS and size > MAX_CHECKSUM_BYTES:
            raise ValueError("Release checksum file is too large")
        result[name] = asset
        identifiers.add(identifier)
    if MANIFEST not in result or CHECKSUMS not in result:
        raise ValueError("Release is missing its manifest or checksums")
    return result


def nightly_identity(release: dict) -> dict:
    """Freeze uploaded identity, excluding mutable download counts and timestamps."""
    if type(release.get("id")) is not int or release["id"] <= 0:
        raise ValueError("Invalid source nightly release ID")
    return {"release_id": release["id"], "assets": {
        name: {key: asset[key] for key in ("id", "size", "digest")}
        for name, asset in sorted(asset_map(release).items())
    }}


class GitHubRepository:
    def __init__(self, repository: str, root: Path = ROOT):
        if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
            raise ValueError("GITHUB_REPOSITORY must be owner/repository")
        self.repository = repository
        self.root = root
        self._tags: dict[str, str] = {}
        self._verified_manifests: dict[int, tuple[int, str, bytes]] = {}
        self._manifest_downloads = 0

    def api(self, path: str, *, missing_ok: bool = False, paginate: bool = False):
        args = ["gh", "api", "-H", "Accept: application/vnd.github+json", path]
        if paginate:
            args += ["--paginate", "--slurp"]
        result = subprocess.run(args, cwd=self.root, text=True, encoding="utf-8", capture_output=True)
        if result.returncode:
            if missing_ok and "HTTP 404" in result.stderr:
                return None
            raise ValueError(f"GitHub request failed for {path}; no release was selected")
        return json.loads(result.stdout)

    def releases(self) -> list[dict]:
        pages = self.api(f"repos/{self.repository}/releases?per_page=100", paginate=True)
        if not isinstance(pages, list) or not all(isinstance(page, list) for page in pages):
            raise ValueError("Invalid paginated GitHub releases response")
        releases = [release for page in pages for release in page]
        if not all(isinstance(release, dict) for release in releases):
            raise ValueError("Invalid GitHub release record")
        return releases

    def tag_exists(self, tag: str) -> bool:
        return self.api(f"repos/{self.repository}/git/ref/tags/{tag}", missing_ok=True) is not None

    def tag_sha(self, tag: str) -> str:
        if tag not in self._tags:
            self._tags[tag] = resolve_tag_commit(self.repository, tag, self.api)
        return self._tags[tag]

    def is_ancestor(self, older: str, newer: str) -> bool:
        result = subprocess.run(["git", "merge-base", "--is-ancestor", older, newer],
                                cwd=self.root, capture_output=True)
        if result.returncode not in {0, 1}:
            raise ValueError("Cannot verify release ancestry; checkout must fetch complete main history")
        return result.returncode == 0

    def source_version(self, sha: str) -> str:
        result = subprocess.run(["git", "show", f"{sha}:VERSION"], cwd=self.root,
                                text=True, encoding="utf-8", capture_output=True)
        if result.returncode:
            raise ValueError("Selected source commit does not contain VERSION")
        value = result.stdout.strip()
        numeric_version(value)
        return value

    def desktop_build_script(self, sha: str) -> str:
        result = subprocess.run(["git", "show", f"{sha}:scripts/build-desktop.sh"], cwd=self.root,
                                text=True, encoding="utf-8", capture_output=True)
        if result.returncode:
            raise ValueError("Selected source commit does not contain scripts/build-desktop.sh")
        return result.stdout

    def manifest(self, release: dict) -> dict:
        assets = [asset for asset in release.get("assets", []) if asset.get("name") == "release-manifest.json"]
        if (len(assets) != 1 or type(assets[0].get("size")) is not int
                or not 0 < assets[0]["size"] <= 2 * 1024**2):
            raise ValueError("Release must contain one nonempty release-manifest.json")
        identifier = assets[0].get("id")
        if not isinstance(identifier, int) or isinstance(identifier, bool) or identifier <= 0:
            raise ValueError("Invalid nightly manifest asset ID")
        size, digest = assets[0]["size"], assets[0].get("digest")
        if release.get("published_at") and (assets[0].get("state") != "uploaded"
                                           or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest or "")):
            raise ValueError("Published manifest requires an uploaded asset with a verified digest")
        # Always use the current listing. Reparse verified bytes so callers
        # cannot mutate the history seen by later publication/signer checks.
        cached = self._verified_manifests.get(identifier)
        if cached and cached[:2] == (size, digest):
            return json.loads(cached[2])
        self._verified_manifests.pop(identifier, None)
        # A single budget covers ordering, baseline, source and signer checks.
        # Never ignore an older, unverified manifest to stay under the limit.
        if self._manifest_downloads >= MAX_MANIFEST_DOWNLOADS:
            raise ValueError("Release history exceeds the manifest download budget. Verify unindexed releases.")
        self._manifest_downloads += 1
        # Hash the original bytes before any newline or JSON normalization.
        raw = subprocess.check_output(
            ["gh", "api", "-H", "Accept: application/octet-stream",
             f"repos/{self.repository}/releases/assets/{identifier}"], cwd=self.root, timeout=120,
        )
        if len(raw) != size or (digest is not None and digest != "sha256:" + hashlib.sha256(raw).hexdigest()):
            raise ValueError("Downloaded release manifest differs from GitHub asset metadata")
        if digest is not None:
            self._verified_manifests[identifier] = (size, digest, raw)
        return json.loads(raw)

    def checksum_bytes(self, asset: dict) -> bytes:
        # asset_map validated the ID and size. Bound the response as well, even
        # when the actual stream is longer than the advertised upload.
        command = ["gh", "api", "-H", "Accept: application/octet-stream",
                   f"repos/{self.repository}/releases/assets/{asset['id']}"]
        with subprocess.Popen(command, cwd=self.root, stdout=subprocess.PIPE) as process:
            timeout = threading.Timer(120, process.kill)
            timeout.start()
            try:
                raw = process.stdout.read(asset["size"] + 1)
                if len(raw) > asset["size"]:
                    process.kill()
                    raise ValueError("Oversized release checksum response")
                if process.wait():
                    raise ValueError("Could not download release checksums")
                return raw
            finally:
                timeout.cancel()


def verify_checksums(raw: bytes, expected: dict[str, str]) -> None:
    found = {}
    for line in raw.splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)", line.decode("ascii"))
        if not match or match[2] in found:
            raise ValueError("Invalid or duplicate release checksum entry")
        found[match[2]] = match[1]
    if found != expected:
        raise ValueError("Checksums differ from the inspected manifest and package digests")


def verify_nightly(release: dict, repository, main_sha: str) -> dict:
    """Trust published content only when tag, manifest and selected asset set agree."""
    tag = release["tag_name"]
    parts = parsed_tag(tag, "nightly")
    if parts is None:
        raise ValueError("Select a published Cinlum nightly tag")
    sha = repository.tag_sha(tag)
    if not repository.is_ancestor(sha, main_sha):
        raise ValueError("Selected nightly source is not an ancestor of main")
    assets = asset_map(release)
    data = repository.manifest(release)
    if not isinstance(data, dict):
        raise ValueError("Invalid nightly release manifest")
    expected = {
        "name": "Cinlum", "channel": "nightly", "tag": tag, "version": tag[1:],
        "base_version": ".".join(str(part) for part in parts[:3]),
        "date": str(parts[3]), "build": parts[4], "commit": sha,
    }
    if any(data.get(key) != value for key, value in expected.items()):
        raise ValueError("Nightly manifest identity differs from its published tag/source")
    if type(data["build"]) is not int or not 1 <= data["build"] <= 2_100_000_000:
        raise ValueError("Invalid nightly build number")
    if numeric_version(repository.source_version(sha)) > numeric_version(data["base_version"]):
        raise ValueError("Nightly version is older than its source VERSION")
    expected_names = {MANIFEST, CHECKSUMS, *verified_companion(data, assets)}
    entries = data.get("artifacts")
    required = historical_kinds(data)
    source_nightly_platforms(data)
    if not isinstance(entries, list) or len(entries) != len(required):
        raise ValueError("Nightly manifest must cover exactly the selected platform/source artifacts")
    kinds = set()
    for entry in entries:
        kind = entry.get("kind")
        if kind not in required or kind in kinds:
            raise ValueError("Missing or duplicate nightly platform/source artifact")
        filename = artifact_name(data, kind)
        size = entry.get("bytes")
        if (entry.get("file") != filename or type(size) is not int or not 0 < size < 2 * 1024**3
                or not isinstance(entry.get("sha256"), str) or not SHA256.fullmatch(entry["sha256"])
                or filename not in assets or assets[filename]["size"] != size
                or assets[filename]["digest"] != "sha256:" + entry["sha256"]):
            raise ValueError("Nightly asset identity, checksum or uploaded size is invalid")
        kinds.add(kind)
        expected_names.add(filename)
    if kinds != required or set(assets) != expected_names:
        raise ValueError("Published nightly assets are incomplete or unexpected")
    checksum_asset = assets[CHECKSUMS]
    raw = repository.checksum_bytes(checksum_asset)
    if (len(raw) != checksum_asset["size"]
            or "sha256:" + hashlib.sha256(raw).hexdigest() != checksum_asset["digest"]):
        raise ValueError("Downloaded release checksums differ from GitHub asset metadata")
    verify_checksums(raw, {name: asset["digest"].removeprefix("sha256:")
                           for name, asset in assets.items() if name != CHECKSUMS})
    return data


def covers_platforms(release: dict, repository, platforms: list[str]) -> bool:
    """Require declared coverage; a missing manifest proves no platform coverage."""
    if not any(asset.get("name") == "release-manifest.json" for asset in release.get("assets", [])):
        return False
    manifest = history_manifest(repository, release)
    if not isinstance(manifest, dict):
        raise ValueError("Invalid published release manifest")
    if not set(platforms) <= set(release_platforms(manifest)):
        return False
    entries = manifest.get("artifacts")
    if not isinstance(entries, list) or not all(isinstance(entry, dict) for entry in entries):
        raise ValueError("Invalid published release artifacts")
    uploaded = {asset["name"] for asset in release["assets"] if asset.get("state") == "uploaded"}
    for kind in historical_kinds(manifest):
        if kind != "source" and kind.split("-", 1)[0] not in platforms:
            continue
        filename = artifact_name({**manifest, "version": release["tag_name"][1:]}, kind)
        if filename not in uploaded or not any(entry.get("kind") == kind and entry.get("file") == filename
                                               for entry in entries):
            return False
    return {MANIFEST, CHECKSUMS} <= uploaded


def previous_baseline(releases: list[dict], channel: str, commit: str, repository,
                      new_tag: str, platforms: list[str] | None = None) -> tuple[str, str]:
    platforms = validate_platforms(list(ALL_OS) if platforms is None else platforms)
    new_version = parsed_tag(new_tag, channel)
    for history in (("nightly", "stable") if channel == "nightly" else ("stable",)):
        for release in published(releases, history):
            tag = release["tag_name"]
            if history == channel and parsed_tag(tag, channel) >= new_version:
                continue
            if covers_platforms(release, repository, platforms):
                previous_commit = repository.tag_sha(tag)
                if repository.is_ancestor(previous_commit, commit):
                    return tag, previous_commit
    return "", ""


def schedule_skip_reason(repository, nightlies: list[dict], sha: str, now: dt.datetime) -> str:
    for previous in sorted(nightlies, key=publication_time, reverse=True):
        tag = previous["tag_name"]
        assets = previous.get("assets")
        if not isinstance(assets, list) or not all(isinstance(a, dict) and isinstance(a.get("name"), str)
                                                   for a in assets):
            raise ValueError("Invalid nightly asset listing")
        if not any(asset["name"] == MANIFEST for asset in assets):
            continue
        # Only a matching source can suppress this build. Resolve its live
        # tag and verify the actual uploaded bytes before skipping.
        manifest = history_manifest(repository, previous)
        if not isinstance(manifest, dict) or not SHA.fullmatch(manifest.get("commit", "")):
            raise ValueError("Invalid published nightly source")
        if manifest["commit"] != sha or release_platforms(manifest) != list(ALL_OS):
            continue
        # A missing upload cannot prove coverage. Only skip a definite subset
        # here. Unexpected records, failed reads and bad checksums remain fatal.
        required = {artifact_name({**manifest, "version": tag[1:]}, kind) for kind in historical_kinds(manifest)}
        if "full_release_notes" in manifest:
            required.add(FULL_NOTES)
        names = {asset["name"] for asset in assets}
        if len(names) == len(assets) and names < (required | {MANIFEST, CHECKSUMS}):
            continue
        if repository.tag_sha(tag) != sha:
            raise ValueError("Published nightly tag differs from its manifest source")
        verified = verify_nightly(previous, repository, sha)
        if release_platforms(verified) == list(ALL_OS):
            return "No new main commits since a complete published nightly"
    if nightlies and now - max(map(publication_time, nightlies)) < SIX_HOURS:
        return "Less than six hours since the last published nightly"
    return ""


class ScheduledNightlySkipped(ValueError):
    """A nightly became ineligible while the scheduled build was running."""


def resolve(repository, *, channel: str, event: str, ref: str, sha: str, build: int,
            nightly_tag: str = "", nightly_manifest_sha256: str = "", pause_nightly: bool = False,
            now: dt.datetime | None = None, platforms: list[str] | None = None) -> dict:
    if ref != "refs/heads/main" or event not in {"workflow_dispatch", "schedule"}:
        raise ValueError("Releases must be manually dispatched or scheduled from main")
    if channel not in {"nightly", "stable"} or (event == "schedule" and channel != "nightly"):
        raise ValueError("Scheduled releases must use nightly; stable promotion is manual")
    if not SHA.fullmatch(sha) or type(build) is not int or not 1 <= build <= 2_100_000_000:
        raise ValueError("A full source SHA and positive Android-compatible build number are required")
    if channel == "nightly" and (nightly_tag or nightly_manifest_sha256):
        raise ValueError("A source nightly tag or digest is only valid for stable promotion")
    if channel == "stable" and nightly_tag != "highest" and parsed_tag(nightly_tag, "nightly") is None:
        raise ValueError("Stable requires the exact tested nightly tag or an explicit 'highest' selection")
    if nightly_tag == "highest" and nightly_manifest_sha256:
        raise ValueError("The highest selection cannot take a tested manifest digest")
    if channel == "stable" and nightly_tag != "highest" and not SHA256.fullmatch(nightly_manifest_sha256):
        raise ValueError("Exact nightly selection requires the tested manifest SHA-256 (64 lowercase hex digits)")
    selected_platforms = validate_platforms(list(ALL_OS) if platforms is None else platforms)
    if (channel == "stable" or event == "schedule") and selected_platforms != list(ALL_OS):
        raise ValueError("Stable releases and scheduled nightlies must include all platforms")
    now = now or dt.datetime.now(dt.timezone.utc)
    if now.tzinfo is None:
        raise ValueError("Release time must include a timezone")
    now = now.astimezone(dt.timezone.utc)
    date = now.strftime("%Y%m%d")
    candidate = {
        "name": "Cinlum", "channel": channel, "commit": sha, "build": build,
        "date": date, "website": "https://cinlum.com", "workflow_commit": sha,
        "platforms": selected_platforms, "source_nightly_platforms": [], "source_nightly_identity": {},
        "base_version": "", "version": "", "tag": "",
        "source_nightly": "", "previous_tag": "", "previous_commit": "", "should_release": False, "reason": "",
    }
    if event == "schedule" and pause_nightly:
        return {**candidate, "reason": "Automatic nightlies are paused by PAUSE_NIGHTLY"}

    releases = repository.releases()
    nightlies = published(releases, "nightly")
    stable = published(releases, "stable")
    if channel == "stable":
        # Resolve the explicit shortcut once. Every subsequent job uses only
        # the concrete tag, source commit and frozen asset identity.
        if nightly_tag == "highest" and nightlies:
            nightly_tag = nightlies[0]["tag_name"]
        chosen = next((release for release in nightlies if release["tag_name"] == nightly_tag), None)
        if chosen is None:
            raise ValueError("Stable requires an existing published nightly; draft or missing candidates cannot be promoted")
        # verify_nightly hashes the original bytes against this same asset
        # digest and checks the package inventory before freezing the identity.
        if nightly_manifest_sha256 and asset_map(chosen)[MANIFEST]["digest"] != "sha256:" + nightly_manifest_sha256:
            raise ValueError("Published nightly differs from the tested manifest SHA-256")
        selected = verify_nightly(chosen, repository, sha)
        source, base = selected["commit"], selected["base_version"]
        if stable and numeric_version(base) <= parsed_tag(stable[0]["tag_name"], "stable"):
            raise ValueError("Stable version must be newer than every published stable release; choose a newer nightly")
        # Stable always rebuilds macOS, even for an Android-only source nightly.
        # Inspect the frozen script without executing it or substituting main.
        desktop = repository.desktop_build_script(source)
        minimum = re.findall(r"<key>LSMinimumSystemVersion</key>\s*<string>([^<]+)</string>", desktop)
        target = re.findall(r'(?m)^\s*export MACOSX_DEPLOYMENT_TARGET="\$\{MACOSX_DEPLOYMENT_TARGET:-([^}]+)\}"', desktop)
        if minimum != ["15.0"] or target != ["15.0"]:
            raise ValueError(f"{nightly_tag} cannot be promoted: select a tested nightly whose source "
                             "targets macOS 15.0 in both the build script and app bundle")
        candidate.update(commit=source, source_nightly=chosen["tag_name"],
                         source_nightly_platforms=release_platforms(selected),
                         source_nightly_identity=nightly_identity(chosen))
    else:
        base = repository.source_version(sha)
        if stable and numeric_version(base) <= parsed_tag(stable[0]["tag_name"], "stable"):
            major, minor, patch = parsed_tag(stable[0]["tag_name"], "stable")
            if patch == 65535:
                raise ValueError("Advance VERSION before releasing beyond the maximum patch number")
            base = f"{major}.{minor}.{patch + 1}"
        if event == "schedule":
            reason = schedule_skip_reason(repository, nightlies, sha, now)
            if reason:
                return {**candidate, "reason": reason}
    if stable and not repository.is_ancestor(repository.tag_sha(stable[0]["tag_name"]), candidate["commit"]):
        raise ValueError("Selected source predates or diverges from the current stable source")
    version = base if channel == "stable" else f"{base}-nightly.{date}.{build}"
    tag = "v" + version
    if repository.tag_exists(tag):
        raise ValueError(f"Tag {tag} already exists; published tags and assets are never overwritten")
    candidate.update(base_version=base, version=version, tag=tag, should_release=True,
                     reason="Published nightly selected for stable promotion" if channel == "stable" else "Main snapshot selected for nightly")
    candidate["previous_tag"], candidate["previous_commit"] = previous_baseline(
        releases, channel, candidate["commit"], repository, tag, candidate["platforms"],
    )
    return candidate


def validate_publication(repository, candidate: dict, *, existing_draft: dict | None = None,
                         event: str = "workflow_dispatch", now: dt.datetime | None = None) -> None:
    """Recheck mutable release state while the publication job holds its lock."""
    channel = candidate.get("channel")
    tag = candidate.get("tag", "")
    version = candidate.get("version")
    base = candidate.get("base_version", "")
    commit, workflow_commit = candidate.get("commit", ""), candidate.get("workflow_commit", "")
    build = candidate.get("build")
    date = candidate.get("date", "")
    if (channel not in {"stable", "nightly"} or candidate.get("name") != "Cinlum"
            or not SHA.fullmatch(commit) or not SHA.fullmatch(workflow_commit)
            or type(build) is not int or not 1 <= build <= 2_100_000_000
            or not re.fullmatch(r"20[0-9]{6}", date)):
        raise ValueError("Invalid candidate release identity")
    release_platforms(candidate)
    selected_nightly_platforms = source_nightly_platforms(candidate)
    numeric_version(base)
    dt.datetime.strptime(date, "%Y%m%d")
    expected_version = base if channel == "stable" else f"{base}-nightly.{date}.{build}"
    if version != expected_version or tag != "v" + expected_version:
        raise ValueError("Candidate version and tag do not match its release identity")
    if not repository.is_ancestor(commit, workflow_commit):
        raise ValueError("Candidate source is not an ancestor of its reviewed main workflow")
    if existing_draft is None:
        if repository.tag_exists(tag):
            raise ValueError(f"Tag {tag} already exists; start a fresh release run")
    elif (type(existing_draft.get("id")) is not int or existing_draft["id"] <= 0
          or existing_draft.get("draft") is not True or existing_draft.get("published_at") is not None
          or existing_draft.get("tag_name") != tag
          or existing_draft.get("prerelease") is not (channel == "nightly")
          or repository.tag_sha(tag) != commit):
        raise ValueError("Existing draft or its tag differs from the inspected release identity")
    releases = repository.releases()
    if event == "schedule":
        if channel != "nightly" or release_platforms(candidate) != list(ALL_OS):
            raise ValueError("Scheduled publication requires an all-platform nightly")
        reason = schedule_skip_reason(repository, published(releases, "nightly"), commit,
                                      now or dt.datetime.now(dt.timezone.utc))
        if reason:
            raise ScheduledNightlySkipped(reason)
    stable = published(releases, "stable")
    if stable:
        if numeric_version(base) <= parsed_tag(stable[0]["tag_name"], "stable"):
            raise ValueError("A stable release has already reached this version; build a new nightly candidate")
        if not repository.is_ancestor(repository.tag_sha(stable[0]["tag_name"]), commit):
            raise ValueError("Candidate source predates or diverges from the current stable source")
    if channel == "stable":
        source_tag = candidate.get("source_nightly", "")
        selected = next((release for release in published(releases, "nightly")
                         if release["tag_name"] == source_tag), None)
        if selected is None:
            raise ValueError("The tested nightly is no longer a published prerelease")
        if not candidate.get("source_nightly_identity"):
            raise ValueError("Missing tested nightly identity. Start a fresh build.")
        if candidate["source_nightly_identity"] != nightly_identity(selected):
            raise ValueError("The tested nightly changed after selection; start a fresh release run")
        verified = verify_nightly(selected, repository, workflow_commit)
        if (verified["commit"] != commit or verified["base_version"] != base
                or release_platforms(verified) != selected_nightly_platforms):
            raise ValueError("The tested nightly changed after selection; start a fresh release run")
    elif candidate.get("source_nightly") or candidate.get("source_nightly_identity"):
        raise ValueError("A nightly build cannot claim a stable promotion source")

    for previous in releases:
        if previous.get("draft") is not False or not previous.get("published_at"):
            continue
        prior_tag = previous.get("tag_name")
        nightly = parsed_tag(prior_tag, "nightly")
        if nightly is None and parsed_tag(prior_tag, "stable") is None:
            continue
        # A published nightly reserves its build even if the manifest was lost.
        # Stable tags carry no build, so require a verified matching manifest.
        previous_build = nightly[-1] if nightly else None
        manifests = [asset for asset in previous.get("assets", []) if asset.get("name") == MANIFEST]
        if manifests:
            if (len(manifests) != 1 or manifests[0].get("state") != "uploaded"
                    or not re.fullmatch(r"sha256:[0-9a-f]{64}", manifests[0].get("digest") or "")):
                raise ValueError("Invalid published manifest asset for build history")
            manifest = history_manifest(repository, previous)
            if (not isinstance(manifest, dict) or manifest.get("name") != "Cinlum"
                    or manifest.get("tag") != prior_tag
                    or manifest.get("channel") != ("nightly" if nightly else "stable")):
                raise ValueError("Published manifest identity does not match its release")
            previous_build = manifest.get("build")
        if type(previous_build) is not int or not 1 <= previous_build <= 2_100_000_000:
            raise ValueError("A published release has an invalid build number; publication cannot safely proceed")
        if nightly and previous_build != nightly[-1]:
            raise ValueError("Published nightly build number differs from its tag")
        if previous_build >= build:
            raise ValueError("A newer release build has already been published; start a fresh release run")

    if channel == "stable":
        baseline = previous_baseline(releases, channel, commit, repository, tag, release_platforms(candidate))
        if (candidate.get("previous_tag"), candidate.get("previous_commit", "")) != baseline:
            raise ValueError("Stable release notes baseline changed. Prepare a fresh draft with updated notes.")


def write_result(candidate: dict, output: Path, github_output: bool = False) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(candidate, indent=2) + "\n", encoding="utf-8")
    if github_output:
        path = os.environ.get("GITHUB_OUTPUT")
        if not path:
            raise ValueError("GITHUB_OUTPUT is required")
        with open(path, "a", encoding="utf-8") as handle:
            for key, value in {**candidate, **plan(release_platforms(candidate))}.items():
                handle.write(f"{key}={output_value(value)}\n")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write("## Release selection\n\n" + candidate["reason"] + "\n\n")
            if candidate["should_release"]:
                for label, key in (("Channel", "channel"), ("Version", "version"), ("Source commit", "commit"),
                                   ("Tested nightly", "source_nightly"), ("Changes since", "previous_tag"),
                                   ("Baseline commit", "previous_commit")):
                    handle.write(f"- {label}: `{candidate[key] or 'first release'}`\n")
                handle.write("- Platforms: " + ", ".join(release_platforms(candidate)) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Source checkout with complete main history")
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("resolve")
    command.add_argument("--channel", required=True, choices=("nightly", "stable"))
    command.add_argument("--event", required=True)
    command.add_argument("--ref", required=True)
    command.add_argument("--sha", required=True)
    command.add_argument("--build", required=True, type=int)
    command.add_argument("--nightly-tag", default="")
    command.add_argument("--nightly-manifest-sha256", default="")
    command.add_argument("--platforms", default=json.dumps(list(ALL_OS)))
    command.add_argument("--output", type=Path, required=True)
    command.add_argument("--github-output", action="store_true")
    validate = commands.add_parser("validate-publication")
    validate.add_argument("--metadata", type=Path, required=True)
    validate.add_argument("--event", required=True, choices=("schedule", "workflow_dispatch"))
    args = parser.parse_args()
    repository = GitHubRepository(os.environ.get("GITHUB_REPOSITORY", ""), args.root)
    if args.command == "validate-publication":
        candidate = json.loads(args.metadata.read_text(encoding="utf-8"))
        head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=args.root, text=True, encoding="utf-8").strip()
        if candidate.get("commit") != head:
            raise ValueError("Publication metadata differs from the checked-out source commit")
        try:
            validate_publication(repository, candidate, event=args.event)
        except ScheduledNightlySkipped as skipped:
            print(f"Skipping scheduled publication: {skipped}")
            sys.exit(3)
        print(f"Publication checks passed: {candidate['tag']} from {candidate['commit']}")
        return
    candidate = resolve(repository, channel=args.channel, event=args.event, ref=args.ref,
                        sha=args.sha, build=args.build, nightly_tag=args.nightly_tag,
                        nightly_manifest_sha256=args.nightly_manifest_sha256,
                        pause_nightly=os.environ.get("PAUSE_NIGHTLY", "").lower() == "true",
                        platforms=validate_platforms(json.loads(args.platforms)))
    write_result(candidate, args.output, args.github_output)
    print(json.dumps(candidate, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError) as error:
        sys.exit(f"Release selection error: {error}")
