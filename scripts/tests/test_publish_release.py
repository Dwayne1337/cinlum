"""Offline publication checks using local files and REST-shaped release records."""
import contextlib
import itertools
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import publish_release as publish
import finalize_release
import release
import release_channel as channel
import release_notes as notes
from test_finalize_release import Repository


class PublicationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name) / "dist"
        self.directory.mkdir()
        self.repo = Repository()
        self.write_files()
        self.real_gh = publish.gh
        self.gh = self.enterContext(mock.patch.object(publish, "gh"))
        self.paused = self.enterContext(mock.patch.object(publish, "nightly_paused", return_value=False))

    def write_files(self):
        (self.directory.parent / "release-notes.md").write_bytes(self.repo.item["body"].encode("utf-8"))
        for asset in self.repo.item["assets"]:
            (self.directory / asset["name"]).write_bytes(self.repo.contents[asset["id"]])

    def run_release(self, *, event="workflow_dispatch", public=True):
        publish.create_release(self.repo, self.repo.candidate, self.directory, event=event, publish=public)

    def prepare_notes(self, *, oversized=True, stable=False, authors=None):
        self.repo = Repository(channel="stable" if stable else "nightly", platforms=list(channel.ALL_OS))
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory())) / "dist"
        self.directory.mkdir()
        metadata = {key: value for key, value in self.repo.candidate.items()
                    if key not in {"artifacts", "release_notes_sha256", "android_signing_certificate_sha256"}}
        for asset in self.repo.item["assets"]:
            if asset["name"] not in (channel.MANIFEST, channel.CHECKSUMS):
                (self.directory / asset["name"]).write_bytes(self.repo.contents[asset["id"]])
        identity = {"schema_version": 1, "certificate_sha256": "e" * 64,
                    "apk_sha256": release.digest(next(self.directory.glob("*.apk")))}
        if authors is None:
            authors = [f"author{i % 10}" for i in range(2000 if oversized else 10)]
        changes = "\n".join(f"* 日本語 change {i} by @{author} in https://github.com/owner/repo/pull/{i}"
                            for i, author in enumerate(authors))
        full = notes.render(metadata, self.repo.repository, changes, metadata["source_nightly"]).encode()
        path = self.directory.parent / "release-notes.md"
        path.write_bytes(full)
        with mock.patch.dict(os.environ, GITHUB_REPOSITORY=self.repo.repository):
            manifest = release.finalize(self.directory, metadata, identity, notes=path)
        self.repo.candidate = self.repo.manifests[self.repo.item["id"]] = manifest
        self.repo.item.update(body=path.read_bytes().decode(), assets=[])
        for identifier, file in enumerate(sorted(self.directory.iterdir()), start=500):
            self.repo.contents[identifier] = file.read_bytes()
            self.repo.item["assets"].append({"name": file.name, "id": identifier, "state": "uploaded",
                                             "size": file.stat().st_size, "digest": "sha256:" + release.digest(file)})
        return full

    def test_short_and_oversized_notes_survive_upload_history_and_inspected_publication(self):
        for oversized, stable in itertools.product((False, True), repeat=2):
            with self.subTest(oversized=oversized, stable=stable):
                full = self.prepare_notes(oversized=oversized, stable=stable)
                item, manifest = self.repo.item, self.repo.candidate
                self.assertLessEqual(len(item["body"]), 125_000)
                self.assertIn("@author9", item["body"])
                self.assertIn("cinlum-history-v1", item["body"])
                self.assertEqual(notes.listed_manifest(item), manifest)
                self.assertEqual(len(item["assets"]), 9 if oversized else 8)
                if oversized:
                    self.assertIn("2000 changes from 10 contributors", item["body"])
                    self.assertIn("## Highlights", item["body"])
                    self.assertIn("/commits/" + manifest["commit"], item["body"])
                    self.assertNotIn("change 1999", item["body"])
                    self.assertIn("change 1999", full.decode())
                    self.assertEqual((self.directory / notes.FULL_NOTES).read_bytes(), full)
                    self.assertEqual(manifest["full_release_notes"]["bytes"], len(full))
                else:
                    self.assertTrue(item["body"].startswith(full.decode() + "\n\n<!--"))
                    self.assertNotIn("full_release_notes", manifest)
                self.run_release(public=False)
                self.assertEqual(self.repo.published, [])
                verify = mock.Mock()
                finalize_release.finalize(self.repo, manifest["tag"], self.repo.inspected,
                                          main_sha="d" * 40, publish=True, verify=verify)
                self.assertEqual(self.repo.published, [item])
                self.assertCountEqual([call.args[1].name for call in verify.call_args_list],
                                      [asset["name"] for asset in item["assets"]])
                self.repo.published.clear()
                self.run_release(public=True)
                self.assertEqual(self.repo.published, [item])

    def test_oversized_contributor_list_fits_with_history_and_preserves_full_credits(self):
        authors = [f"author{i:033d}" for i in range(3500)]
        full = self.prepare_notes(authors=authors, stable=True)
        body = self.repo.item["body"]
        self.assertLessEqual(len(body), notes.BODY_LIMIT)
        self.assertIn("3500 changes from 3500 contributors", body)
        self.assertEqual(notes.listed_manifest(self.repo.item), self.repo.candidate)
        inline = body.split("Thank you to ")[1].split(" and others.")[0].split(", ")
        self.assertGreater(len(inline), 6)
        self.assertLess(len(inline), len(authors))
        self.assertEqual(inline, ["@" + name for name in authors[:len(inline)]])
        self.assertLess(notes.BODY_LIMIT - len(body), len(authors[0]) + 3)
        self.assertEqual((self.directory / notes.FULL_NOTES).read_bytes(), full)
        self.assertIn("Thank you to @" + ", @".join(authors) + ".", full.decode())

    def test_pre_tag_checks_reject_oversized_or_edited_body_and_missing_or_changed_companion(self):
        for change in ("over limit", "edited", "missing", "resized", "digest"):
            self.prepare_notes()
            path = self.directory / notes.FULL_NOTES
            if change in ("over limit", "edited"):
                body = "x" * 125_001 if change == "over limit" else "edited notes"
                (self.directory.parent / "release-notes.md").write_bytes(body.encode())
            elif change == "missing":
                path.unlink()
            elif change == "resized":
                path.write_bytes(b"short")
            else:
                path.write_bytes(b"x" * path.stat().st_size)
            error = "125,000-character limit" if change == "over limit" else "release notes|Release notes"
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, error):
                self.run_release()
            self.gh.assert_not_called()
            self.assertEqual(self.repo.published, [])

    def test_companion_identity_is_required_for_scheduling_promotion_and_finalization(self):
        self.prepare_notes()
        item = self.repo.item
        asset = next(asset for asset in item["assets"] if asset["name"] == notes.FULL_NOTES)
        with mock.patch.dict(self.repo.contents, {asset["id"]: b"x" * asset["size"]}), \
                self.assertRaisesRegex(ValueError, "GitHub asset digest differs"):
            finalize_release.finalize(self.repo, item["tag_name"], self.repo.inspected,
                                      main_sha="d" * 40, publish=True, verify=mock.Mock())
        with mock.patch.dict(asset, digest="sha256:" + "0" * 64), \
                self.assertRaisesRegex(ValueError, "Full release notes"):
            self.run_release()
        self.assertEqual(self.gh.call_args.args[:2], ("release", "upload"))
        self.assertEqual(self.repo.published, [])

        item.update(draft=False, published_at="2026-12-13T01:30:00Z")
        self.assertEqual(channel.verify_nightly(item, self.repo, "d" * 40), self.repo.candidate)
        self.assertIn("No new main commits", channel.schedule_skip_reason(
            self.repo, [item], self.repo.candidate["commit"], channel.publication_time(item)))
        candidate = channel.resolve(self.repo, channel="stable", event="workflow_dispatch",
                                    ref="refs/heads/main", sha="d" * 40, build=303,
                                    nightly_tag=item["tag_name"], nightly_manifest_sha256=self.repo.inspected)
        self.assertEqual(candidate["source_nightly_identity"]["assets"][notes.FULL_NOTES]["id"], asset["id"])
        channel.validate_publication(self.repo, candidate)
        with mock.patch.dict(asset, id=990):
            with self.assertRaisesRegex(ValueError, "changed after selection"):
                channel.validate_publication(self.repo, candidate)
        for change in ({"size": 1}, {"digest": "sha256:" + "0" * 64}):
            with self.subTest(change=change), mock.patch.dict(asset, change):
                self.assertIsNone(notes.listed_manifest(item))
                with self.assertRaisesRegex(ValueError, "Full release notes"):
                    channel.verify_nightly(item, self.repo, "d" * 40)
        item["assets"].remove(asset)
        self.assertIsNone(notes.listed_manifest(item))
        with self.assertRaisesRegex(ValueError, "Full release notes"):
            channel.verify_nightly(item, self.repo, "d" * 40)

    def test_new_publication_rejects_retired_mac_inventory_before_tag_creation(self):
        self.repo = Repository(legacy_mac=True)
        self.write_files()
        with self.assertRaisesRegex(ValueError, "current build platforms"):
            self.run_release()
        self.gh.assert_not_called()
        self.assertFalse(self.repo.published)

    def test_exact_upload_required_for_every_file_including_integrity_files(self):
        for asset in self.repo.item["assets"]:
            with self.subTest(name=asset["name"]), mock.patch.dict(asset, {"digest": "sha256:" + "0" * 64}):
                with self.assertRaises(ValueError):
                    self.run_release()
                self.assertEqual(self.repo.published, [])

    def test_missing_extra_duplicate_renamed_incomplete_or_resized_upload_cannot_publish(self):
        for case in ("missing", "duplicate", "renamed", "incomplete", "resized", "unhashed"):
            self.repo = Repository()
            assets = self.repo.item["assets"]
            if case == "missing":
                assets.pop()
            elif case == "duplicate":
                assets.append(dict(assets[0], id=999))
            elif case == "renamed":
                assets[0]["name"] = "other.zip"
            elif case == "incomplete":
                assets[-1]["state"] = "starter"
            elif case == "resized":
                assets[-2]["size"] += 1
            else:
                assets[-1].pop("digest")
            with self.subTest(case=case), self.assertRaises(ValueError):
                self.run_release()
            self.assertEqual(self.repo.published, [])

    def test_matching_local_and_uploaded_extra_file_still_violates_manifest(self):
        assets = self.repo.item["assets"]
        assets.append(dict(assets[0], id=999, name="extra.zip"))
        self.repo.contents[999] = self.repo.contents[assets[0]["id"]]
        self.write_files()
        with self.assertRaisesRegex(ValueError, "Draft asset set differs from its manifest"):
            self.run_release()
        self.assertEqual(self.repo.published, [])

    def test_draft_only_rechecks_snapshot_and_uncached_tag_before_display(self):
        for change, message in (("draft", "Draft changed"), ("tag", "tag differs")):
            self.repo = Repository()
            cached = self.repo.tags.copy()
            self.repo.clear_tag_cache = cached.clear
            self.repo.tag_sha = lambda tag: cached.get(tag, self.repo.tags[tag])

            def final_read(identifier):
                if change == "draft":
                    self.repo.item["body"] = "changed"
                else:
                    self.repo.tags[self.repo.candidate["tag"]] = "d" * 40
                return self.repo.item

            self.repo.release = final_read
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, message):
                self.run_release(public=False)
            self.assertEqual(self.repo.published, [])
            self.assertEqual(self.gh.call_args.args[:2], ("release", "upload"))

    def test_tag_credential_is_scoped_to_the_frozen_ref(self):
        with mock.patch.dict(os.environ, GH_TOKEN="builtin"), mock.patch.object(publish.subprocess, "run") as run:
            self.gh.side_effect = self.real_gh
            publish.create_release(self.repo, self.repo.candidate, self.directory, event="workflow_dispatch",
                                   publish=False, tag_token="tag-only")
            tag, *later = run.call_args_list
            self.assertEqual(tag.kwargs["env"]["GH_TOKEN"], "tag-only")
            self.assertEqual(tag.args[0][-3:], ["ref=refs/tags/" + self.repo.candidate["tag"],
                                                "-f", "sha=" + self.repo.candidate["commit"]])
            self.assertNotIn("tag-only", tag.args[0])
            self.assertTrue(later)
            self.assertTrue(all(call.kwargs["env"] is None for call in later))
            self.assertEqual(os.environ["GH_TOKEN"], "builtin")

    def test_tag_denial_stops_before_draft_creation(self):
        self.gh.side_effect = publish.subprocess.CalledProcessError(1, ["gh", "api"])
        with self.assertRaisesRegex(ValueError, "RELEASE_TAG_TOKEN"):
            self.run_release()
        self.gh.assert_called_once()
        self.assertEqual(self.gh.call_args.kwargs["token"], "")
        self.assertEqual(self.repo.published, [])

    def test_verified_draft_only_publishes_when_requested(self):
        for public in (False, True):
            with self.subTest(public=public):
                self.repo = Repository()
                self.gh.reset_mock()
                self.run_release(public=public)
                creates = [call.args for call in self.gh.call_args_list if call.args[:2] == ("release", "create")]
                self.assertEqual(len(creates), 1)
                self.assertIn("--draft", creates[0])
                self.assertEqual(self.repo.published, [self.repo.item] if public else [])
        self.paused.assert_not_called()

    def test_changed_draft_or_notes_fail_before_publication(self):
        for update in ({"body": "edited"}, {"draft": False}, {"prerelease": False}):
            with self.subTest(update=update), mock.patch.dict(self.repo.item, update), self.assertRaises(ValueError):
                self.run_release()
            self.assertEqual(self.repo.published, [])

    def test_schedule_rechecks_live_hold_before_tag_and_after_upload(self):
        self.paused.return_value = True
        with self.assertRaisesRegex(publish.ScheduledNightlySkipped, "no tag"):
            self.run_release(event="schedule")
        self.gh.assert_not_called()
        self.paused.side_effect = [False, True]
        with self.assertRaisesRegex(publish.ScheduledNightlySkipped, "remains a draft"):
            self.run_release(event="schedule")
        self.assertEqual(self.gh.call_args.args[:2], ("release", "upload"))
        self.assertEqual(self.repo.published, [])

    def test_schedule_stops_if_final_read_fails(self):
        self.paused.side_effect = [False, False, ValueError("unavailable")]
        with self.assertRaisesRegex(ValueError, "unavailable"):
            self.run_release(event="schedule")
        self.assertEqual(self.repo.published, [])

    def test_exact_draft_is_read_again_after_the_post_upload_hold_check(self):
        def change_during_read(*_):
            if self.paused.call_count == 2:
                self.repo.item["assets"][-1]["id"] = 991
            return False

        self.paused.side_effect = change_during_read
        with self.assertRaisesRegex(ValueError, "Draft changed before publication"):
            self.run_release(event="schedule")
        self.assertEqual(self.repo.published, [])

    def test_hold_set_during_final_draft_read_stops_publication(self):
        def read_draft(identifier):
            self.paused.return_value = True
            return self.repo.item

        self.repo.release = read_draft
        with self.assertRaisesRegex(publish.ScheduledNightlySkipped, "remains a draft"):
            self.run_release(event="schedule")
        self.assertEqual(self.repo.published, [])

    def test_only_tag_moves_during_post_upload_pause_read(self):
        tag = self.repo.candidate["tag"]
        cached = self.repo.tags.copy()
        self.repo.clear_tag_cache = cached.clear
        self.repo.tag_sha = lambda name: cached.get(name, self.repo.tags[name])

        def move_tag(*_):
            if self.paused.call_count == 2:
                self.repo.tags[tag] = "d" * 40
            return False

        self.paused.side_effect = move_tag
        with self.assertRaisesRegex(ValueError, "tag differs"):
            self.run_release(event="schedule")
        self.assertEqual(self.repo.published, [])

    def test_schedule_rechecks_draft_then_uncached_tag_then_hold_before_patch(self):
        self.repo = Repository(platforms=["android"])
        self.directory = self.directory.parent / "android"
        self.directory.mkdir()
        self.write_files()
        calls = mock.Mock()
        calls.attach_mock(self.gh, "gh")
        calls.attach_mock(self.paused, "hold")
        for method in ("draft", "releases", "release", "clear_tag_cache", "tag_sha", "publish"):
            wrapped = mock.Mock(wraps=getattr(self.repo, method))
            setattr(self.repo, method, wrapped)
            calls.attach_mock(wrapped, method)

        self.run_release(event="schedule")
        self.assertEqual([call[0] for call in calls.mock_calls], [
            "hold", "gh", "gh", "gh", "draft", "hold",
            "releases", "release", "clear_tag_cache", "tag_sha", "hold", "publish",
        ])
        self.repo.tag_sha.assert_called_once_with(self.repo.candidate["tag"])

    def test_android_history_is_rechecked_after_upload(self):
        for release_channel, changed in itertools.product(("nightly", "stable"), (False, True)):
            with self.subTest(channel=release_channel, changed=changed):
                self.repo = Repository(channel=release_channel, platforms=list(channel.ALL_OS))
                self.directory = Path(self.enterContext(tempfile.TemporaryDirectory())) / "dist"
                self.directory.mkdir()
                self.write_files()
                self.repo.add_published(platforms=["android"], build=99, identifier=9)
                publish.validate_manifest_signer(self.repo, self.repo.candidate)

                def upload(*args, **kwargs):
                    if args[:2] == ("release", "upload") and changed:
                        self.repo.add_published(platforms=["android"], build=100, identifier=10,
                                                manifest_updates={"android_signing_certificate_sha256": "f" * 64})

                self.gh.side_effect = upload
                if changed:
                    with self.assertRaisesRegex(ValueError, "APK signer differs"):
                        self.run_release()
                    self.assertEqual(self.repo.published, [])
                else:
                    self.run_release()
                    self.assertEqual(self.repo.published, [self.repo.item])

    def test_hold_observed_after_tag_lookup_leaves_draft_unpublished(self):
        def read_tag(name):
            self.paused.return_value = True
            return self.repo.tags[name]

        self.repo.tag_sha = read_tag
        with self.assertRaisesRegex(publish.ScheduledNightlySkipped, "remains a draft"):
            self.run_release(event="schedule")
        self.assertEqual(self.repo.published, [])

    def test_changes_after_final_hold_is_sampled_are_outside_the_verified_reads(self):
        # The variables response can already be in transit when another writer
        # changes state. The PATCH is separate and carries no tag or hold check.
        for change in ("tag", "draft", "hold"):
            with self.subTest(change=change):
                self.repo = Repository()
                self.paused.reset_mock()
                held = False
                tag = self.repo.candidate["tag"]

                def read_hold(*_):
                    nonlocal held
                    sampled = held
                    if self.paused.call_count == 3:
                        if change == "tag":
                            self.repo.tags[tag] = "d" * 40
                        elif change == "draft":
                            self.repo.item["body"] = "edited during final hold read"
                        else:
                            held = True
                    return sampled

                self.paused.side_effect = read_hold
                self.run_release(event="schedule")
                self.assertEqual(self.paused.call_count, 3)
                self.assertEqual(len(self.repo.published), 1)
                self.assertEqual(self.repo.published[0]["id"], self.repo.item["id"])

    def test_stable_rechecks_tested_nightly_after_upload(self):
        self.directory = self.directory / "stable"
        self.directory.mkdir()
        for public, changed in itertools.product((False, True), ("tag", "asset", "manifest", "unpublished", None)):
            self.repo = Repository(channel="stable")
            self.write_files()
            source = self.repo.data[1]
            tag = source["tag_name"]
            cached = self.repo.tags.copy()
            self.repo.clear_tag_cache = cached.clear
            self.repo.tag_sha = lambda name: cached.get(name, self.repo.tags[name])

            def upload(*args, **kwargs):
                if args[:2] != ("release", "upload"):
                    return
                if changed == "tag":
                    self.repo.tags[tag] = "a" * 40
                elif changed == "asset":
                    source["assets"][0]["id"] += 1_000
                elif changed == "manifest":
                    source["assets"][-2]["digest"] = "sha256:" + "0" * 64
                elif changed == "unpublished":
                    source["draft"] = True

            self.gh.side_effect = upload
            with self.subTest(changed=changed, public=public):
                if changed:
                    with self.assertRaises(ValueError):
                        self.run_release(public=public)
                    self.assertEqual(self.repo.published, [])
                else:
                    self.run_release(public=public)
                    self.assertEqual(self.repo.published, [self.repo.item] if public else [])

    def test_stable_rechecks_baseline_commit_after_upload(self):
        self.directory = self.directory / "stable"
        self.directory.mkdir()
        baseline = {"previous_tag": "v2.9.9", "previous_commit": "b" * 40}
        self.repo = Repository(channel="stable", manifest_updates=baseline)
        self.repo.add_published(channel="stable", base="2.9.9", build=99, identifier=9)
        self.write_files()

        def upload(*args, **kwargs):
            if args[:2] == ("release", "upload"):
                self.repo.tags[baseline["previous_tag"]] = "a" * 40

        self.gh.side_effect = upload
        with self.assertRaisesRegex(ValueError, "baseline changed"):
            self.run_release()
        self.assertEqual(self.repo.published, [])

    def test_confirmed_publication_needs_no_display_request_and_patch_failure_propagates(self):
        def no_view(*args, **kwargs):
            if args[:2] == ("release", "view"):
                raise AssertionError("Unexpected display request")

        self.gh.side_effect = no_view
        with mock.patch("builtins.print") as report:
            self.run_release()
        report.assert_called_once_with(f"Published {self.repo.candidate['tag']} (release 7)")
        self.repo.publish = mock.Mock(side_effect=ValueError("PATCH failed"))
        with self.assertRaisesRegex(ValueError, "PATCH failed"):
            self.run_release()
        self.repo.publish.assert_called_once()

    def test_unexpected_publication_result_is_reported_without_retry(self):
        for update in ({"id": 99}, {"tag_name": "v1.0.0"}, {"draft": True}, {"prerelease": False}):
            self.repo.publish = mock.Mock(return_value={**self.repo.item, "draft": False, **update})
            with self.subTest(update=update), self.assertRaisesRegex(ValueError, "Unexpected publication response"):
                self.run_release()
            self.repo.publish.assert_called_once_with(self.repo.item)

    def test_unpaused_schedule_publishes(self):
        self.run_release(event="schedule")
        self.assertEqual(self.paused.call_count, 3)
        self.assertEqual(self.repo.published, [self.repo.item])

    def test_workflow_entry_checks_frozen_source_and_signer_before_writing(self):
        for channel in ("stable", "nightly"):
            self.repo = Repository(channel=channel, platforms=["macos", "windows", "linux", "android"])
            manifest = self.repo.candidate
            self.repo.data.remove(self.repo.item)
            del self.repo.tags[manifest["tag"]]
            self.repo.draft = mock.Mock(return_value=self.repo.item)
            self.repo.release = mock.Mock(return_value=self.repo.item)
            env = {"GITHUB_EVENT_NAME": "schedule" if channel == "nightly" else "workflow_dispatch",
                   "GITHUB_REF": "refs/heads/main", "GITHUB_REPOSITORY": self.repo.repository,
                   "GITHUB_SHA": manifest["workflow_commit"], "RELEASE_SHA": manifest["commit"],
                   "RELEASE_CHANNEL": channel, "RELEASE_TAG": manifest["tag"], "PUBLISH_RELEASE": "true"}
            with self.subTest(channel=channel), tempfile.TemporaryDirectory() as root, contextlib.chdir(root), \
                    mock.patch.dict(os.environ, env, clear=True), \
                    mock.patch.object(publish, "FinalizationRepository", return_value=self.repo), \
                    mock.patch.object(publish.subprocess, "check_output", return_value=manifest["commit"]) as head:
                self.directory = Path("dist")
                self.directory.mkdir()
                self.write_files()
                candidate = {key: value for key, value in manifest.items()
                             if key not in {"artifacts", "release_notes_sha256", "android_signing_certificate_sha256"}}
                Path("release-version.json").write_text(json.dumps(candidate), encoding="utf-8")
                self.gh.reset_mock()
                head.return_value = "d" * 40
                with mock.patch.object(publish, "validate_manifest_signer") as signer, \
                        self.assertRaisesRegex(ValueError, "Publication metadata differs"):
                    publish.main()
                head.assert_called_once_with(["git", "rev-parse", "HEAD"], text=True)
                signer.assert_not_called()
                self.gh.assert_not_called()
                head.return_value = manifest["commit"]
                with mock.patch.object(publish, "validate_manifest_signer", side_effect=ValueError("signer")), \
                        self.assertRaisesRegex(ValueError, "signer"):
                    publish.main()
                self.gh.assert_not_called()
                def create_tag(*args, **kwargs):
                    if args[0] == "api":
                        self.repo.tags[manifest["tag"]] = manifest["commit"]

                self.gh.side_effect = create_tag
                publish.main()
                self.assertEqual(self.repo.published, [self.repo.item])


class LivePauseTests(unittest.TestCase):
    def read(self, pages, code=0):
        response = mock.Mock(returncode=code, stdout=json.dumps(pages))
        with mock.patch.object(publish.subprocess, "run", return_value=response) as run:
            result = publish.nightly_paused("owner/repo", "fixture")
            self.assertIn("--paginate", run.call_args.args[0])
            self.assertIn("repos/owner/repo/actions/variables?", run.call_args.args[0][-1])
            return result

    def test_current_repository_variable_across_pages_and_removal(self):
        first = {"total_count": 2, "variables": [{"name": "OTHER", "value": "true"}]}
        for value, expected in (("TrUe", True), ("false", False)):
            last = {"total_count": 2, "variables": [{"name": "PAUSE_NIGHTLY", "value": value}]}
            self.assertIs(self.read([first, last]), expected)
        self.assertFalse(self.read([{"total_count": 0, "variables": []}]))

    def test_read_failure_is_distinct_from_absence(self):
        with self.assertRaises(ValueError):
            publish.nightly_paused("owner/repo", "")
        for pages, code in (([], 1), ([], 0), ([{"total_count": 1, "variables": []}], 0),
                            ([{"total_count": 1, "variables": [{"name": "PAUSE_NIGHTLY", "value": "unknown"}]}], 0)):
            with self.subTest(pages=pages, code=code), self.assertRaises(ValueError):
                self.read(pages, code)


if __name__ == "__main__":
    unittest.main()
