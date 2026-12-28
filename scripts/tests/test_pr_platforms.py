"""PR scope is based on the complete tree change, regardless of author."""
from contextlib import chdir
import itertools
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import pr_platforms as pr
import release_platforms as platforms


class PullRequestScopeTests(unittest.TestCase):
    def test_merge_tree_changes(self):
        # A caller such as a Git hook can export its own index and worktree.
        env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        with patch.dict(os.environ, env, clear=True), tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()

            def git(*args):
                return subprocess.check_output(["git", "-C", directory, *args], text=True).strip()

            def tree():
                git("add", "-A")
                return git("write-tree")

            git("init", "-q")
            (root / "Cargo.lock").write_text("shared")
            base = tree()

            def check(expected):
                with chdir(root):
                    self.assertEqual(pr.select(base, tree()), expected)

            full = list(pr.ALL_OS)
            check(full)
            (root / "CREDITS.md").write_text("not sufficient")
            check(full)
            app = root / "apps/android"
            app.mkdir(parents=True)
            (app / "gradle.lockfile").write_text("new dependency")
            check(["android"])
            (root / "Cargo.lock").rename(app / "renamed")
            check(full)
            (app / "renamed").rename(root / "Cargo.lock")
            (root / "unexpected\npath").write_text("other")
            check(full)

    def test_scoped_jobs_and_mixed_changes(self):
        shared = {"quality", "plan", "dependency-audit"}
        cases = [
            (["docs/BUILDING.md", "README.md"], ["metadata"], set()),
            (["build-manifest.json"], ["metadata"], set()),
            ([".github/release.yml", "README.md", "docs/RELEASING.md", "scripts/release_notes.py",
              "scripts/tests/test_release_notes.py"], ["metadata"], set()),
            ([".github/workflows/download-site.yml", "site/assets/gallery.webp", "site/build.cjs",
              "scripts/tests/download-site.test.cjs"], ["metadata"], set()),
            (["site/site.js", "apps/apple/iOS/Player.swift"], ["apple"], {"apple-simulator"}),
            (["build-manifest.json", "crates/cinlum-desktop/src/main.rs"], ["desktop"], {"desktop"}),
            ([".github/workflows/triage.yml", "scripts/tests/test_github_ci.py"], ["metadata"], set()),
            (["scripts/ci/github-simulator.py"], ["apple"], {"apple-simulator"}),
            (["scripts/ci/github-apple.sh"], ["apple", "apple-device"], {"apple-simulator", "apple-device"}),
            (["scripts/ci/github-test-results.py"], ["apple", "android"],
             {"apple-simulator", "android", "android-emulator"}),
            # Reproduce the full simulator-timeout PR, including the shared results helper.
            (["apps/apple/iOSUITests/FirstLaunchTests.swift", "docs/CI.md", "scripts/ci/github-apple.sh",
              "scripts/ci/github-test-results.py", "scripts/tests/test_github_ci.py"],
             ["apple", "android", "apple-device"], {"apple-simulator", "apple-device", "android", "android-emulator"}),
            (["apps/apple/Shared/Player.swift", "docs/CI.md"], ["apple"], {"apple-simulator"}),
            (["crates/cinlum-desktop/src/main.rs"], ["desktop"], {"desktop"}),
            (["scripts/tests/desktop_media_menu.py", "crates/cinlum-desktop/src/app.rs"], ["desktop"], {"desktop"}),
            (["scripts/tests/desktop_timeline.py", "apps/apple/Shared/Player.swift"],
             ["desktop", "apple"], {"desktop", "apple-simulator"}),
            (["apps/apple/a", "apps/android/b"], ["apple", "android"],
             {"apple-simulator", "android", "android-emulator"}),
            (["crates/cinlum-core/src/lib.rs"], list(platforms.PR_SCOPES),
             {"desktop", "apple-simulator", "android", "android-emulator"}),
            (["apps/android/settings.gradle.kts", "CREDITS.md"], ["android"], {"android", "android-emulator"}),
        ]
        for paths, selection, extra in cases:
            with self.subTest(paths=paths), patch.object(pr.subprocess, "check_output",
                                                        return_value="\0".join(paths).encode()):
                self.assertEqual(pr.select("base"), selection)
                required = shared | extra
                if "apple" in selection:
                    required.update(("ios-build", "ios-tests"))
                self.assertEqual(platforms.required_ci_jobs(selection, pull_request=True), required)
                jobs = {name: {"result": "success" if name in required else "skipped"}
                        for name in platforms.CI_JOBS}
                platforms.verify_ci_results(selection, jobs, pull_request=True)
                for name in required:
                    with self.assertRaises(ValueError):
                        platforms.verify_ci_results(selection, {**jobs, name: {"result": "skipped"}},
                                                   pull_request=True)
        for paths in (["scripts/tests/desktop_/nested.py"], ["docs/CI.md", "Cargo.lock"],
                      ["site/site.js", "scripts/release.py"], ["site-old/index.html"],
                      ["scripts/release_notes.py", ".github/workflows/release.yml.bak"],
                      ["build-manifest.json", "Cargo.lock"],
                      ["crates/cinlum-desktop/Cargo.toml"], ["apps/apple/a", "CREDITS.md"],
                      ["crates/cinlum-core/Cargo.toml"], ["Cargo.toml"], [".github/workflows/security.yml"]):
            with self.subTest(paths=paths), patch.object(pr.subprocess, "check_output",
                                                        return_value="\0".join(paths).encode()):
                self.assertEqual(pr.select("base"), list(pr.ALL_OS))

    def test_site_changes_have_dedicated_pr_checks(self):
        workflow = (ROOT / ".github/workflows/download-site.yml").read_text()
        paths = workflow.split("  pull_request:\n", 1)[1].split("  push:\n", 1)[0]
        for path in ("site/**", "scripts/tests/download-site.test.cjs", ".github/workflows/download-site.yml"):
            self.assertIn(f"- '{path}'", paths)
        self.assertIn("node --test scripts/tests/download-site.test.cjs", workflow)
        self.assertIn("VERCEL_ENV=production node site/build.cjs", workflow)

    def test_fast_matrix_and_fail_closed_fallback(self):
        for count in range(1, 4):
            for scopes in itertools.combinations(platforms.PR_SCOPES, count):
                plan = platforms.plan(list(scopes), pull_request=True)
                self.assertTrue(plan["fast"])
                rows = plan["desktop_matrix"]["include"]
                self.assertEqual([row["runner"] for row in rows],
                                 ["ubuntu-24.04", "windows-2025", "macos-26"] if "desktop" in scopes else [])
                self.assertEqual(plan["has_android"], "android" in scopes)
                self.assertEqual(plan["has_apple"], "apple" in scopes)
                self.assertEqual(plan["android_apis"], [33, 36])
        for invalid in ([], ["apple-device"], ["apple", "apple"], ["metadata", "desktop"], ["android", "linux"]):
            with self.assertRaises(ValueError):
                platforms.plan(invalid, pull_request=True)
        for event in (True, False):
            plan = platforms.plan(list(pr.ALL_OS), pull_request=event)
            self.assertFalse(plan["fast"])
            self.assertEqual(len(plan["desktop_matrix"]["include"]), 4)
            self.assertEqual(plan["android_apis"], [33, 36])
            self.assertEqual(platforms.required_ci_jobs(list(pr.ALL_OS), pull_request=event), platforms.CI_JOBS)
        self.assertFalse(platforms.plan(["android"])["fast"])

    def test_android_ci_starts_at_the_app_minimum(self):
        gradle = (ROOT / "apps/android/app/build.gradle.kts").read_text()
        minimum = int(re.search(r"^\s*minSdk\s*=\s*(\d+)", gradle, re.MULTILINE)[1])
        self.assertEqual(minimum, 33)
        for selection in (["android"], list(platforms.ALL_OS)):
            for pr_event in (True, False):
                with self.subTest(selection=selection, pr_event=pr_event):
                    apis = platforms.plan(selection, pull_request=pr_event)["android_apis"]
                    self.assertEqual(min(apis), minimum)
                    self.assertIn(36, apis)

    def test_pr_only_scopes_cannot_be_requested_by_release(self):
        for scope in ("metadata", "desktop", "apple"):
            command = [sys.executable, str(ROOT / "scripts/release_platforms.py"), "plan",
                       "--platforms", f'["{scope}"]']
            for event in ("pull_request", "workflow_dispatch", "push", "schedule"):
                result = subprocess.run(command, env={**os.environ, "GITHUB_EVENT_NAME": event},
                                        capture_output=True)
                self.assertEqual(result.returncode == 0, event == "pull_request", result.stderr)

    def test_only_android_action_versions_may_change(self):
        for action in (b"actions/setup-java", b"gradle/actions/setup-gradle", b"actions/setup-python"):
            before = b"      - uses: " + action + b"@" + b"a" * 40 + b" # v5\n"
            after = before.replace(b"a" * 40, b"b" * 40).replace(b"v5", b"v6")
            self.assertEqual(pr.only_android_pins(before, after), action != b"actions/setup-python")
            self.assertFalse(pr.only_android_pins(before, after + b"      - run: test\n"))
            self.assertFalse(pr.only_android_pins(before, b""))

    def test_android_actions_remain_exclusive_to_android_jobs(self):
        for workflow in pr.WORKFLOWS:
            job = None
            matched = set()
            for line in (ROOT / workflow).read_bytes().splitlines():
                match = re.fullmatch(rb"  ([\w-]+):", line)
                if match:
                    job = match[1]
                if pr.PIN.match(line):
                    matched.add(job)
            expected = {b"android", b"android-emulator" if workflow.endswith("/ci.yml") else b"android-build"}
            self.assertEqual(matched, expected, workflow)
