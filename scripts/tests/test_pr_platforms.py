"""PR scope is based on the complete tree change, regardless of author."""
from contextlib import chdir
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
            for line in (ROOT / workflow).read_bytes().splitlines():
                match = re.fullmatch(rb"  ([\w-]+):", line)
                if match:
                    job = match[1]
                if pr.PIN.match(line):
                    self.assertIn(job, (b"android", b"android-emulator"))
