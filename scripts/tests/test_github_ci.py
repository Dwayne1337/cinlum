"""Regression tests for CI's no-tests and isolated Simulator failure modes."""

import importlib.util
import json
import os
import re
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts/ci" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


RESULTS = load("github-test-results")
SIMULATOR = load("github-simulator")
ANDROID_AUDIT = load("github-android-audit")


class WorkflowQueues(unittest.TestCase):
    def test_release_downloads_require_matching_digests(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        downloads = re.findall(r"actions/download-artifact@(\w+).*?\n        with:\n((?:          [^\n]+\n)+)", release)
        self.assertEqual(len(downloads), 2)
        for pin, inputs in downloads:
            self.assertRegex(pin, r"^[0-9a-f]{40}$")
            self.assertIn("          digest-mismatch: error\n", inputs)
        self.assertIn("pattern: release-*", downloads[0][1])
        self.assertIn("name: android-signing-identity", downloads[1][1])

    def test_all_release_stamps_include_the_baseline_commit(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn("previous_commit: ${{ steps.version.outputs.previous_commit }}", release)
        self.assertEqual(release.count("PREVIOUS_COMMIT: ${{ needs.prepare.outputs.previous_commit }}"), 4)
        stamps = [line for line in release.splitlines() if "version.py --root . stamp" in line]
        self.assertEqual(len(stamps), 4)
        for stamp in stamps:
            self.assertIn('--previous-tag "$PREVIOUS_TAG" --previous-commit "$PREVIOUS_COMMIT"', stamp)


    def test_android_release_environment_is_limited_to_main_after_checks(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        job = re.split(r"\n  \S", release.split("\n  android:\n", 1)[1])[0]
        self.assertIn("    needs: [prepare, checks]", job)
        self.assertIn("    if: github.ref == 'refs/heads/main' && needs.prepare.outputs.has_android == 'true'", job)
        self.assertIn("    environment: android-release", job)
        self.assertEqual(job.count("secrets.ANDROID_"), 4)
        self.assertEqual(release.count("secrets.ANDROID_"), 4)

    def test_android_inventory_queue_rechecks_main_before_submission(self):
        workflow = (ROOT / ".github/workflows/android-dependencies.yml").read_text(encoding="utf-8")
        self.assertIn("\nconcurrency:\n  group: android-dependency-graph\n"
                      "  cancel-in-progress: false\n  queue: max\n\n", workflow)
        prepare, submit = workflow.split("      - name: Submit exact main snapshot")
        for stage in (prepare, submit):
            self.assertIn('git/ref/heads/main" --jq \'.object.sha\'', stage)
            self.assertIn('if [[ "$SOURCE_SHA" != "$current_main" ]]; then', stage)
        self.assertLess(submit.index('exit 0'), submit.index('gh api --method POST'))

    def test_tvos_icon_regression_runs_on_macos(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = re.split(r"\n  \S", ci.split("\n  apple-device:\n", 1)[1])[0]
        self.assertIn("    runs-on: macos-", job)
        self.assertIn("        if: matrix.platform == 'tvOS'\n        run: |\n"
                      "          swift --version\n"
                      "          python3 -m unittest discover -s scripts/tests -p 'test_generate_icons.py' -v", job)
        self.assertTrue((ROOT / "scripts/tests/test_generate_icons.py").is_file())

    def test_publication_and_triage_locks_queue_without_cancelling(self):
        # Corresponds to the narrowly scoped actionlint 1.7.12 exception.
        workflows = ROOT / ".github/workflows"
        release = (workflows / "release.yml").read_text(encoding="utf-8")
        finalizer = (workflows / "finalize-release.yml").read_text(encoding="utf-8")
        triage = (workflows / "triage.yml").read_text(encoding="utf-8")
        channel = "release-${{ github.event_name == 'schedule' && 'nightly' || inputs.channel }}"
        publication = "cinlum-release-publication"
        for text, job, groups in ((release, "publish", [channel, publication]),
                                  (finalizer, "finalize", [publication]),
                                  (triage, "triage", ["cinlum-maintainer-triage"])):
            with self.subTest(job=job):
                # Match the entire mapping, including indentation, so an extra
                # key or a changed cancellation policy also fails the gate.
                blocks = re.findall(r"(?m)^( *)concurrency:\n((?:\1  [^\n]+\n)+)", text)
                expected = []
                for group in groups:
                    indent = "" if group == channel else "    "
                    fields = (f"group: {group}", "cancel-in-progress: false", "queue: max")
                    expected.append((indent, "".join(f"{indent}  {field}\n" for field in fields)))
                self.assertEqual(blocks, expected)
                self.assertEqual(len(re.findall(r"(?m)^ *[\"']?queue[\"']? *:", text)), len(groups))
                job_body = text.split(f"\n  {job}:\n", 1)[1]
                self.assertIn("    concurrency:\n" + expected[-1][1], re.split(r"\n  \S", job_body)[0])


class XcodeGen(unittest.TestCase):
    def test_relative_path_and_build_directory_survive_changing_directory(self):
        helper = ROOT / "scripts/ci/github-xcodegen.sh"
        revision = re.search(r"(?m)^revision=([0-9a-f]{40})$", helper.read_text(encoding="utf-8"))[1]
        with tempfile.TemporaryDirectory() as temporary:
            tools = Path(temporary) / "relative tools"
            tools.mkdir()
            relative = os.path.relpath(tools, ROOT)
            env = {"PATH": f"{relative}:/usr/bin:/bin", "RUNNER_TEMP": relative}

            def executable(path, command):
                path.write_text("#!/bin/sh\n" + command + "\n", encoding="utf-8")
                path.chmod(0o755)

            # Exercise the fallback without fetching or building XcodeGen.
            executable(tools / "git", f'case "$3" in rev-parse) echo {revision} ;; fetch) exit 1 ;; esac')
            executable(tools / "swift", "exit 0")
            package = tools / f"cinlum-xcodegen-{revision}"
            fallback = package / ".build/release/xcodegen"
            fallback.parent.mkdir(parents=True)
            (package / "Package.swift").touch()
            for binary in (fallback, tools / "xcodegen"):
                with self.subTest(binary=binary):
                    executable(binary, "echo 'Version: 2.49.0'")
                    result = subprocess.run(["bash", str(helper)], cwd=ROOT, env=env,
                                            capture_output=True, text=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    path = Path(result.stdout.strip())
                    self.assertTrue(path.is_absolute())
                    self.assertTrue(path.samefile(binary))
                    subprocess.run([path, "generate"], cwd=ROOT / "apps/apple", check=True, capture_output=True)


class AndroidAudit(unittest.TestCase):
    inventory = {"format_version": 1, "packages": [
        {"group": "example", "name": "fixture", "version": "1.2.3", "id": "example:fixture:1.2.3"}
    ]}

    def test_requires_an_exact_nonempty_inventory(self):
        for invalid in [{}, {"format_version": 1, "packages": []},
                        {"format_version": 1, "packages": [{"group": "example"}]}]:
            with self.assertRaises(ValueError):
                ANDROID_AUDIT.coordinates(invalid)
        identifiers, queries = ANDROID_AUDIT.coordinates(self.inventory)
        self.assertEqual(identifiers, ["example:fixture:1.2.3"])
        self.assertEqual(queries, [{"package": {"ecosystem": "Maven", "name": "example:fixture"},
                                    "version": "1.2.3"}])

    def test_rejects_missing_or_error_results(self):
        for response in [{}, {"results": []}, {"results": [{"error": "unavailable"}]},
                         {"results": [{"vulns": [{}]}]}]:
            with self.assertRaises(ValueError):
                ANDROID_AUDIT.audit(self.inventory, lambda _: response)
        self.assertEqual(ANDROID_AUDIT.audit(self.inventory, lambda _: {"results": [{}]}),
                         {"example:fixture:1.2.3": set()})

    def test_pagination_requires_string_or_null_even_for_falsey_values(self):
        for token in (0, False, [], {}, 1):
            with self.subTest(token=token), self.assertRaisesRegex(ValueError, "pagination"):
                ANDROID_AUDIT.audit(self.inventory, lambda _: {"results": [{"next_page_token": token}]})
        for token in (None, ""):
            result = ANDROID_AUDIT.audit(self.inventory, lambda _: {"results": [{"next_page_token": token}]})
            self.assertEqual(result, {"example:fixture:1.2.3": set()})

    def test_preserves_advisories_across_pagination(self):
        inventory = {"format_version": 1, "packages": [
            {"group": "example", "name": "a", "version": "1", "id": "example:a:1"},
            {"group": "example", "name": "b", "version": "2", "id": "example:b:2"},
        ]}
        requests = []
        def query(queries):
            requests.append(queries)
            if len(requests) == 1:
                return {"results": [{"vulns": [{"id": "A1"}]},
                                    {"vulns": [{"id": "B1"}], "next_page_token": "next"}]}
            return {"results": [{"vulns": [{"id": "B2"}]}]}
        self.assertEqual(ANDROID_AUDIT.audit(inventory, query),
                         {"example:a:1": {"A1"}, "example:b:2": {"B1", "B2"}})
        self.assertEqual(requests[1:], [[{"package": {"ecosystem": "Maven", "name": "example:b"},
                                         "version": "2", "page_token": "next"}]])


class TestResults(unittest.TestCase):
    def test_junit_rejects_empty_failed_and_all_skipped(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            for content in ["<testsuite/>", '<testsuite><testcase><failure/></testcase></testsuite>',
                            '<testsuite><testcase><skipped/></testcase></testsuite>']:
                (path / "TEST.xml").write_text(content)
                with self.assertRaises(ValueError):
                    RESULTS.junit_counts(path)
            (path / "TEST.xml").write_text('<testsuites><testsuite><testcase/></testsuite></testsuites>')
            self.assertEqual(RESULTS.junit_counts(path), 1)

    def test_xctest_requires_actual_success(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "summary.json"
            for value in [{}, {"passedTests": 0}, {"passedTests": 1, "failedTests": 1},
                          {"passedTests": 1, "result": "Failed"}]:
                path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    RESULTS.xctest_counts(path)
            path.write_text(json.dumps({"passedTests": 2, "failedTests": 0, "result": "Passed"}))
            self.assertEqual(RESULTS.xctest_counts(path), 2)


class SimulatorSelection(unittest.TestCase):
    def test_uses_available_runtime_and_numeric_version_order(self):
        def runtime(version, available=True):
            return {"identifier": "com.apple.CoreSimulator.SimRuntime.iOS-" + version,
                    "version": version, "isAvailable": available}
        result = SIMULATOR.select_runtime([runtime("18.9"), runtime("18.10"), runtime("27.0", False)], "iOS")
        self.assertEqual(result["version"], "18.10")
        with self.assertRaises(ValueError):
            SIMULATOR.select_runtime([runtime("18.0")], "tvOS")

    def test_device_must_match_runtime_and_requested_family(self):
        devices = [{"name": "iPhone 16", "identifier": "phone"}, {"name": "iPad (A16)", "identifier": "pad"}]
        runtime = {"name": "iOS fixture", "supportedDeviceTypes": [devices[1]]}
        with self.assertRaises(ValueError):
            SIMULATOR.select_device_type(devices, runtime, "iPhone")
        self.assertEqual(SIMULATOR.select_device_type(devices, runtime, "iPad")["identifier"], "pad")


if __name__ == "__main__":
    unittest.main()
