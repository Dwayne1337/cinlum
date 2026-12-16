"""Release changelogs must describe the selected source and correct channel."""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
spec = importlib.util.spec_from_file_location("release_notes", ROOT / "scripts/release_notes.py")
notes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(notes)

REPO = "example/cinlum"
SHA = "a" * 40
OLD = "b" * 40
FUTURE = "c" * 40
STABLE = {"channel": "stable", "version": "3.0.0", "tag": "v3.0.0", "commit": SHA, "build": 101}
BASELINED = dict(STABLE, previous_tag="v2.9.0", previous_commit=OLD)
TAG_REF = {"object": {"type": "commit", "sha": OLD}}
NIGHTLY = dict(STABLE, channel="nightly", version="3.0.0-nightly.20261212.101", tag="v3.0.0-nightly.20261212.101")


def history(*args):
    if args == ("rev-parse", "--is-shallow-repository"):
        return "false"
    if args == ("rev-list", SHA):
        return SHA + "\n" + OLD
    raise AssertionError(args)


def pull(number, sha=SHA, *, labels=(), login="alice", merged=True):
    return {"number": number, "title": f"Change {number}", "merge_commit_sha": sha,
            "merged_at": "2026-12-12T10:00:00Z" if merged else None,
            "labels": [{"name": label} for label in labels], "user": {"login": login}}


class ReleaseNotesTests(unittest.TestCase):
    def test_api_receives_exact_source_and_explicit_same_channel_baseline(self):
        body = "## What's Changed\n\n* Playback fix by @alice in https://github.com/example/cinlum/pull/42\n\n## New Contributors\n\n* @alice made their first contribution in https://github.com/example/cinlum/pull/42"
        api = mock.Mock(side_effect=[TAG_REF, {"body": body}, TAG_REF])
        result = notes.changelog(BASELINED, REPO, "v2.9.0", api=api)
        self.assertIn(body, result)
        self.assertIn("/compare/v2.9.0...v3.0.0", result)
        api.assert_any_call("repos/example/cinlum/releases/generate-notes", {
            "tag_name": "v3.0.0", "target_commitish": SHA,
            "previous_tag_name": "v2.9.0", "configuration_file_path": ".github/release.yml",
        })

    def test_stable_notes_require_the_frozen_commit_before_and_after_generation(self):
        moved = {"object": {"type": "commit", "sha": SHA}}
        for responses in ([moved], [TAG_REF, {"body": "changes"}, moved]):
            api = mock.Mock(side_effect=responses)
            with self.subTest(responses=responses), self.assertRaisesRegex(ValueError, "baseline changed"):
                notes.changelog(BASELINED, REPO, "v2.9.0", api=api)
            self.assertEqual(api.call_count, len(responses))
        for previous in ("", "v2.8.0"):
            with self.assertRaisesRegex(ValueError, "selected baseline"):
                notes.validate(BASELINED, REPO, previous, NIGHTLY["tag"])
        with self.assertRaisesRegex(ValueError, "selected baseline"):
            notes.validate(dict(STABLE, previous_tag="v2.9.0"), REPO, "v2.9.0", NIGHTLY["tag"])

    def test_first_stable_enumerates_selected_history_instead_of_auto_selecting_nightly(self):
        api = mock.Mock(return_value=[
            pull(1, OLD, labels=["feature"]), pull(2, labels=["bug"], login="bob"),
            pull(3, FUTURE), pull(4, merged=False), pull(5, labels=["skip-changelog"]),
        ])
        body = notes.changelog(STABLE, REPO, "", api=api, run_git=history)
        self.assertIn("### Features", body)
        self.assertIn("### Fixes", body)
        self.assertIn("Change 1 by @alice", body)
        self.assertIn("Change 2 by @bob", body)
        for absent in ("Change 3", "Change 4", "Change 5", "nightly"):
            self.assertNotIn(absent, body)
        self.assertIn("## New Contributors", body)
        self.assertIn("/commits/" + SHA, body)
        self.assertNotIn("generate-notes", api.call_args.args[0])

    def test_first_release_rejects_shallow_or_incomplete_ancestry(self):
        api = mock.Mock()
        with self.assertRaisesRegex(ValueError, "complete checkout"):
            notes.first_release_body(REPO, SHA, api=api, run_git=lambda *args: "true")
        with self.assertRaisesRegex(ValueError, "missing from local history"):
            notes.first_release_body(REPO, SHA, api=api, run_git=lambda *args: "false" if args[0] == "rev-parse" else OLD)
        api.assert_not_called()

    def test_first_release_can_credit_direct_commits_without_merged_prs(self):
        commits = [{"sha": SHA, "commit": {"message": "Native playback\n\nDetails", "author": {"name": "Alice"}}, "author": {"login": "alice"}}]
        api = mock.Mock(side_effect=[[], commits])
        body = notes.first_release_body(REPO, SHA, api=api, run_git=history)
        self.assertIn("Native playback by @alice", body)
        self.assertIn("/commit/" + SHA, body)
        self.assertNotIn("Details", body)

    def test_empty_commit_subject_preserves_author_and_link(self):
        for message in ("", "  ", "\n\nDetails"):
            commit = {"sha": SHA, "commit": {"message": message, "author": {"name": "Alice"}},
                      "author": {"login": "alice"}}
            with self.subTest(message=message):
                body = notes.first_release_body(REPO, SHA, api=mock.Mock(side_effect=[[], [commit]]), run_git=history)
                self.assertIn(f"* Untitled commit by @alice in https://github.com/{REPO}/commit/{SHA}", body)
                self.assertIn("Thank you to @alice.", notes.render(STABLE, REPO, body))

    def test_git_names_count_towards_highlights_without_inventing_logins_or_totals(self):
        commits = [{"sha": f"{i:040x}", "commit": {"message": f"Fix {i}", "author": {"name": "Git Name @other"}},
                    "author": {"login": login}} for i, login in enumerate(
                        [None, "bad--login", "bad-", "a" * 40, "invalid name"] + ["alice"] * 4)]
        commits[0]["sha"] = SHA
        ancestry = "\n".join(commit["sha"] for commit in commits)
        body = notes.first_release_body(REPO, SHA, api=mock.Mock(side_effect=[[], commits]),
                                        run_git=mock.Mock(side_effect=["false", ancestry]))
        rendered = notes.render(STABLE, REPO, body)
        self.assertEqual(rendered.splitlines()[0], "**Cinlum 3.0.0** · 9 changes")
        self.assertIn("Fix 4 by Git Name &#64;other", rendered.split("<details>")[0])
        self.assertIn("Thank you to @alice.", rendered)
        self.assertNotIn("@other", rendered)
        self.assertNotIn("@bad", rendered)

    def test_skip_changelog_does_not_reappear_as_direct_commits(self):
        api = mock.Mock(return_value=[pull(1, labels=["skip-changelog"])])
        body = notes.first_release_body(REPO, SHA, api=api, run_git=history)
        self.assertNotIn("Change 1", body)
        self.assertIn("excluded", body)
        self.assertEqual(api.call_count, 1)

    def test_first_release_credits_once_and_escapes_titles(self):
        first = pull(1)
        first["title"] = "Fix <details>\nwith *markup* and ~~experimental~~ ~literal~"
        api = mock.Mock(return_value=[first, pull(2), first])
        body = notes.first_release_body(REPO, SHA, api=api, run_git=history)
        self.assertEqual(body.count("made their first contribution"), 1)
        self.assertEqual(body.count("Fix &lt;details&gt; with \\*markup\\*"), 1)
        self.assertEqual(body.count(r"\~\~experimental\~\~ \~literal\~"), 1)

    def test_missing_or_invalid_pr_author_keeps_change_without_a_mention(self):
        missing = pull(1)
        del missing["user"]
        pulls = [missing, dict(pull(2), user=None), pull(3, login=None), pull(4, login="invalid name")]
        body = notes.first_release_body(REPO, SHA, api=mock.Mock(return_value=pulls), run_git=history)
        for number in range(1, 5):
            self.assertIn(f"Change {number} (author unavailable) in https://github.com/{REPO}/pull/{number}", body)
        self.assertNotIn("New Contributors", body)
        self.assertNotIn("No pull requests", body)
        self.assertNotIn("@", body)
        mixed = notes.first_release_body(REPO, SHA, api=mock.Mock(return_value=pulls + [pull(5)]), run_git=history)
        rendered = notes.render(STABLE, REPO, mixed)
        self.assertIn("5 changes", rendered)
        self.assertIn("Thank you to @alice.", rendered)
        self.assertIn("@alice made their first contribution", rendered)

    def test_new_contributor_uses_first_merged_pr_not_lowest_number(self):
        long_lived = pull(1)
        long_lived["merged_at"] = "2026-12-12T12:00:00Z"
        earlier_merge = pull(2, OLD)
        earlier_merge["merged_at"] = "2026-12-12T10:00:00Z"
        body = notes.first_release_body(REPO, SHA, api=mock.Mock(return_value=[long_lived, earlier_merge]), run_git=history)
        newcomers = body.split("## New Contributors", 1)[1]
        self.assertIn("@alice made their first contribution in https://github.com/example/cinlum/pull/2", newcomers)
        self.assertNotIn("/pull/1", newcomers)

    def test_render_preserves_attribution_and_new_contributors(self):
        body = "## What's Changed\n\n* Playback by @alice in https://github.com/example/cinlum/pull/1\n* Build by @dependabot[bot] in https://github.com/example/cinlum/pull/2\n\n## New Contributors\n\n* @alice made their first contribution in https://github.com/example/cinlum/pull/1"
        rendered = notes.render(STABLE, REPO, body, NIGHTLY["tag"])
        self.assertIn("1 change from 1 contributor", rendered)
        self.assertIn("Thank you to @alice.", rendered)
        self.assertIn("@alice made their first contribution", rendered)
        self.assertNotIn("dependabot", rendered)
        self.assertNotIn("/pull/2", rendered)
        self.assertIn("Promoted from tested nightly", rendered)
        self.assertIn("/releases/tag/" + NIGHTLY["tag"], rendered)
        self.assertIn("/blob/" + SHA + "/CREDITS.md", rendered)
        self.assertIn("<summary>Downloads and build details</summary>", rendered)

    def test_first_release_excludes_dependabot_before_grouping_and_counting(self):
        pulls = [pull(n, login="dependabot[bot]", labels=["dependencies"]) for n in range(7, 14)]
        pulls += [dict(pull(14, labels=["dependencies"]), title="Bump runtime manually"),
                  pull(15, login="dependabot-helper"), pull(16, login="other[bot]")]
        body = notes.first_release_body(REPO, SHA, api=mock.Mock(return_value=pulls), run_git=history)
        result = notes.render(NIGHTLY, REPO, body)
        self.assertIn("3 changes from 3 contributors", result)
        self.assertIn("### Dependencies", result)
        self.assertIn("Bump runtime manually by @alice", result)
        self.assertIn("Thank you to @alice, @dependabot-helper, @other[bot].", result)
        self.assertNotIn("dependabot[bot]", result)
        for n in range(7, 14):
            self.assertNotIn(f"/pull/{n}\n", result)

    def test_only_excluded_prs_do_not_fall_back_to_commits(self):
        api = mock.Mock(return_value=[pull(1, login="Dependabot"), pull(2, login="dependabot[bot]")])
        body = notes.first_release_body(REPO, SHA, api=api, run_git=history)
        self.assertIn("excluded", body)
        self.assertNotIn("dependabot", body.lower())
        self.assertNotIn("Thank you", notes.render(STABLE, REPO, body))
        api.assert_called_once()

    def test_direct_commits_exclude_linked_and_unlinked_dependabot(self):
        commits = [{"sha": SHA, "author": {"login": "dependabot[bot]"}, "commit": {"message": "Bump A"}},
                   {"sha": OLD, "author": None, "commit": {"message": "Bump B", "author": {"name": "dependabot[bot]"}}}]
        body = notes.first_release_body(REPO, SHA, api=mock.Mock(side_effect=[[], commits]), run_git=history)
        self.assertNotIn("Bump", body)
        self.assertNotIn("dependabot", body)

    def test_older_generated_notes_filter_bot_entries_before_highlights_and_full_notes(self):
        base = f"https://github.com/{REPO}/pull/"
        body = ("## What's Changed\n\n### Dependencies\n\n"
                f"* Bump a by @dependabot[bot] in {base}7\n- Bump b by @Dependabot in {base}8\n\n"
                "### Fixes\n\n" + "\n".join(f"* Fix {i} by @alice in {base}{i}" for i in range(20, 30))
                + f"\n\n## New Contributors\n\n* @dependabot[bot] made their first contribution in {base}7")
        generated = notes.changelog(NIGHTLY, REPO, "v2.9.0", api=lambda *args: {"body": body})
        full = notes.render(NIGHTLY, REPO, generated)
        self.assertIn("## What's Changed", full)
        self.assertIn("### Fixes", full)
        self.assertNotIn("### Dependencies", full)
        self.assertNotIn("New Contributors", full)
        self.assertIn("Fix 20", full.split("<details>")[0])
        self.assertIn("/compare/v2.9.0...", full)
        summary, companion = notes.publication_notes((full + "x" * notes.BODY_LIMIT).encode(), NIGHTLY, REPO)
        self.assertIsNotNone(companion)
        for result in (full, summary):
            self.assertIn("10 changes from 1 contributor", result)
            self.assertNotIn("dependabot", result.lower())
            self.assertNotIn("Bump", result)
            self.assertIn("Thank you to @alice.", result)

    def test_partial_nightly_notes_and_stable_promotion_scope_are_accurate(self):
        partial = dict(NIGHTLY, platforms=["windows"])
        rendered = notes.render(partial, REPO, "## What's Changed")
        self.assertIn("**Downloads in this release:** Windows x64", rendered)
        self.assertIn("- Downloads: Windows x64, and the matching source archive.", rendered)
        self.assertNotIn("- Downloads: macOS", rendered)
        self.assertIn("were not run for this partial nightly", rendered)
        promoted = dict(STABLE, source_nightly=NIGHTLY["tag"],
                        source_nightly_platforms=["windows"])
        result = notes.render(promoted, REPO, "## What's Changed", NIGHTLY["tag"])
        self.assertIn("The selected nightly included only Windows", result)
        self.assertIn("rebuilt all release packages", result)
        self.assertIn("- Downloads: macOS Apple silicon/Intel, Windows x64, Linux x64/ARM64", result)

    def test_long_changelog_has_bounded_highlights_and_preserves_every_entry(self):
        body = "\n".join(f"* Change {n} by @alice in https://github.com/{REPO}/pull/{n}" for n in range(1, 21))
        result = notes.render(NIGHTLY, REPO, body)
        self.assertIn("20 changes from 1 contributor", result)
        self.assertIn("## Highlights", result)
        self.assertIn("All changes and new contributors", result)
        self.assertIn(body, result)
        self.assertNotIn("Promoted from tested nightly", result)

    def test_limit_counts_characters_including_history_and_only_overflows_above_it(self):
        markdown = "## What's Changed\n\n* Playback by @alice in https://github.com/example/cinlum/pull/42\n"
        markdown += "文" * (125_000 - len(notes.indexed_notes(markdown, BASELINED)))
        body, companion = notes.publication_notes(markdown.encode(), BASELINED, REPO)
        self.assertEqual(len(body), 125_000)
        self.assertEqual(body, notes.indexed_notes(markdown, BASELINED))
        self.assertIsNone(companion)
        longer = (markdown + "文").encode()
        body, companion = notes.publication_notes(longer, BASELINED, REPO)
        self.assertLessEqual(len(body), 125_000)
        self.assertIn("1 change from 1 contributor", body)
        self.assertIn("Thank you to @alice.", body)
        self.assertIn("/compare/v2.9.0...v3.0.0", body)
        self.assertIn("/releases/download/v3.0.0/release-notes-full.md", body)
        self.assertEqual(companion["bytes"], len(longer))

    def test_unrepresentable_history_fails_even_after_compaction(self):
        with self.assertRaisesRegex(ValueError, "125,000-character limit"):
            notes.publication_notes(b"Release", dict(STABLE, history="x" * 100_000), REPO)

    def test_compact_first_release_keeps_git_author_credit_outside_highlights(self):
        body = "\n".join(f"* Fix {i} by @alice in https://github.com/{REPO}/commit/{i:040x}" for i in range(9))
        body += f"\n* Fix by Zoë in https://github.com/{REPO}/commit/{SHA}\n" + "x" * 125_000
        summary, _ = notes.publication_notes(notes.render(STABLE, REPO, body).encode(), STABLE, REPO)
        self.assertIn("Thank you to @alice, Zoë.", summary)
        self.assertNotIn("Fix by Zoë", summary)
        self.assertIn("/commits/" + SHA, summary)

    def test_source_and_workflow_provenance_are_distinct(self):
        metadata = dict(BASELINED, workflow_commit=FUTURE)
        notes.validate(metadata, REPO, "v2.9.0", NIGHTLY["tag"])
        result = notes.render(metadata, REPO, "## What's Changed", NIGHTLY["tag"])
        self.assertIn(f"Source: [{SHA[:12]}](https://github.com/{REPO}/commit/{SHA})", result)
        self.assertIn(f"Build workflow revision: [{FUTURE[:12]}](https://github.com/{REPO}/blob/{FUTURE}/.github/workflows/release.yml)", result)
        self.assertIn("additional signed Cinlum release-manifest predicate", result)
        self.assertIn("application source commit, source nightly and its platform coverage, selected release platforms, and artifact digests", result)
        self.assertNotIn("Build workflow revision", notes.render(STABLE, REPO, "## What's Changed"))

    def test_macos_only_nightly_lists_only_available_downloads(self):
        metadata = dict(NIGHTLY, platforms=["macos"])
        notes.validate(metadata, REPO, "", "")
        result = notes.render(metadata, REPO, "## What's Changed")
        self.assertLess(result.index("**Downloads in this release:**"), result.index("## What's Changed"))
        for expected in ("macOS Apple silicon/Intel", "matching source archive", "SHA256SUMS", "libmpv", "not notarized"):
            self.assertIn(expected, result)
        for absent in ("Windows", "Linux", "Android APK", "Authenticode"):
            self.assertNotIn(absent, result)
        self.assertIn("were not run for this partial nightly", result)

    def test_android_only_nightly_does_not_advertise_desktop_downloads(self):
        metadata = dict(NIGHTLY, platforms=["android"])
        notes.validate(metadata, REPO, "", "")
        result = notes.render(metadata, REPO, "## What's Changed")
        self.assertLess(result.index("**Downloads in this release:**"), result.index("## What's Changed"))
        self.assertIn("signed Android APK", result)
        self.assertIn("matching source archive", result)
        for absent in ("macOS", "Windows", "Linux", "libmpv", "notarized", "Authenticode"):
            self.assertNotIn(absent, result)

    def test_partial_nightly_promotion_keeps_full_stable_downloads_and_discloses_test_scope(self):
        metadata = dict(STABLE, platforms=list(notes.ALL_OS), source_nightly=NIGHTLY["tag"],
                        source_nightly_platforms=["macos"])
        notes.validate(metadata, REPO, "", NIGHTLY["tag"])
        result = notes.render(metadata, REPO, "## What's Changed", NIGHTLY["tag"])
        self.assertIn("The selected nightly included only macOS", result)
        self.assertIn("Stable passed the full platform gate and rebuilt all release packages", result)
        for expected in ("macOS Apple silicon/Intel", "Windows x64", "Linux x64/ARM64", "signed Android APK"):
            self.assertIn(expected, result)
        self.assertNotIn("were not run for this partial nightly", result)

    def test_legacy_metadata_without_platforms_keeps_full_download_list(self):
        result = notes.render(STABLE, REPO, "## What's Changed")
        for expected in ("macOS Apple silicon/Intel", "Windows x64", "Linux x64/ARM64", "signed Android APK", "matching source archive"):
            self.assertIn(expected, result)
        self.assertNotIn("**Downloads in this release:**", result)

    def test_invalid_platform_scope_is_rejected_before_rendering(self):
        for platforms in (None, [], "macos", ["unknown"], ["android", "android"], ["android", 1]):
            metadata = dict(NIGHTLY, platforms=platforms)
            with self.subTest(platforms=platforms):
                with self.assertRaises(ValueError):
                    notes.validate(metadata, REPO, "", "")
                with self.assertRaises(ValueError):
                    notes.render(metadata, REPO, "## What's Changed")

    def test_partial_stable_and_invalid_tested_nightly_scope_are_rejected(self):
        with self.assertRaises(ValueError):
            notes.validate(dict(STABLE, platforms=["macos"]), REPO, "", "")
        for platforms in (None, [], "macos", ["unknown"], ["macos", "macos"]):
            metadata = dict(STABLE, source_nightly=NIGHTLY["tag"], source_nightly_platforms=platforms)
            with self.subTest(platforms=platforms), self.assertRaises(ValueError):
                notes.validate(metadata, REPO, "", NIGHTLY["tag"])

    def test_empty_generated_notes_still_link_complete_comparison(self):
        result = notes.changelog(NIGHTLY, REPO, "v2.9.0", api=lambda *args: {"body": ""})
        self.assertIn("No merged pull requests", result)
        self.assertIn("/compare/v2.9.0...v3.0.0", result)

    def test_existing_full_changelog_is_not_duplicated(self):
        result = notes.changelog(NIGHTLY, REPO, "v2.9.0", api=lambda *args: {"body": "**Full Changelog**: https://example.invalid/compare"})
        self.assertEqual(result.count("Full Changelog"), 1)

    def test_invalid_metadata_and_cross_channel_baseline_fail_before_api_use(self):
        notes.validate(BASELINED, REPO, "v2.9.0", NIGHTLY["tag"])
        notes.validate(NIGHTLY, REPO, "v2.9.0", "")
        for metadata, repository, previous, nightly in (
            (STABLE, "bad/repo/injection", "", ""),
            (dict(STABLE, commit="main"), REPO, "", ""),
            (dict(STABLE, workflow_commit="main"), REPO, "", ""),
            (dict(STABLE, build=0), REPO, "", ""),
            (dict(STABLE, version="wrong"), REPO, "", ""),
            (STABLE, REPO, NIGHTLY["tag"], ""),
            (STABLE, REPO, STABLE["tag"], ""),
            (NIGHTLY, REPO, "", NIGHTLY["tag"]),
        ):
            with self.subTest(metadata=metadata, previous=previous), self.assertRaises(ValueError):
                notes.validate(metadata, repository, previous, nightly)

        with tempfile.TemporaryDirectory() as folder:
            metadata = Path(folder) / "candidate.json"
            metadata.write_text(json.dumps(dict(STABLE, previous_tag=NIGHTLY["tag"])), encoding="utf-8")
            output = Path(folder) / "notes.md"
            argv = ["release_notes.py", "--metadata", str(metadata), "--output", str(output)]
            with mock.patch.object(sys, "argv", argv), mock.patch.dict(notes.os.environ, GITHUB_REPOSITORY=REPO), \
                    mock.patch.object(notes, "changelog") as changelog, self.assertRaisesRegex(ValueError, "correct channel"):
                notes.main()
            changelog.assert_not_called()
            self.assertFalse(output.exists())

    def test_api_uses_json_stdin_and_flattens_all_pages(self):
        with mock.patch.object(subprocess, "run", return_value=mock.Mock(stdout=json.dumps([[pull(1)], [pull(2)]]))) as run:
            result = notes.gh_api("repos/example/cinlum/pulls", paginate=True)
        self.assertEqual([item["number"] for item in result], [1, 2])
        self.assertIn("--paginate", run.call_args.args[0])
        self.assertIn("--slurp", run.call_args.args[0])
        with mock.patch.object(subprocess, "run", return_value=mock.Mock(stdout='{"body":"notes"}')) as run:
            notes.gh_api("repos/example/cinlum/releases/generate-notes", {"tag_name": "v3.0.0"})
        self.assertEqual(json.loads(run.call_args.kwargs["input"]), {"tag_name": "v3.0.0"})
        self.assertNotIn("shell", run.call_args.kwargs)

    def test_git_uses_explicit_source_root(self):
        with mock.patch.object(subprocess, "run", return_value=mock.Mock(stdout=SHA)) as run:
            self.assertEqual(notes.git("rev-parse", "HEAD", root=Path("/source")), SHA)
        self.assertEqual(run.call_args.kwargs["cwd"], Path("/source"))


if __name__ == "__main__":
    unittest.main()
