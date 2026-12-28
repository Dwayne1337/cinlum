#!/usr/bin/env python3
"""Keep GitHub dependency snapshots complete and tied to the verified commit."""

import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "ci/github-android-dependencies.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("cinlum_android_dependency_submission", SCRIPT)
SUBMISSION = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SUBMISSION)


def fixture():
    packages = [
        {"group": "org.example", "name": "runtime", "version": "2.1.0", "id": "org.example:runtime:2.1.0",
         "scopes": ["releaseRuntimeClasspath", "debugUnitTestRuntimeClasspath", "debugAndroidTestRuntimeClasspath"]},
        {"group": "org.example", "name": "unit", "version": "1.0.0+build.2", "id": "org.example:unit:1.0.0+build.2",
         "scopes": ["debugUnitTestRuntimeClasspath"]},
        {"group": "org.example", "name": "instrumented", "version": "3.0.0", "id": "org.example:instrumented:3.0.0",
         "scopes": ["debugAndroidTestRuntimeClasspath"]},
    ]
    lock = "# Generated lock\n" + "\n".join(
        f"{package['id']}={','.join(package['scopes'])}" for package in packages
    ) + "\norg.example:debug-only:1.0=debugRuntimeClasspath\nempty=\n"
    return {"format_version": 1, "packages": packages}, lock


class AndroidDependencySubmissionTests(unittest.TestCase):
    def setUp(self):
        self.inventory, self.lock = fixture()
        self.context = {
            "repository": "Dwayne1337/cinlum", "sha": "a" * 40, "ref": "refs/heads/main",
            "run_id": "123", "run_attempt": "2",
        }

    def build(self, inventory=None, lock=None):
        return SUBMISSION.snapshot(
            json.dumps(self.inventory if inventory is None else inventory).encode(),
            (self.lock if lock is None else lock).encode(), **self.context,
        )

    def test_exact_snapshot_provenance_and_runtime_scope(self):
        result = self.build()
        manifest = result["manifests"]["apps/android/app/build.gradle.kts"]
        resolved = manifest["resolved"]
        self.assertEqual(result["sha"], self.context["sha"])
        self.assertEqual(result["ref"], "refs/heads/main")
        self.assertEqual(result["job"]["id"], "123/2")
        self.assertEqual(manifest["file"]["source_location"], "apps/android/app/build.gradle.kts")
        self.assertEqual(len(resolved), 3)
        self.assertEqual(resolved["org.example:runtime:2.1.0"], {
            "package_url": "pkg:maven/org.example/runtime@2.1.0", "scope": "runtime",
        })
        self.assertEqual(resolved["org.example:unit:1.0.0+build.2"], {
            "package_url": "pkg:maven/org.example/unit@1.0.0%2Bbuild.2", "scope": "development",
        })
        self.assertEqual(resolved["org.example:instrumented:3.0.0"]["scope"], "development")
        self.assertEqual(manifest["metadata"]["lockfile_sha256"], hashlib.sha256(self.lock.encode()).hexdigest())
        self.assertTrue(all("relationship" not in item and "dependencies" not in item for item in resolved.values()))

    def test_gradle_tooling_configurations_are_not_published(self):
        lock = self.lock.replace("empty=", "empty=kotlin-extension")
        lock += "org.example:tool:1=_internal-unified-test-platform-core,unified-test-platform-gradle-work-action\n"
        lock = lock.replace("debugRuntimeClasspath", "releaseRuntimeClasspath-extra")
        manifest = self.build(lock=lock)["manifests"][SUBMISSION.MANIFEST]
        self.assertEqual(set(manifest["resolved"]), {p["id"] for p in self.inventory["packages"]})

    def test_repository_lock_matches_published_inventory(self):
        inventory = json.loads((SUBMISSION.ROOT / SUBMISSION.INVENTORY).read_bytes())
        lock = (SUBMISSION.ROOT / SUBMISSION.LOCKFILE).read_text(encoding="utf-8")
        SUBMISSION.resolved_dependencies(inventory, lock)

    def test_rejects_missing_extra_and_stale_inventory_dependencies(self):
        missing = copy.deepcopy(self.inventory)
        missing["packages"].pop()
        extra = copy.deepcopy(self.inventory)
        extra["packages"].append({
            "group": "org.example", "name": "extra", "version": "1", "id": "org.example:extra:1",
            "scopes": ["releaseRuntimeClasspath"],
        })
        stale = copy.deepcopy(self.inventory)
        stale["packages"][0].update(version="2.0.0", id="org.example:runtime:2.0.0")
        for inventory in (missing, extra, stale):
            with self.subTest(inventory=inventory), self.assertRaisesRegex(ValueError, "differs"):
                self.build(inventory=inventory)

    def test_rejects_changed_classpath_membership(self):
        self.inventory["packages"][0]["scopes"].remove("releaseRuntimeClasspath")
        with self.assertRaisesRegex(ValueError, "differs"):
            self.build()

    def test_rejects_invalid_inventory_shape(self):
        for inventory in (None, [], {}, {"format_version": True, "packages": [1]},
                          {"format_version": 1, "packages": []}, {"format_version": 1, "packages": [1]}):
            with self.subTest(inventory=inventory), self.assertRaises(ValueError):
                SUBMISSION.resolved_dependencies(inventory, self.lock)

    def test_rejects_invalid_format_version_with_valid_packages(self):
        for version in (True, 1.0, 2):
            with self.subTest(version=version), self.assertRaises(ValueError):
                SUBMISSION.resolved_dependencies({**self.inventory, "format_version": version}, self.lock)

    def test_rejects_duplicate_and_mismatched_coordinates(self):
        duplicate = copy.deepcopy(self.inventory)
        duplicate["packages"].append(copy.deepcopy(duplicate["packages"][0]))
        mismatch = copy.deepcopy(self.inventory)
        mismatch["packages"][0]["id"] = "org.example:other:2.1.0"
        for inventory in (duplicate, mismatch):
            with self.subTest(inventory=inventory), self.assertRaisesRegex(ValueError, "duplicate coordinates"):
                self.build(inventory=inventory)

    def test_rejects_invalid_and_dynamic_coordinates(self):
        for value in (None, "", "org.example:a", "org.example:a:1:extra", "org.example:a:1.+",
                      "org.example:a:latest.release", "org.example:a:latest.integration",
                      "org.example:a:[1,2)", "org.example:a:1/2", "org.example:a:1\n2"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                SUBMISSION.coordinate_parts(value)

    def test_rejects_unknown_empty_duplicate_and_nonstrings_in_scopes(self):
        for scopes in (None, [], "releaseRuntimeClasspath", [1], ["debugRuntimeClasspath"],
                       ["releaseRuntimeClasspath", "releaseRuntimeClasspath"]):
            inventory = copy.deepcopy(self.inventory)
            inventory["packages"][0]["scopes"] = scopes
            with self.subTest(scopes=scopes), self.assertRaisesRegex(ValueError, "classpaths"):
                self.build(inventory=inventory)

    def test_rejects_malformed_or_contradictory_locks(self):
        invalid_locks = ["", "# comment only\n", "org.example:a:1\n", "org.example:a:1=\n",
                         self.lock + "org.example:runtime:2.1.0=releaseRuntimeClasspath\n",
                         "org.example:a:1=releaseRuntimeClasspath,releaseRuntimeClasspath\n",
                         "org.example:a:1=releaseRuntimeClasspath\nempty=releaseRuntimeClasspath\n"]
        for lock in invalid_locks:
            with self.subTest(lock=lock), self.assertRaises(ValueError):
                self.build(lock=lock)

    def test_rejects_duplicate_json_fields(self):
        raw = json.dumps(self.inventory).replace('"format_version": 1', '"format_version": 1, "format_version": 1')
        with self.assertRaisesRegex(ValueError, "Duplicate JSON key"):
            SUBMISSION.snapshot(raw.encode(), self.lock.encode(), **self.context)

    def test_rejects_invalid_source_context(self):
        invalid = {
            "repository": ["a", "../cinlum", "Dwayne1337/cinlum/other", "Dwayne1337/cinlum\n"],
            "sha": ["a" * 39, "A" * 40, "main", "a" * 40 + "\n"],
            "ref": ["refs/heads/feature", "refs/pull/1/merge", "main"],
            "run_id": ["", "0", "-1", "123\n"], "run_attempt": ["0", "1.5"],
        }
        for field, values in invalid.items():
            for value in values:
                context = dict(self.context, **{field: value})
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    SUBMISSION.snapshot(json.dumps(self.inventory).encode(), self.lock.encode(), **context)


class CommittedAndroidDependencySubmissionTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        self.env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                        XDG_CONFIG_HOME=str(self.root / ".config"))
        inventory, lock = fixture()
        self.run_git("init", "--quiet")
        self.run_git("config", "user.name", "Snapshot test")
        self.run_git("config", "user.email", "snapshot@example.invalid")
        for filename, contents in (
            (SUBMISSION.MANIFEST, "dependencies { }\n"),
            (SUBMISSION.LOCKFILE, lock),
            (SUBMISSION.INVENTORY, json.dumps(inventory)),
        ):
            path = self.root / filename
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(contents, encoding="utf-8")
        self.run_git("add", ".")
        self.run_git("-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Fixture")
        self.sha = self.run_git("rev-parse", "HEAD").strip()
        self.output = self.root / "snapshot.json"

    def run_git(self, *arguments):
        return subprocess.check_output(["git", "-C", str(self.root), *arguments],
                                       env=self.env, text=True, stderr=subprocess.PIPE)

    def run_cli(self, sha=None, ref="refs/heads/main"):
        command = [sys.executable, str(SCRIPT), "--repository-root", str(self.root),
                   "--repository", "Dwayne1337/cinlum", "--sha", sha or self.sha, "--ref", ref,
                   "--run-id", "123", "--run-attempt", "1", "--output", str(self.output)]
        return subprocess.run(command, env=self.env, text=True, capture_output=True)

    def test_cli_uses_exact_committed_blobs_despite_workspace_changes(self):
        (self.root / SUBMISSION.INVENTORY).write_text("not the committed inventory", encoding="utf-8")
        result = self.run_cli()
        self.assertEqual(result.returncode, 0, result.stderr)
        snapshot = json.loads(self.output.read_text(encoding="utf-8"))
        self.assertEqual(snapshot["sha"], self.sha)
        self.assertEqual(len(snapshot["manifests"][SUBMISSION.MANIFEST]["resolved"]), 3)

    def test_cli_rejects_wrong_head_before_writing(self):
        result = self.run_cli(sha="b" * 40)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match", result.stderr)
        self.assertFalse(self.output.exists())

    def test_cli_rejects_nonmain_context_before_writing(self):
        result = self.run_cli(ref="refs/pull/1/merge")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("restricted to main", result.stderr)
        self.assertFalse(self.output.exists())

    def test_cli_fails_closed_for_incomplete_committed_inventory(self):
        inventory, _ = fixture()
        inventory["packages"].pop()
        (self.root / SUBMISSION.INVENTORY).write_text(json.dumps(inventory), encoding="utf-8")
        self.run_git("add", SUBMISSION.INVENTORY)
        self.run_git("-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Incomplete fixture")
        self.sha = self.run_git("rev-parse", "HEAD").strip()
        result = self.run_cli()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs", result.stderr)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
