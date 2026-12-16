"""Exercise existing-draft publication with passive bytes and mocked GitHub state."""
from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import finalize_release as FINALIZE
import release_channel as CHANNEL

A, B, C, D = (character * 40 for character in "abcd")


def digest(value: bytes) -> str:
    return hashlib.sha256(value).hexdigest()


def release_fixture(*, channel="nightly", platforms=None, build=202, identifier=7, published=False, base="3.0.0",
                    manifest_updates=None, legacy_mac=False):
    platforms = platforms or (["macos"] if channel == "nightly" else list(CHANNEL.ALL_OS))
    version = base if channel == "stable" else f"{base}-nightly.20261213.{build}"
    body = "Reviewed changes and contributors"
    manifest = {
        "release_notes_sha256": digest(body.encode("utf-8")),
        "name": "Cinlum", "channel": channel, "tag": "v" + version, "version": version,
        "base_version": base, "source_version": base, "commit": B, "workflow_commit": C,
        "date": "20261213", "build": build, "platforms": platforms,
        "previous_tag": "",
        "source_nightly": f"v{base}-nightly.20261213.101" if channel == "stable" else "",
        "source_nightly_platforms": ["macos"] if channel == "stable" else [],
    }
    if "macos" in platforms and not legacy_mac:
        manifest["macos_architectures"] = ["arm64"]
    if channel == "stable":
        source, _, _ = release_fixture(build=101, identifier=8, published=True, base=base, legacy_mac=legacy_mac)
        manifest["source_nightly_identity"] = CHANNEL.nightly_identity(source)
    if "android" in platforms:
        manifest["android_signing_certificate_sha256"] = "e" * 64
    contents, entries = {}, []
    kinds = CHANNEL.expected_kinds(manifest)
    if legacy_mac and "macos" in platforms:
        kinds.add("macos-x64")
    for kind in sorted(kinds):
        suffix = ".apk" if kind == "android" else ".tar.gz" if kind in {"source", "linux-x64", "linux-arm64"} else ".zip"
        name = f"Cinlum-{version}-{kind}{suffix}"
        value = ("test-only passive fixture: " + kind).encode()
        contents[name] = value
        entries.append({"file": name, "kind": kind, "bytes": len(value), "sha256": digest(value)})
    manifest["artifacts"] = entries
    manifest.update(manifest_updates or {})
    contents[FINALIZE.MANIFEST] = (json.dumps(manifest, indent=2) + "\n").encode()
    contents[FINALIZE.CHECKSUMS] = "".join(
        f"{digest(value)}  {name}\n" for name, value in sorted(contents.items())
    ).encode()
    assets = [{"id": identifier * 20 + index, "name": name, "size": len(value),
               "digest": "sha256:" + digest(value), "state": "uploaded",
               "created_at": "2026-12-13T01:00:00Z", "updated_at": "2026-12-13T01:00:00Z"}
              for index, (name, value) in enumerate(contents.items(), 1)]
    release = {"id": identifier, "tag_name": "v" + version, "name": "Cinlum " + version,
               "body": body, "target_commitish": B,
               "prerelease": channel == "nightly", "draft": not published,
               "published_at": "2026-12-13T01:30:00Z" if published else None,
               "updated_at": "2026-12-13T01:00:00Z", "assets": assets}
    return release, manifest, {asset["id"]: contents[asset["name"]] for asset in assets}


class Repository:
    repository = "owner/repo"
    root = Path.cwd()

    def __init__(self, *, channel="nightly", platforms=None, manifest_updates=None, legacy_mac=False):
        self.item, self.candidate, self.contents = release_fixture(
            channel=channel, platforms=platforms, manifest_updates=manifest_updates, legacy_mac=legacy_mac)
        self.data = [self.item]
        self.manifests = {self.item["id"]: self.candidate}
        self.tags = {self.item["tag_name"]: B}
        self.published, self.downloaded, self.events = [], [], []
        if channel == "stable":
            self.add_published(build=101, identifier=8, legacy_mac=legacy_mac)

    def add_published(self, **kwargs):
        item, manifest, contents = release_fixture(published=True, **kwargs)
        self.data.append(item)
        self.manifests[item["id"]] = manifest
        self.contents.update(contents)
        self.tags[item["tag_name"]] = B
        return item

    def releases(self):
        return copy.deepcopy(self.data)

    def draft(self, tag):
        return copy.deepcopy(next(item for item in self.data if item["tag_name"] == tag))

    def release(self, identifier):
        return copy.deepcopy(next(item for item in self.data if item["id"] == identifier))

    def tag_exists(self, tag):
        return tag in self.tags

    def tag_sha(self, tag):
        return self.tags[tag]

    def clear_tag_cache(self):
        self.events.append("clear tags")

    def is_ancestor(self, older, newer):
        history = [A, B, C, D]
        return older in history and newer in history and history.index(older) <= history.index(newer)

    def desktop_build_script(self, sha):
        return (Path(__file__).resolve().parents[2] / "scripts/build-desktop.sh").read_text(encoding="utf-8")

    def source_version(self, sha):
        return "3.0.0"

    def manifest(self, release):
        return copy.deepcopy(self.manifests[release["id"]])

    def checksum_bytes(self, asset):
        return self.contents[asset["id"]]

    def download(self, asset, target):
        self.downloaded.append(asset["name"])
        target.write_bytes(self.contents[asset["id"]])

    def publish(self, release):
        self.events.append("publish")
        self.published.append(copy.deepcopy(release))
        return {**release, "draft": False, "published_at": "2026-12-13T03:00:00Z"}

    @property
    def inspected(self):
        asset = next(asset for asset in self.item["assets"] if asset["name"] == FINALIZE.MANIFEST)
        return digest(self.contents[asset["id"]])


class FinalizeTests(unittest.TestCase):
    def finish(self, repository, **kwargs):
        return FINALIZE.finalize(repository, repository.item["tag_name"], repository.inspected,
                                 main_sha=D, publish=True, verify=kwargs.pop("verify", mock.Mock()), **kwargs)

    def test_partial_nightly_and_full_stable_publish_exact_existing_draft(self):
        for channel in ("nightly", "stable"):
            with self.subTest(channel=channel):
                repository = Repository(channel=channel)
                before = copy.deepcopy(repository.item)
                verify = mock.Mock()
                self.assertEqual(self.finish(repository, verify=verify), repository.candidate)
                self.assertEqual(repository.published, [before])
                self.assertEqual(repository.item, before)
                self.assertEqual(set(repository.downloaded), {asset["name"] for asset in before["assets"]})
                self.assertEqual(verify.call_count, len(before["assets"]))

    def test_legacy_mac_drafts_keep_both_archives_and_verify_every_asset(self):
        for channel in ("nightly", "stable"):
            with self.subTest(channel=channel):
                repository = Repository(channel=channel, legacy_mac=True)
                before = copy.deepcopy(repository.item)
                verify = mock.Mock()
                self.finish(repository, verify=verify)
                self.assertEqual(repository.published, [before])
                self.assertEqual(verify.call_count, len(before["assets"]))
                for arch in ("arm64", "x64"):
                    self.assertTrue(any(name.endswith(f"-macos-{arch}.zip") for name in repository.downloaded))

    def test_mismatched_mac_contract_cannot_publish(self):
        for legacy, declaration in ((True, ["arm64"]), (False, ["x64"]), (False, [])):
            with self.subTest(legacy=legacy, declaration=declaration):
                repo = Repository(legacy_mac=legacy, manifest_updates={"macos_architectures": declaration})
                with self.assertRaisesRegex(ValueError, "architectures|cover exactly"):
                    self.finish(repo)
                self.assertFalse(repo.published)

    def test_stable_rechecks_history_and_signer_with_one_verified_manifest_download(self):
        repository = Repository(channel="stable")
        history = CHANNEL.GitHubRepository(repository.repository)
        repository.manifest = history.manifest
        repository.releases = mock.Mock(wraps=repository.releases)
        source = repository.data[1]
        asset = next(item for item in source["assets"] if item["name"] == FINALIZE.MANIFEST)
        with mock.patch.object(CHANNEL.subprocess, "check_output",
                               return_value=repository.contents[asset["id"]]) as fetch:
            self.finish(repository)
        self.assertEqual(repository.releases.call_count, 3)
        fetch.assert_called_once()

    def test_intervening_lower_stable_requires_new_notes_and_draft(self):
        repository = Repository(channel="stable")
        before = copy.deepcopy(repository.item)

        def advance(*_):
            if len(repository.data) == 2:
                repository.add_published(channel="stable", base="2.9.9", build=150, identifier=9)

        with self.assertRaisesRegex(ValueError, "baseline changed.*fresh draft"):
            self.finish(repository, verify=advance)
        self.assertEqual(repository.published, [])
        self.assertEqual(repository.item, before)

    def test_matching_stable_baseline_preserves_inspected_notes(self):
        repository = Repository(channel="stable", manifest_updates={"previous_tag": "v2.9.9", "previous_commit": B})
        repository.add_published(channel="stable", base="2.9.9", build=150, identifier=9)
        self.finish(repository)
        self.assertEqual(repository.published[0]["body"], "Reviewed changes and contributors")

    def test_stable_baseline_retargeted_to_another_ancestor_during_verification(self):
        repository = Repository(channel="stable", manifest_updates={"previous_tag": "v2.9.9", "previous_commit": B})
        repository.add_published(channel="stable", base="2.9.9", build=150, identifier=9)

        def retarget(*_):
            repository.tags["v2.9.9"] = A

        with self.assertRaisesRegex(ValueError, "baseline changed.*fresh draft"):
            self.finish(repository, verify=retarget)
        self.assertEqual(repository.published, [])

    def test_stable_draft_without_a_source_identity_requires_a_fresh_build(self):
        repository = Repository(channel="stable", manifest_updates={"source_nightly_identity": {}})
        with self.assertRaisesRegex(ValueError, "fresh build"):
            self.finish(repository)
        self.assertEqual(repository.downloaded, [FINALIZE.MANIFEST])
        self.assertEqual(repository.published, [])

    def test_check_only_does_not_publish(self):
        repository = Repository()
        FINALIZE.finalize(repository, repository.item["tag_name"], repository.inspected,
                          main_sha=D, verify=mock.Mock())
        self.assertEqual(repository.published, [])

    def test_nightly_tag_alone_reserves_its_build_across_platforms(self):
        for build in (101, 1001):
            repository = Repository(platforms=["macos"])
            prior = repository.add_published(platforms=["windows"], build=build, identifier=8)
            prior["assets"] = [asset for asset in prior["assets"] if asset["name"] != CHANNEL.MANIFEST]
            with self.subTest(build=build):
                if build > repository.candidate["build"]:
                    with self.assertRaisesRegex(ValueError, "newer release build"):
                        self.finish(repository)
                    self.assertEqual(repository.published, [])
                else:
                    self.finish(repository)
                    self.assertEqual(repository.published, [repository.item])

    def test_wrong_inspected_digest_stops_before_package_download_or_publish(self):
        repository = Repository()
        with self.assertRaisesRegex(ValueError, "maintainer inspected"):
            FINALIZE.finalize(repository, repository.item["tag_name"], "0" * 64,
                              main_sha=D, publish=True, verify=mock.Mock())
        self.assertEqual(repository.downloaded, [FINALIZE.MANIFEST])
        self.assertEqual(repository.published, [])

    def test_missing_extra_duplicate_and_incomplete_assets_are_rejected(self):
        for mode in ("missing", "extra", "duplicate", "uploading", "unhashed"):
            repository = Repository()
            if mode == "missing":
                repository.item["assets"].pop(0)
            elif mode == "extra":
                repository.item["assets"].append({**repository.item["assets"][0], "id": 999, "name": "extra.zip"})
            elif mode == "duplicate":
                repository.item["assets"].append(copy.deepcopy(repository.item["assets"][0]))
            elif mode == "uploading":
                repository.item["assets"][0]["state"] = "starter"
            else:
                repository.item["assets"][0].pop("digest")
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.finish(repository)
            self.assertEqual(repository.published, [])

    def test_changed_package_bytes_and_checksums_are_rejected(self):
        for name in (None, FINALIZE.CHECKSUMS):
            repository = Repository()
            asset = next((asset for asset in repository.item["assets"] if asset["name"] == name),
                         repository.item["assets"][0])
            if name == FINALIZE.CHECKSUMS:
                checksums = repository.contents[asset["id"]]
                repository.contents[asset["id"]] = b"0" * 64 + checksums[64:]
                asset["digest"] = "sha256:" + digest(repository.contents[asset["id"]])
                error = "Checksums differ from the inspected manifest"
            else:
                repository.contents[asset["id"]] = b"x" * asset["size"]
                error = "GitHub asset digest differs"
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, error):
                self.finish(repository)
            self.assertEqual(repository.published, [])

    def test_missing_attestation_and_download_error_never_publish(self):
        for mode in ("attestation", "download"):
            repository = Repository()
            verifier = mock.Mock(side_effect=ValueError("missing attestation")) if mode == "attestation" else mock.Mock()
            if mode == "download":
                repository.download = mock.Mock(side_effect=ValueError("GitHub unavailable"))
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.finish(repository, verify=verifier)
            self.assertEqual(repository.published, [])

    def test_published_wrong_channel_or_moved_tag_is_rejected(self):
        for mode in ("published", "channel", "tag"):
            repository = Repository()
            if mode == "published":
                repository.item.update(draft=False, published_at="2026-12-13T03:00:00Z")
            elif mode == "channel":
                repository.item["prerelease"] = False
            else:
                repository.tags[repository.item["tag_name"]] = C
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.finish(repository)
            self.assertEqual(repository.published, [])

    def test_source_version_and_reviewed_main_ancestry_are_required(self):
        for update in ({"source_version": "9.0.0"}, {"workflow_commit": "e" * 40}):
            repository = Repository(manifest_updates=update)
            with self.subTest(update=update), self.assertRaises(ValueError):
                self.finish(repository)
            self.assertEqual(repository.published, [])
        repository = Repository()
        with self.assertRaisesRegex(ValueError, "current reviewed main history"):
            FINALIZE.finalize(repository, repository.item["tag_name"], repository.inspected,
                              main_sha=B, publish=True, verify=mock.Mock())

    def test_notes_must_match_inspected_manifest_before_verification_starts(self):
        for body in ("Edited before dispatch", "", None, "Reviewed changes and contributors\n"):
            repository = Repository()
            repository.item["body"] = body
            with self.subTest(body=body), self.assertRaisesRegex(ValueError, "Release notes"):
                self.finish(repository)
            self.assertEqual(repository.downloaded, [FINALIZE.MANIFEST])
            self.assertEqual(repository.published, [])
        repository = Repository(manifest_updates={"release_notes_sha256": None})
        with self.assertRaisesRegex(ValueError, "Release notes differ"):
            self.finish(repository)
        self.assertEqual(repository.published, [])

    def test_draft_or_tag_changed_during_verification_is_rejected(self):
        for mode in ("asset", "notes", "tag"):
            repository = Repository()
            def change(*_):
                if mode == "asset":
                    repository.item["assets"][0]["id"] = 999
                elif mode == "notes":
                    repository.item["body"] = "Changed after inspection began"
                else:
                    repository.tags[repository.item["tag_name"]] = C
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.finish(repository, verify=change)
            self.assertEqual(repository.published, [])

    def test_newer_publication_while_verifying_blocks_stale_draft(self):
        repository = Repository()
        def advance(*_):
            if len(repository.data) == 1:
                repository.add_published(build=303, identifier=9)
        with self.assertRaisesRegex(ValueError, "newer release build"):
            self.finish(repository, verify=advance)
        self.assertEqual(repository.published, [])

    def test_selected_nightly_changed_while_verifying_blocks_stable(self):
        repository = Repository(channel="stable")
        def change(*_):
            source = repository.data[1]
            repository.tags[source["tag_name"]] = C
            repository.manifests[source["id"]]["commit"] = C
        with self.assertRaisesRegex(ValueError, "changed after selection"):
            self.finish(repository, verify=change)
        self.assertEqual(repository.published, [])

    def test_replaced_source_manifest_blocks_stable_draft_after_inspection(self):
        repository = Repository(channel="stable")
        def change(*_):
            assets = repository.data[1]["assets"]
            next(asset for asset in assets if asset["name"] == FINALIZE.MANIFEST)["id"] = 999
        with self.assertRaisesRegex(ValueError, "changed after selection"):
            self.finish(repository, verify=change)
        self.assertEqual(repository.published, [])

    def test_android_history_guard_runs_after_verification_before_publish(self):
        repository = Repository(platforms=["android"])
        events = repository.events
        def verify(*_):
            events.append("verify")
        def signer(*_):
            events.append("signer")
        with mock.patch.object(FINALIZE, "validate_manifest_signer", side_effect=signer):
            self.finish(repository, verify=verify)
        self.assertEqual(events.count("verify"), len(repository.item["assets"]))
        self.assertLess(max(i for i, event in enumerate(events) if event == "verify"), events.index("signer"))
        self.assertLess(events.index("signer"), events.index("publish"))
        repository = Repository(platforms=["android"])
        with mock.patch.object(FINALIZE, "validate_manifest_signer", side_effect=ValueError("wrong key")):
            with self.assertRaisesRegex(ValueError, "wrong key"):
                self.finish(repository)
        self.assertEqual(repository.published, [])

    def test_ordinary_release_still_rejects_an_existing_tag(self):
        repository = Repository()
        with self.assertRaisesRegex(ValueError, "already exists"):
            CHANNEL.validate_publication(repository, repository.candidate)


class AttestationAndAPITests(unittest.TestCase):
    def test_both_predicates_are_bound_to_original_main_workflow_and_manifest(self):
        repository = Repository()
        def response(args, **_):
            predicate = args[args.index("--predicate-type") + 1]
            statement = {"predicateType": predicate, "subject": [{"digest": {"sha256": "f" * 64}}],
                         "predicate": repository.candidate if predicate == FINALIZE.PREDICATE else {}}
            return subprocess.CompletedProcess(args, 0, json.dumps([{"verificationResult": {"statement": statement}}]))
        with mock.patch.object(FINALIZE.subprocess, "run", side_effect=response) as run:
            FINALIZE.verify_attestations(repository, Path("passive.zip"), repository.candidate, "f" * 64)
        self.assertCountEqual(
            [call.args[0][call.args[0].index("--predicate-type") + 1] for call in run.call_args_list],
            [FINALIZE.PROVENANCE, FINALIZE.PREDICATE],
        )
        for call in run.call_args_list:
            args = call.args[0]
            for flag, value in (("--signer-workflow", "owner/repo/.github/workflows/release.yml"),
                                ("--signer-digest", C), ("--source-digest", C),
                                ("--source-ref", "refs/heads/main"), ("--repo", "owner/repo")):
                self.assertEqual(args[args.index(flag) + 1], value)
            self.assertIn("--deny-self-hosted-runners", args)
            self.assertNotIn("--bundle", args)

    def test_invalid_or_unrelated_verified_statement_is_rejected(self):
        repository = Repository()
        for output in ("[]", json.dumps([{"verificationResult": {"statement": {
                "predicateType": FINALIZE.PROVENANCE, "subject": [{"digest": {"sha256": "0" * 64}}]}}}])):
            with self.subTest(output=output), mock.patch.object(FINALIZE.subprocess, "run", return_value=
                    subprocess.CompletedProcess([], 0, output)):
                with self.assertRaises(ValueError):
                    FINALIZE.verify_attestations(repository, Path("passive.zip"), repository.candidate, "f" * 64)

    def test_custom_predicate_must_equal_entire_inspected_manifest(self):
        repository = Repository()
        def response(args, **_):
            predicate = args[args.index("--predicate-type") + 1]
            statement = {"predicateType": predicate, "subject": [{"digest": {"sha256": "f" * 64}}],
                         "predicate": {**repository.candidate, "commit": A}}
            return subprocess.CompletedProcess(args, 0, json.dumps([{"verificationResult": {"statement": statement}}]))
        with mock.patch.object(FINALIZE.subprocess, "run", side_effect=response), self.assertRaises(ValueError):
            FINALIZE.verify_attestations(repository, Path("passive.zip"), repository.candidate, "f" * 64)

    def test_publish_only_patches_existing_release_visibility_and_channel(self):
        repository = FINALIZE.FinalizationRepository("owner/repo")
        for channel in ("nightly", "stable"):
            release, _, _ = release_fixture(channel=channel)
            with mock.patch.object(FINALIZE.subprocess, "run", return_value=
                    subprocess.CompletedProcess([], 0, json.dumps({**release, "draft": False}))) as run:
                repository.publish(release)
            args, kwargs = run.call_args
            self.assertEqual(args[0], ["gh", "api", "--method", "PATCH", "repos/owner/repo/releases/7", "--input", "-"])
            self.assertEqual(json.loads(kwargs["input"]), {"draft": False, "prerelease": channel == "nightly",
                                                           "make_latest": "false" if channel == "nightly" else "true"})

    def test_publish_timeout_reports_unknown_status_and_release_id_without_retry(self):
        repository = FINALIZE.FinalizationRepository("owner/repo")
        release, _, _ = release_fixture(identifier=12345)
        with mock.patch.object(FINALIZE.subprocess, "run", side_effect=subprocess.TimeoutExpired("gh", 120)) as run:
            with self.assertRaisesRegex(ValueError, "Publication status is unknown.*Inspect release ID 12345 before retrying"):
                repository.publish(release)
        run.assert_called_once()
        self.assertIn("PATCH", run.call_args.args[0])

    def test_cli_publication_refuses_non_main_and_non_manual_context(self):
        for event, ref in (("workflow_dispatch", "refs/heads/feature"), ("pull_request", "refs/heads/main")):
            arguments = ["finalize_release.py", "--tag", "v3.0.0", "--manifest-sha256", "0" * 64,
                         "--main-sha", D, "--publish"]
            with self.subTest(event=event, ref=ref), mock.patch.object(sys, "argv", arguments), \
                    mock.patch.dict(FINALIZE.os.environ, {"GITHUB_EVENT_NAME": event, "GITHUB_REF": ref, "GITHUB_SHA": D}), \
                    mock.patch.object(FINALIZE, "finalize") as finalize, self.assertRaises(ValueError):
                FINALIZE.main()
            finalize.assert_not_called()

    def test_duplicate_json_and_checksum_entries_fail_closed(self):
        with self.assertRaisesRegex(ValueError, "Duplicate JSON"):
            FINALIZE.parse_json('{"build": 1, "build": 2}')
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "SHA256SUMS"
            path.write_text(("0" * 64 + "  file.zip\n") * 2, encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duplicate release checksum"):
                FINALIZE.verify_checksums(path.read_bytes(), {"file.zip": "0" * 64})


if __name__ == "__main__":
    unittest.main()
