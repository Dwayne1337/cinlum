"""Release selection regressions: tested snapshots, channel history and cadence."""
from __future__ import annotations

import copy
import datetime as dt
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import android_signing
import release_notes

SPEC = importlib.util.spec_from_file_location("release_channel", ROOT / "scripts/release_channel.py")
CHANNEL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHANNEL)

A, B, C, D, UNRELATED = (character * 40 for character in "abcd9")
NOW = dt.datetime(2026, 12, 12, 20, tzinfo=dt.timezone.utc)


def manifest_sha256(item):
    return hashlib.sha256(json.dumps(item["_manifest"]).encode()).hexdigest()


def set_checksums(asset, raw):
    asset.update(size=len(raw), digest="sha256:" + hashlib.sha256(raw).hexdigest(), _raw=raw)


def nightly(base="3.0.0", sha=B, build=101, date="20261212", published="2026-12-12T10:00:00Z", platforms=None):
    return release_fixture("nightly", base, sha, build, date, published, platforms)


def stable(version="2.9.9", sha=A, build=1):
    return release_fixture("stable", version, sha, build, "20261211", "2026-12-11T00:00:00Z", None)


def release_fixture(channel, base, sha, build, date, published, platforms):
    version = base if channel == "stable" else f"{base}-nightly.{date}.{build}"
    tag = "v" + version
    entries = []
    scope = {"channel": channel} if platforms is None else {"channel": channel, "platforms": platforms}
    for kind in sorted(CHANNEL.historical_kinds(scope)):
        suffix = ".apk" if kind == "android" else ".tar.gz" if kind in {"source", "linux-x64", "linux-arm64"} else ".zip"
        entries.append({"file": f"Cinlum-{version}-{kind}{suffix}", "kind": kind, "bytes": 123, "sha256": "a" * 64})
    manifest = {
        "name": "Cinlum", "channel": channel, "tag": tag, "version": version,
        "base_version": base, "date": date, "build": build, "commit": sha, "artifacts": entries,
    }
    if platforms is not None:
        manifest["platforms"] = platforms
    assets = [{"name": entry["file"], "size": entry["bytes"], "id": index + 1} for index, entry in enumerate(entries)]
    assets += [{"name": "release-manifest.json", "size": 2000, "id": 8}, {"name": "SHA256SUMS", "size": 1000, "id": 9}]
    for asset in assets:
        asset.update(state="uploaded", digest="sha256:" + "a" * 64)
    raw = json.dumps(manifest).encode()
    assets[-2].update(size=len(raw), digest="sha256:" + hashlib.sha256(raw).hexdigest())
    set_checksums(assets[-1], "".join(
        f"{asset['digest'][7:]}  {asset['name']}\n" for asset in assets[:-1]
    ).encode())
    return {"id": build, "tag_name": tag, "prerelease": channel == "nightly", "draft": False, "published_at": published,
            "assets": assets, "_manifest": manifest, "_sha": sha}


class Repository:
    def __init__(self, releases=()):
        self.data = copy.deepcopy(list(releases))
        self.tags = {release["tag_name"]: release["_sha"] for release in self.data}
        self.versions = {A: "3.0.0", B: "3.0.0", C: "3.0.0", D: "3.0.0", UNRELATED: "3.0.0"}
        self.history = [A, B, C, D]

    def releases(self):
        return self.data

    def tag_exists(self, tag):
        return tag in self.tags

    def tag_sha(self, tag):
        return self.tags[tag]

    def is_ancestor(self, older, newer):
        return older == newer or (older in self.history and newer in self.history
                                  and self.history.index(older) <= self.history.index(newer))

    def desktop_build_script(self, sha):
        return (Path(__file__).resolve().parents[2] / "scripts/build-desktop.sh").read_text(encoding="utf-8")

    def source_version(self, sha):
        return self.versions[sha]

    def checksum_bytes(self, asset):
        return asset["_raw"]

    def manifest(self, release):
        return release["_manifest"]


class CandidateTests(unittest.TestCase):
    def select(self, repository, **overrides):
        arguments = dict(channel="stable", event="workflow_dispatch", ref="refs/heads/main",
                         sha=D, build=999, now=NOW)
        arguments.update(overrides)
        if arguments["channel"] == "stable":
            arguments.setdefault("nightly_tag", "highest")
        return CHANNEL.resolve(repository, **arguments)

    def test_history_skips_out_of_bounds_versions_dates_and_builds(self):
        for item in (stable("65536.0.0"), nightly(base="3.0.65536"),
                     nightly(date="20260229"), nightly(build=2_100_000_001)):
            with self.subTest(tag=item["tag_name"]):
                repo = Repository([item, nightly()])
                candidate = self.select(repo)
                self.assertEqual(candidate["source_nightly"], nightly()["tag_name"])
                CHANNEL.validate_publication(repo, candidate)
                with self.assertRaises(ValueError):
                    self.select(repo, nightly_tag=item["tag_name"], nightly_manifest_sha256=manifest_sha256(item))
        self.assertEqual(CHANNEL.parsed_tag("v65535.0.0-nightly.20240229.2100000000", "nightly"),
                         (65535, 0, 0, 20240229, 2_100_000_000))

    def test_stable_fixture_hashes_final_metadata_and_filenames(self):
        for item in (stable(), stable(build=1001)):
            assets = item["assets"]
            manifest = json.dumps(item["_manifest"]).encode()
            self.assertEqual(assets[-2]["size"], len(manifest))
            self.assertEqual(assets[-2]["digest"], "sha256:" + hashlib.sha256(manifest).hexdigest())
            self.assertEqual([a["name"] for a in assets[:-2]],
                             [entry["file"] for entry in item["_manifest"]["artifacts"]])
            CHANNEL.verify_checksums(assets[-1]["_raw"], {a["name"]: a["digest"][7:] for a in assets[:-1]})

    def test_stable_rejects_old_mac_targets_at_selection_even_for_partial_nightlies(self):
        for platforms in (["macos"], ["android"]):
            item = nightly(sha=B, platforms=platforms)
            repo = Repository([item])
            current = repo.desktop_build_script(B)
            for tag in ("highest", item["tag_name"]):
                for old in (current.replace("15.0", "14.0"), current.replace(":-15.0", ":-14.0"),
                            current.replace("<string>15.0", "<string>14.0")):
                    with self.subTest(platforms=platforms, tag=tag, script=old[:80]), \
                            mock.patch.object(repo, "desktop_build_script", return_value=old) as read, \
                            self.assertRaisesRegex(ValueError, "targets macOS 15.0"):
                        self.select(repo, nightly_tag=tag,
                                    nightly_manifest_sha256="" if tag == "highest" else manifest_sha256(item))
                    read.assert_called_once_with(B)

    def test_promotes_the_tested_commit_without_later_main_changes(self):
        candidate = nightly(sha=B)
        repo = Repository([candidate, stable()])
        actual = self.select(repo, nightly_tag=candidate["tag_name"], nightly_manifest_sha256=manifest_sha256(candidate))
        self.assertEqual(actual["commit"], B)
        self.assertNotEqual(actual["commit"], D)
        self.assertEqual(actual["workflow_commit"], D)
        self.assertEqual(actual["version"], "3.0.0")
        self.assertEqual(actual["source_nightly"], candidate["tag_name"])
        self.assertEqual(actual["previous_tag"], "v2.9.9")
        self.assertEqual(actual["previous_commit"], A)
        self.assertEqual(actual["build"], 999)
        self.assertTrue(actual["should_release"])

    def test_partial_nightly_promotes_its_exact_source_but_stable_rebuilds_every_platform(self):
        item = nightly(sha=B, platforms=["android"])
        repo = Repository([item])
        selected = self.select(repo, nightly_tag=item["tag_name"], nightly_manifest_sha256=manifest_sha256(item))
        self.assertEqual(selected["commit"], B)
        self.assertEqual(selected["workflow_commit"], D)
        self.assertEqual(selected["platforms"], list(CHANNEL.ALL_OS))
        self.assertEqual(selected["source_nightly_platforms"], ["android"])
        CHANNEL.validate_publication(repo, selected)
        changed = nightly(sha=B, platforms=["windows"])
        changed_repo = Repository([changed])
        with self.assertRaisesRegex(ValueError, "changed after selection"):
            CHANNEL.validate_publication(changed_repo, selected)

    def test_partial_manifest_cannot_omit_selected_package_or_source_or_add_unselected_package(self):
        for mutation in ("missing_binary", "missing_source", "legacy", "changed_selection"):
            item = nightly(platforms=["macos"])
            if mutation == "legacy":
                item["_manifest"].pop("platforms")
            elif mutation == "changed_selection":
                item["_manifest"]["platforms"] = ["linux"]
            else:
                kind = "source" if mutation == "missing_source" else "macos-x64"
                entry = next(e for e in item["_manifest"]["artifacts"] if e["kind"] == kind)
                item["_manifest"]["artifacts"].remove(entry)
                item["assets"] = [asset for asset in item["assets"] if asset["name"] != entry["file"]]
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                self.select(Repository([item]))

    def test_partial_nightly_rejects_well_formed_unselected_upload(self):
        item = nightly(platforms=["macos"])
        extra = dict(item["assets"][0], id=999, name=f"Cinlum-{item['tag_name'][1:]}-android.apk")
        checksum = item["assets"][-1]
        item["assets"].insert(-1, extra)
        set_checksums(checksum, checksum["_raw"] + f"{extra['digest'][7:]}  {extra['name']}\n".encode())
        with self.assertRaisesRegex(ValueError, "Published nightly assets are incomplete or unexpected"):
            self.select(Repository([item]))

    def test_manual_selection_empty_and_partial_stable_or_scheduled_are_rejected(self):
        chosen = self.select(Repository(), channel="nightly", platforms=["windows", "linux"])
        self.assertEqual(chosen["platforms"], ["windows", "linux"])
        for overrides in ({"channel": "nightly", "platforms": []},
                          {"channel": "nightly", "platforms": ["ios"]},
                          {"platforms": ["windows"]},
                          {"channel": "nightly", "event": "schedule", "platforms": ["android"]}):
            with self.subTest(overrides=overrides), self.assertRaises(ValueError):
                self.select(Repository([nightly()]), **overrides)

    def test_legacy_scope_requires_full_assets_and_explicit_bad_scope_is_rejected(self):
        legacy = nightly()
        self.assertNotIn("platforms", legacy["_manifest"])
        selected = self.select(Repository([legacy]))
        self.assertEqual(selected["source_nightly_platforms"], list(CHANNEL.ALL_OS))
        omitted = next(entry for entry in legacy["_manifest"]["artifacts"] if entry["kind"] == "android")
        legacy["_manifest"]["artifacts"].remove(omitted)
        legacy["assets"] = [asset for asset in legacy["assets"] if asset["name"] != omitted["file"]]
        with self.assertRaisesRegex(ValueError, "exactly the selected"):
            self.select(Repository([legacy]))
        for value in (None, [], "macos", ["macos", "macos"], ["ios"], ["macos", 1]):
            item = nightly()
            item["_manifest"]["platforms"] = value
            with self.subTest(platforms=value), self.assertRaises(ValueError):
                self.select(Repository([item]))

    def test_exact_promotion_requires_the_manifest_seen_during_testing(self):
        tested = nightly(sha=B)
        replacement = nightly(sha=C)
        tag = tested["tag_name"]
        repo = Repository([replacement])
        for digest in ("", "a" * 63, "A" * 64, manifest_sha256(tested)):
            with self.subTest(digest=digest), self.assertRaisesRegex(ValueError, "tested manifest"):
                self.select(repo, nightly_tag=tag, nightly_manifest_sha256=digest)
        digest = manifest_sha256(replacement)
        for selection in ({"nightly_tag": "highest"}, {"channel": "nightly"}):
            with self.subTest(selection=selection), self.assertRaisesRegex(ValueError, "digest"):
                self.select(repo, nightly_manifest_sha256=digest, **selection)
        selected = self.select(repo, nightly_tag=tag, nightly_manifest_sha256=digest)
        self.assertEqual(selected["commit"], C)
        self.assertEqual(selected["source_nightly_identity"]["assets"][CHANNEL.MANIFEST]["digest"],
                         "sha256:" + digest)

    def test_explicit_tag_can_choose_an_older_tested_nightly(self):
        earlier, later = nightly(sha=B), nightly(sha=C, build=201)
        repo = Repository([later, earlier])
        selected = self.select(repo, nightly_tag=earlier["tag_name"], nightly_manifest_sha256=manifest_sha256(earlier))
        self.assertEqual(selected["commit"], B)
        self.assertEqual(self.select(repo)["commit"], C)

    def test_stable_requires_a_deliberate_choice_before_reading_history(self):
        for options in ({}, {"nightly_tag": ""}, {"nightly_tag": "   "}, {"nightly_tag": "latest"}):
            repo = mock.Mock()
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, "exact tested nightly tag"):
                CHANNEL.resolve(repo, channel="stable", event="workflow_dispatch", ref="refs/heads/main",
                                sha=D, build=999, now=NOW, **options)
            repo.releases.assert_not_called()
        with self.assertRaisesRegex(ValueError, "only valid for stable"):
            self.select(Repository(), channel="nightly", nightly_tag="highest")

    def test_explicit_highest_uses_semantic_version_and_pins_before_building(self):
        older = nightly(base="3.0.9", sha=B, published="2026-12-12T19:00:00Z")
        newer = nightly(base="3.0.10", sha=C, published="2026-12-12T10:00:00Z")
        repo = Repository([older, newer])
        actual = self.select(repo, nightly_tag="highest")
        self.assertEqual(actual["commit"], C)
        self.assertEqual(actual["version"], "3.0.10")
        self.assertEqual(actual["source_nightly"], newer["tag_name"])
        later = nightly(base="3.0.11", sha=D, build=301)
        repo.data.append(later)
        repo.tags[later["tag_name"]] = D
        CHANNEL.validate_publication(repo, actual)
        self.assertEqual(actual["source_nightly_identity"], CHANNEL.nightly_identity(newer))

    def test_first_stable_does_not_compare_against_a_nightly(self):
        repo = Repository([nightly(sha=A, build=101), nightly(sha=B, build=201)])
        self.assertEqual(self.select(repo)["previous_tag"], "")

    def test_stable_rejects_missing_draft_or_non_prerelease_candidates(self):
        for change in ({"draft": True}, {"published_at": None}, {"prerelease": False}):
            item = nightly()
            item.update(change)
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "existing published nightly"):
                self.select(Repository([item]), nightly_tag=item["tag_name"], nightly_manifest_sha256=manifest_sha256(item))
        with self.assertRaisesRegex(ValueError, "existing published nightly"):
            self.select(Repository())

    def test_manifest_identity_must_match_real_tag_and_source(self):
        for field, value in (("commit", C), ("channel", "stable"), ("version", "3.0.1"),
                             ("base_version", "3.0.1"), ("date", "20261211"),
                             ("build", 99), ("tag", "v3.0.0"), ("name", "Other")):
            item = nightly()
            item["_manifest"][field] = value
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "manifest identity"):
                self.select(Repository([item]))

    def test_nightly_source_must_belong_to_main(self):
        with self.assertRaisesRegex(ValueError, "not an ancestor"):
            self.select(Repository([nightly(sha=UNRELATED)]))

    def test_selected_candidate_cannot_precede_current_stable_source(self):
        repo = Repository([stable("3.0.0", C), nightly(base="3.0.1", sha=B)])
        with self.assertRaisesRegex(ValueError, "predates or diverges"):
            self.select(repo)

    def test_stable_version_must_advance_past_existing_stable(self):
        for released in ("3.0.0", "3.1.0"):
            with self.subTest(released=released), self.assertRaisesRegex(ValueError, "newer than every"):
                self.select(Repository([stable(released), nightly()]))

    def test_existing_unpublished_tag_cannot_be_overwritten(self):
        repo = Repository([nightly()])
        repo.tags["v3.0.0"] = A
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.select(repo)

    def test_promotion_requires_matching_digests_and_unique_uploaded_ids(self):
        for change in ({"digest": "sha256:" + "b" * 64}, {"digest": None}, {"id": 8},
                       {"state": "starter"}, {"id": False}):
            item = nightly(platforms=["macos"])
            item["assets"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.select(Repository([item]))

    def test_manifest_digest_covers_original_bytes(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        raw = b'{"build":101}\r\n'
        asset = {"id": 1, "name": CHANNEL.MANIFEST, "size": len(raw),
                 "digest": "sha256:" + hashlib.sha256(raw).hexdigest()}
        with mock.patch.object(CHANNEL.subprocess, "check_output", return_value=raw):
            self.assertEqual(repository.manifest({"assets": [asset]}), {"build": 101})
        with mock.patch.object(CHANNEL.subprocess, "check_output", return_value=raw.replace(b"101", b"102")):
            with self.assertRaisesRegex(ValueError, "differs"):
                repository.manifest({"assets": [dict(asset, id=2)]})

    def test_promotion_and_scheduled_coverage_require_verified_checksums(self):
        for case in ("digest", "size", "limit", "missing", "extra", "package", "manifest", "duplicate"):
            item = nightly(sha=D)
            asset = item["assets"][-1]
            lines = asset["_raw"].splitlines(keepends=True)
            if case == "digest":
                asset["digest"] = "sha256:" + "b" * 64
            elif case == "size":
                asset["size"] += 1
            elif case == "limit":
                asset["size"] = CHANNEL.MAX_CHECKSUM_BYTES + 1
            else:
                if case == "missing":
                    lines.pop()
                elif case == "extra":
                    lines.append(b"0" * 64 + b"  extra.zip\n")
                elif case == "duplicate":
                    lines.append(lines[0])
                else:
                    index = 0 if case == "package" else -1
                    lines[index] = b"0" * 64 + lines[index][64:]
                set_checksums(asset, b"".join(lines))
            for options in ({}, {"channel": "nightly", "event": "schedule"}):
                with self.subTest(case=case, options=options), self.assertRaisesRegex(ValueError, "(?i)checksum"):
                    self.select(Repository([item]), **options)

    def test_checksum_download_uses_asset_id_and_bounds_actual_bytes(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        for raw in (b"abc", b"abcdef"):
            with self.subTest(raw=raw), mock.patch.object(CHANNEL.subprocess, "Popen") as start:
                process = start.return_value.__enter__.return_value
                process.stdout = io.BytesIO(raw)
                process.wait.return_value = 0
                asset = {"id": 19, "size": 3}
                if len(raw) == 3:
                    self.assertEqual(repository.checksum_bytes(asset), raw)
                else:
                    with self.assertRaisesRegex(ValueError, "Oversized"):
                        repository.checksum_bytes(asset)
                    process.kill.assert_called_once()
                    self.assertEqual(process.stdout.tell(), 4)
                self.assertEqual(start.call_args.args[0][-1], "repos/owner/repo/releases/assets/19")

    def test_history_cache_requires_unchanged_id_size_and_verified_digest(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        raw = b'{"build":101}'
        changed = b'{"build":102}'
        asset = {"id": 1, "name": CHANNEL.MANIFEST, "size": len(raw),
                 "digest": "sha256:" + hashlib.sha256(raw).hexdigest()}
        release = {"assets": [asset]}
        with mock.patch.object(CHANNEL.subprocess, "check_output",
                               side_effect=[raw, raw, changed, changed, raw, changed]) as fetch:
            repository.manifest(release)["build"] = 999
            self.assertEqual(repository.manifest(release)["build"], 101)
            self.assertEqual(fetch.call_count, 1)
            asset["id"] = 2
            self.assertEqual(repository.manifest(release)["build"], 101)
            asset["digest"] = "sha256:" + hashlib.sha256(changed).hexdigest()
            self.assertEqual(repository.manifest(release)["build"], 102)
            asset["size"] += 1
            with self.assertRaisesRegex(ValueError, "differs"):
                repository.manifest(release)
            asset["size"] -= 1
            asset.pop("digest")
            self.assertEqual(repository.manifest(release)["build"], 101)
            self.assertEqual(repository.manifest(release)["build"], 102)
            self.assertEqual(fetch.call_count, 6)

    def test_incomplete_or_changed_published_assets_cannot_be_promoted(self):
        for mutation in ("missing", "wrong_size", "duplicate", "extra", "no_checksums", "wrong_name", "invalid_hash", "missing_manifest_entry"):
            item = nightly()
            if mutation == "missing":
                item["assets"].pop(0)
            elif mutation == "wrong_size":
                item["assets"][0]["size"] += 1
            elif mutation == "duplicate":
                item["assets"].append(copy.deepcopy(item["assets"][0]))
            elif mutation == "extra":
                item["assets"].append({"name": "unexpected.zip", "size": 12})
            elif mutation == "no_checksums":
                item["assets"].pop()
            elif mutation == "wrong_name":
                item["_manifest"]["artifacts"][0]["file"] = "../unexpected.apk"
            elif mutation == "invalid_hash":
                item["_manifest"]["artifacts"][0]["sha256"] = "not a checksum"
            else:
                item["_manifest"]["artifacts"].pop()
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                self.select(Repository([item]))

    def test_nightly_always_builds_the_frozen_main_commit(self):
        actual = self.select(Repository([nightly(sha=B)]), channel="nightly")
        self.assertEqual(actual["commit"], D)
        self.assertEqual(actual["tag"], "v3.0.0-nightly.20261212.999")
        self.assertEqual(actual["source_nightly"], "")

    def test_nightly_compares_to_previous_nightly_even_after_stable_release(self):
        item = nightly(sha=B)
        actual = self.select(Repository([stable("3.0.0", B), item]), channel="nightly")
        self.assertEqual(actual["previous_tag"], item["tag_name"])
        self.assertEqual(actual["base_version"], "3.0.1")

    def test_nightly_history_ignores_drafts_and_non_ancestor_snapshots(self):
        good = nightly(sha=A)
        unrelated = nightly(sha=UNRELATED, build=201)
        draft = nightly(sha=C, build=301)
        draft["draft"] = True
        actual = self.select(Repository([draft, unrelated, good]), channel="nightly")
        self.assertEqual(actual["previous_tag"], good["tag_name"])

    def test_first_nightly_can_compare_against_stable(self):
        actual = self.select(Repository([stable()]), channel="nightly")
        self.assertEqual(actual["previous_tag"], "v2.9.9")

    def test_nightly_baseline_covers_every_selected_os(self):
        full = nightly(sha=A)
        macos = nightly(sha=B, build=201, platforms=["macos"])
        windows = nightly(sha=C, build=301, platforms=["windows"])
        repo = Repository([full, macos, windows])
        for platforms, expected in (
            (["macos"], macos), (["windows"], windows),
            (["linux"], full), (list(CHANNEL.ALL_OS), full),
        ):
            with self.subTest(platforms=platforms):
                actual = self.select(repo, channel="nightly", platforms=platforms)
                self.assertEqual(actual["previous_tag"], expected["tag_name"])

    def test_baseline_requires_each_requested_package_in_manifest_and_uploads(self):
        previous = nightly(sha=A, platforms=["macos"])
        for missing in ("macos-x64", "macos-arm64", "source"):
            for location in ("manifest", "uploads"):
                newer = nightly(sha=B, build=201, platforms=["macos"])
                entries = newer["_manifest"]["artifacts"]
                entry = next(entry for entry in entries if entry["kind"] == missing)
                if location == "manifest":
                    entries.remove(entry)
                else:
                    newer["assets"] = [asset for asset in newer["assets"] if asset["name"] != entry["file"]]
                with self.subTest(missing=missing, location=location):
                    selected = self.select(Repository([newer, previous]), channel="nightly", platforms=["macos"])
                    self.assertEqual(selected["previous_tag"], previous["tag_name"])

    def test_nightly_without_covering_nightly_falls_back_to_covering_stable(self):
        partial = nightly(sha=B, platforms=["macos"])
        for platforms in (["windows"], list(CHANNEL.ALL_OS)):
            with self.subTest(platforms=platforms):
                actual = self.select(Repository([partial, stable()]),
                                     channel="nightly", platforms=platforms)
                self.assertEqual(actual["previous_tag"], "v2.9.9")
        actual = self.select(Repository([partial]), channel="nightly", platforms=["windows"])
        self.assertEqual(actual["previous_tag"], "")

    def test_missing_manifest_is_not_a_full_coverage_baseline(self):
        partial = nightly(sha=B, platforms=["macos"])
        old_nightly = nightly(sha=A)
        old_stable = stable()
        for release in (old_nightly, old_stable):
            release["assets"] = [asset for asset in release["assets"]
                                 if asset["name"] != "release-manifest.json"]
        actual = self.select(Repository([partial, old_nightly, old_stable]),
                             channel="nightly", platforms=["windows"])
        self.assertEqual(actual["previous_tag"], "")
        actual = self.select(Repository([partial, old_stable]))
        self.assertEqual(actual["previous_tag"], "")

    def test_malformed_or_unreadable_baseline_manifest_fails_closed(self):
        for manifest in ([], {"platforms": None}, {"platforms": []}):
            item = nightly(sha=A)
            item["_manifest"] = manifest
            with self.subTest(manifest=manifest), self.assertRaises(ValueError):
                self.select(Repository([item]), channel="nightly")
        repo = Repository([nightly(sha=A)])
        with mock.patch.object(repo, "manifest", side_effect=ValueError("GitHub request failed")):
            with self.assertRaisesRegex(ValueError, "request failed"):
                self.select(repo, channel="nightly")

    def test_new_stable_base_is_derived_without_modifying_source_version(self):
        repo = Repository([stable("3.0.0")])
        actual = self.select(repo, channel="nightly")
        self.assertEqual(actual["base_version"], "3.0.1")
        self.assertEqual(repo.source_version(D), "3.0.0")
        promoted = self.select(Repository([stable("3.0.0"), nightly(base="3.0.1")]))
        self.assertEqual(promoted["version"], "3.0.1")

    def test_explicit_source_version_bump_is_preserved(self):
        repo = Repository([stable("3.0.0")])
        repo.versions[D] = "4.0.0"
        self.assertEqual(self.select(repo, channel="nightly")["base_version"], "4.0.0")

    def test_schedule_skips_when_paused_unchanged_or_too_soon(self):
        cases = (
            (Repository(), {"pause_nightly": True}, "paused"),
            (Repository([nightly(sha=D)]), {}, "No new main commits"),
            (Repository([nightly(published="2026-12-12T15:00:00Z")]), {}, "six hours"),
        )
        for repo, options, reason in cases:
            with self.subTest(reason=reason):
                actual = self.select(repo, channel="nightly", event="schedule", **options)
                self.assertFalse(actual["should_release"])
                self.assertIn(reason, actual["reason"])

    def test_schedule_can_publish_first_nightly_and_after_six_hours(self):
        for repo in (Repository(), Repository([nightly(published="2026-12-12T14:00:00Z")])):
            with self.subTest(releases=len(repo.data)):
                self.assertTrue(self.select(repo, channel="nightly", event="schedule")["should_release"])

    def test_schedule_counts_the_latest_publication_across_nightly_versions(self):
        high = nightly(base="3.0.2", sha=A, published="2026-12-12T10:00:00Z")
        later = nightly(base="3.0.1", sha=B, published="2026-12-12T19:00:00Z")
        actual = self.select(Repository([high, later]), channel="nightly", event="schedule")
        self.assertFalse(actual["should_release"])
        self.assertIn("six hours", actual["reason"])

    def test_partial_same_source_nightly_allows_full_schedule_after_six_hours(self):
        partial = nightly(sha=D, platforms=["macos"], published="2026-12-12T14:00:00Z")
        actual = self.select(Repository([partial]), channel="nightly", event="schedule")
        self.assertTrue(actual["should_release"])
        self.assertEqual(actual["platforms"], list(CHANNEL.ALL_OS))
        self.assertEqual(actual["previous_tag"], "")

    def test_recent_partial_nightly_still_delays_full_schedule(self):
        full = nightly(sha=A, published="2026-12-12T10:00:00Z")
        partial = nightly(sha=D, build=201, platforms=["macos"],
                          published="2026-12-12T15:00:00Z")
        actual = self.select(Repository([full, partial]), channel="nightly", event="schedule")
        self.assertFalse(actual["should_release"])
        self.assertIn("six hours", actual["reason"])

    def test_complete_same_source_nightly_prevents_repeat_after_partial_nightly(self):
        for platforms in (None, list(CHANNEL.ALL_OS)):
            full = nightly(sha=D, platforms=platforms, published="2026-12-12T10:00:00Z")
            partial = nightly(sha=D, build=201, platforms=["macos"],
                              published="2026-12-12T11:00:00Z")
            with self.subTest(platforms=platforms):
                actual = self.select(Repository([partial, full]), channel="nightly", event="schedule")
                self.assertFalse(actual["should_release"])
                self.assertIn("No new main commits", actual["reason"])

    def test_incomplete_upload_respects_interval_but_cannot_be_promoted(self):
        for platforms in (None, list(CHANNEL.ALL_OS)):
            for index in (0, -3, -1):
                item = nightly(sha=D, platforms=platforms, published="2026-12-12T14:00:00Z")
                missing = item["assets"].pop(index)
                repo = Repository([item])
                with self.subTest(platforms=platforms, missing=missing["name"]):
                    with self.assertRaises(ValueError):
                        self.select(repo)
                    candidate = self.select(repo, channel="nightly", event="schedule")
                    self.assertTrue(candidate["should_release"])
                    CHANNEL.validate_publication(repo, candidate, event="schedule", now=NOW)
                    recent = self.select(repo, channel="nightly", event="schedule", now=NOW - dt.timedelta(seconds=1))
                    self.assertIn("six hours", recent["reason"])
                    repo.data.append(nightly(sha=D, build=100))
                    repo.tags[repo.data[-1]["tag_name"]] = D
                    self.assertIn("No new main commits", self.select(repo, channel="nightly", event="schedule")["reason"])

    def test_schedule_does_not_treat_read_failures_as_missing_uploads(self):
        for operation in ("manifest", "checksum_bytes", "tag_sha"):
            repo = Repository([nightly(sha=D)])
            with self.subTest(operation=operation), mock.patch.object(repo, operation, side_effect=ValueError("API failed")), \
                    self.assertRaisesRegex(ValueError, "API failed"):
                self.select(repo, channel="nightly", event="schedule")

    def test_same_source_release_without_manifest_does_not_suppress_schedule(self):
        item = nightly(sha=D)
        item["assets"] = [asset for asset in item["assets"] if asset["name"] != "release-manifest.json"]
        actual = self.select(Repository([item]), channel="nightly", event="schedule")
        self.assertTrue(actual["should_release"])
        self.assertEqual(actual["previous_tag"], "")

    def test_schedule_rechecks_coverage_and_interval_while_locked(self):
        candidate = self.select(Repository(), channel="nightly", event="schedule")
        for prior, reason in (
            (nightly(sha=D), "No new main commits"),
            (nightly(sha=D, platforms=["macos"], published="2026-12-12T19:00:00Z"), "six hours"),
            (nightly(sha=B, published="2026-12-12T19:00:00Z"), "six hours"),
        ):
            repository = Repository([prior])
            with self.subTest(reason=reason), self.assertRaisesRegex(CHANNEL.ScheduledNightlySkipped, reason):
                CHANNEL.validate_publication(repository, candidate, event="schedule", now=NOW)
            CHANNEL.validate_publication(repository, candidate, event="workflow_dispatch", now=NOW)
        partial = nightly(sha=D, platforms=["macos"], published="2026-12-12T14:00:00Z")
        CHANNEL.validate_publication(Repository([partial]), candidate, event="schedule", now=NOW)

    def test_manual_nightly_bypasses_schedule_only_restrictions(self):
        repo = Repository([nightly(sha=D, published="2026-12-12T19:00:00Z")])
        self.assertTrue(self.select(repo, channel="nightly", pause_nightly=True)["should_release"])

    def test_release_source_and_input_guards(self):
        for overrides in ({"ref": "refs/heads/nightly"}, {"event": "pull_request"},
                          {"event": "schedule"}, {"sha": "main"}, {"build": 0},
                          {"build": 2_100_000_001}, {"nightly_tag": "v3.0.0"},
                          {"nightly_tag": "v3.0.0-nightly.20260231.1"},
                          {"channel": "nightly", "nightly_tag": "v3.0.0-nightly.20261212.101"}):
            with self.subTest(overrides=overrides), self.assertRaises(ValueError):
                self.select(Repository([nightly()]), **overrides)


class RepositoryAccessTests(unittest.TestCase):
    def test_lightweight_tag_resolves_without_tag_object_lookup(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        with mock.patch.object(repository, "api", return_value={"object": {"type": "commit", "sha": B}}) as api:
            self.assertEqual(repository.tag_sha("v3.0.0"), B)
            api.assert_called_once_with("repos/owner/repo/git/ref/tags/v3.0.0")

    def test_annotated_tag_is_peeled_without_using_target_commitish(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        with mock.patch.object(repository, "api", side_effect=[
            {"object": {"type": "tag", "sha": A}},
            {"object": {"type": "commit", "sha": B}},
        ]) as api:
            self.assertEqual(repository.tag_sha("v3.0.0"), B)
            self.assertEqual(repository.tag_sha("v3.0.0"), B)
            self.assertEqual(api.call_count, 2)

    def test_blob_tag_is_rejected(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        with mock.patch.object(repository, "api", return_value={"object": {"type": "blob", "sha": A}}):
            with self.assertRaisesRegex(ValueError, "does not resolve"):
                repository.tag_sha("v3.0.0")

    def test_every_release_page_is_used(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        with mock.patch.object(repository, "api", return_value=[[{"id": 1}], [{"id": 2}]]):
            self.assertEqual(repository.releases(), [{"id": 1}, {"id": 2}])

    def test_api_failure_is_not_treated_as_a_missing_tag(self):
        repository = CHANNEL.GitHubRepository("owner/repo")
        with mock.patch.object(CHANNEL.subprocess, "run", return_value=mock.Mock(returncode=1, stderr="HTTP 403", stdout="")):
            with self.assertRaisesRegex(ValueError, "request failed"):
                repository.tag_exists("v3.0.0")
        with mock.patch.object(CHANNEL.subprocess, "run", return_value=mock.Mock(returncode=1, stderr="HTTP 404", stdout="")):
            self.assertFalse(repository.tag_exists("v3.0.0"))

    def test_output_is_explicit_and_preserves_selected_snapshot(self):
        candidate = CHANNEL.resolve(Repository([nightly()]), channel="stable", event="workflow_dispatch", nightly_tag="highest",
                                    ref="refs/heads/main", sha=D, build=999, now=NOW)
        with tempfile.TemporaryDirectory() as folder:
            output, github_output, summary = (Path(folder) / name for name in ("candidate.json", "output", "summary"))
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(github_output), "GITHUB_STEP_SUMMARY": str(summary)}):
                CHANNEL.write_result(candidate, output, github_output=True)
            self.assertEqual(json.loads(output.read_text(encoding="utf-8"))["commit"], B)
            self.assertIn("should_release=true\n", github_output.read_text(encoding="utf-8"))
            self.assertIn(B, summary.read_text(encoding="utf-8"))


class HistoryRequestTests(unittest.TestCase):
    def indexed_nightly(self, build, certificate="a" * 64):
        release = nightly(build=build)
        manifest = release["_manifest"]
        artifacts = manifest.pop("artifacts")
        manifest[android_signing.CERTIFICATE_FIELD] = certificate
        release["body"] = release_notes.indexed_notes("Credits for Zoë", manifest)
        manifest.update(artifacts=sorted(artifacts, key=lambda entry: entry["file"]),
                        release_notes_sha256=release_notes.notes_digest(release["body"]))
        raw = release_notes.manifest_bytes(manifest)
        release["assets"][-2].update(id=build * 100, size=len(raw),
                                     digest="sha256:" + hashlib.sha256(raw).hexdigest())
        return release

    def setUp(self):
        self.candidate = CHANNEL.resolve(Repository(), channel="nightly", event="workflow_dispatch",
                                         ref="refs/heads/main", sha=D, build=999, now=NOW)
        self.candidate[android_signing.CERTIFICATE_FIELD] = "a" * 64

    def test_paginated_history_and_independent_signer_scan_need_no_per_nightly_requests(self):
        for count in (1, 250):
            releases = [self.indexed_nightly(build) for build in range(1, count + 1)]
            pages = [releases[start:start + 100] for start in range(0, count, 100)]
            repo = CHANNEL.GitHubRepository("owner/repo")
            with self.subTest(count=count), mock.patch.object(repo, "api", return_value=pages) as listing, \
                    mock.patch.object(repo, "tag_exists", return_value=False), \
                    mock.patch.object(repo, "is_ancestor", return_value=True), \
                    mock.patch.object(CHANNEL.subprocess, "check_output") as fetch:
                CHANNEL.validate_publication(repo, self.candidate, event="schedule", now=NOW)
                android_signing.validate_manifest_signer(repo, self.candidate)
                self.assertEqual(listing.call_args_list, [mock.call("repos/owner/repo/releases?per_page=100",
                                                                    paginate=True)] * 2)
                fetch.assert_not_called()
                with self.assertRaisesRegex(ValueError, "newer release build"):
                    CHANNEL.validate_publication(repo, dict(self.candidate, build=1,
                                                            tag="v3.0.0-nightly.20261212.1",
                                                            version="3.0.0-nightly.20261212.1"))
                pages[0][0] = self.indexed_nightly(1, certificate="b" * 64)
                with self.assertRaisesRegex(ValueError, "differs"):
                    android_signing.validate_manifest_signer(repo, self.candidate)

    def test_mismatched_download_cannot_rescue_an_edited_history_index(self):
        repo = CHANNEL.GitHubRepository("owner/repo")
        previous = self.indexed_nightly(1)
        previous["body"] = self.indexed_nightly(2)["body"]
        with mock.patch.object(repo, "releases", return_value=[previous]), \
                mock.patch.object(CHANNEL.subprocess, "check_output", return_value=b"{}") as fetch, \
                self.assertRaisesRegex(ValueError, "differs from GitHub asset metadata"):
            android_signing.validate_manifest_signer(repo, self.candidate)
        fetch.assert_called_once()

    def test_edited_index_requires_a_verified_download_and_legacy_budget_is_shared(self):
        repo = CHANNEL.GitHubRepository("owner/repo")
        edited, legacy = self.indexed_nightly(1), self.indexed_nightly(2)
        edited["body"] = self.indexed_nightly(3)["body"]
        del legacy["body"]
        raw = release_notes.manifest_bytes(edited["_manifest"])
        with mock.patch.object(CHANNEL, "MAX_MANIFEST_DOWNLOADS", 1), \
                mock.patch.object(repo, "releases", return_value=[edited]) as releases, \
                mock.patch.object(repo, "tag_exists", return_value=False), \
                mock.patch.object(repo, "is_ancestor", return_value=True), \
                mock.patch.object(CHANNEL.subprocess, "check_output", return_value=raw) as fetch:
            CHANNEL.validate_publication(repo, self.candidate)
            releases.return_value = [edited, legacy]
            with self.assertRaisesRegex(ValueError, "download budget"):
                android_signing.validate_manifest_signer(repo, self.candidate)
            fetch.assert_called_once()


class PublicationTests(unittest.TestCase):
    def setUp(self):
        self.repository = Repository([nightly(sha=B)])
        self.candidate = CHANNEL.resolve(self.repository, channel="stable", event="workflow_dispatch",
                                         nightly_tag=self.repository.data[0]["tag_name"],
                                         nightly_manifest_sha256=manifest_sha256(self.repository.data[0]),
                                         ref="refs/heads/main", sha=D, build=999, now=NOW)

    def test_unchanged_tested_candidate_passes_publication(self):
        CHANNEL.validate_publication(self.repository, self.candidate)

    def test_promotion_retains_release_and_every_uploaded_identity(self):
        for index, field in ((0, "id"), (-1, "id"), (-2, "id"), (-1, "digest"), (-2, "digest")):
            repository = copy.deepcopy(self.repository)
            asset = repository.data[0]["assets"][index]
            asset[field] = 100 if field == "id" else "sha256:" + "b" * 64
            with self.subTest(index=index, field=field), self.assertRaisesRegex(ValueError, "changed after selection"):
                CHANNEL.validate_publication(repository, self.candidate)
        with self.assertRaisesRegex(ValueError, "fresh build"):
            CHANNEL.validate_publication(self.repository, dict(self.candidate, source_nightly_identity={}))
        self.repository.data[0]["assets"].reverse()
        self.repository.data[0]["assets"][0]["download_count"] = 100
        CHANNEL.validate_publication(self.repository, self.candidate)
        self.repository.data[0]["id"] += 1
        with self.assertRaisesRegex(ValueError, "changed after selection"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_nightly_tag_cannot_move_after_selection(self):
        tag = self.candidate["source_nightly"]
        self.repository.tags[tag] = C
        self.repository.data[0]["_manifest"]["commit"] = C
        with self.assertRaisesRegex(ValueError, "changed after selection"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_nightly_manifest_cannot_change_independently_of_tag(self):
        self.repository.data[0]["_manifest"]["commit"] = C
        with self.assertRaisesRegex(ValueError, "manifest identity"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_nightly_cannot_be_deleted_or_returned_to_draft_after_selection(self):
        for action in ("delete", "draft"):
            repository = copy.deepcopy(self.repository)
            if action == "delete":
                repository.data.clear()
            else:
                repository.data[0]["draft"] = True
            with self.subTest(action=action), self.assertRaisesRegex(ValueError, "no longer"):
                CHANNEL.validate_publication(repository, self.candidate)

    def test_intervening_lower_stable_requires_new_notes_before_tag_creation(self):
        older = stable("2.9.9", A)
        self.repository.data.append(older)
        self.repository.tags[older["tag_name"]] = A
        with self.assertRaisesRegex(ValueError, "baseline changed.*fresh draft"):
            CHANNEL.validate_publication(self.repository, self.candidate)
        self.assertNotIn(self.candidate["tag"], self.repository.tags)
        frozen = dict(self.candidate, previous_tag=older["tag_name"])
        with self.assertRaisesRegex(ValueError, "baseline changed"):
            CHANNEL.validate_publication(self.repository, frozen)
        frozen["previous_commit"] = A
        CHANNEL.validate_publication(self.repository, frozen)
        self.repository.tags[older["tag_name"]] = B
        with self.assertRaisesRegex(ValueError, "baseline changed"):
            CHANNEL.validate_publication(self.repository, frozen)

    def test_stable_cannot_be_overtaken_while_building(self):
        newer = stable("3.0.0", B)
        self.repository.data.append(newer)
        self.repository.tags[newer["tag_name"]] = B
        with self.assertRaisesRegex(ValueError, "already exists"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_nightly_for_now_released_stable_version_is_rejected(self):
        candidate = CHANNEL.resolve(self.repository, channel="nightly", event="workflow_dispatch",
                                    ref="refs/heads/main", sha=D, build=999, now=NOW)
        newer = stable("3.0.0", B)
        self.repository.data.append(newer)
        self.repository.tags[newer["tag_name"]] = B
        with self.assertRaisesRegex(ValueError, "stable release has already reached"):
            CHANNEL.validate_publication(self.repository, candidate)

    def test_newer_release_build_blocks_publication_across_platforms_and_channels(self):
        for platforms in (None, ["macos"], ["windows"]):
            repository = copy.deepcopy(self.repository)
            newer = nightly(sha=C, build=1001, platforms=platforms)
            repository.data.append(newer)
            repository.tags[newer["tag_name"]] = C
            with self.subTest(platforms=platforms), self.assertRaisesRegex(ValueError, "newer release build"):
                CHANNEL.validate_publication(repository, self.candidate)

    def test_lower_stable_version_with_newer_build_blocks_publication(self):
        newer = stable("2.9.9", A, build=1001)
        self.repository.data.append(newer)
        self.repository.tags[newer["tag_name"]] = A
        with self.assertRaisesRegex(ValueError, "newer release build"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_unpublished_newer_build_does_not_block_publication(self):
        draft = nightly(sha=C, build=1001)
        draft["draft"] = True
        self.repository.data.append(draft)
        self.repository.tags[draft["tag_name"]] = C
        CHANNEL.validate_publication(self.repository, self.candidate)

    def test_invalid_prior_manifest_build_fails_closed(self):
        older = stable()
        older["_manifest"]["build"] = "101"
        self.repository.data.append(older)
        self.repository.tags[older["tag_name"]] = A
        with self.assertRaisesRegex(ValueError, "invalid build number"):
            CHANNEL.validate_publication(self.repository, self.candidate)

    def test_build_history_needs_a_trustworthy_stable_manifest(self):
        for change in ("missing", "unhashed", "mismatched"):
            older = stable()
            if change == "missing":
                older["assets"] = []
            elif change == "unhashed":
                older["assets"][-2].pop("digest")
            else:
                older["_manifest"]["tag"] = "v2.8.0"
            repo = Repository([older, nightly()])
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "invalid build|manifest"):
                CHANNEL.validate_publication(repo, self.candidate)

    def test_build_history_ignores_unrelated_published_tags(self):
        other = dict(nightly(build=1001), tag_name="unrelated")
        CHANNEL.validate_publication(Repository([other, nightly()]), self.candidate)

    def test_valid_nightly_without_manifest_still_reserves_build(self):
        other = nightly(build=1001)
        other["assets"] = []
        with self.assertRaisesRegex(ValueError, "newer release build"):
            CHANNEL.validate_publication(Repository([other, nightly()]), self.candidate)

    def test_nightly_build_cannot_disagree_with_tag(self):
        other = nightly(build=1001)
        other["_manifest"]["build"] = 1
        with self.assertRaisesRegex(ValueError, "differs from its tag"):
            CHANNEL.validate_publication(Repository([other, nightly()]), self.candidate)

    def test_candidate_identity_cannot_drift(self):
        for field, value in (("commit", UNRELATED), ("workflow_commit", "main"),
                             ("version", "9.0.0"), ("tag", "v9.0.0"), ("build", 0),
                             ("date", "20260231"), ("source_nightly", "v3.0.0-nightly.20261212.111")):
            with self.subTest(field=field), self.assertRaises(ValueError):
                CHANNEL.validate_publication(self.repository, {**self.candidate, field: value})


if __name__ == "__main__":
    unittest.main()
