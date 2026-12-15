"""Regression tests for CI's no-tests and isolated Simulator failure modes."""

import importlib.util
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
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


def workflow_job(workflow, name):
    return re.split(r"\n  \S", workflow.split(f"\n  {name}:\n", 1)[1])[0]


class SourceToolchain(unittest.TestCase):
    ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
    release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")

    def test_selected_checkout_supplies_ci_and_release_toolchain(self):
        plan = workflow_job(self.ci, "plan")
        self.assertLess(plan.index("ref: ${{ inputs.ref }}"), plan.index("id: rust"))
        self.assertNotIn("rustup toolchain install", plan)
        self.assertIn("rust_toolchain: ${{ steps.rust.outputs.channel }}", plan)
        self.assertIn("value: ${{ jobs.plan.outputs.rust_toolchain }}", self.ci)
        self.assertIn("ref: ${{ needs.prepare.outputs.sha }}", workflow_job(self.release, "checks"))
        for workflow, dependency, jobs in (
            (self.ci, "plan", ["quality", "desktop", "apple-simulator",
                                 "apple-device", "android", "android-emulator"]),
            (self.release, "checks", ["desktop", "android", "source", "publish"]),
        ):
            self.assertNotIn("RUSTUP_TOOLCHAIN:", workflow.split("\njobs:\n")[0])
            for name in jobs:
                with self.subTest(dependency=dependency, job=name):
                    job = workflow_job(workflow, name)
                    self.assertIn("      RUSTUP_TOOLCHAIN: ${{ needs." + dependency + ".outputs.rust_toolchain }}",
                                  job.split("    steps:\n")[0])

    def test_resolver_and_android_setup_use_fixture_pin_without_installing(self):
        step = workflow_job(self.ci, "plan").split("        id: rust\n        run: |\n", 1)[1]
        command = textwrap.dedent(step.split("\n      - ", 1)[0])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = root / "scripts/ci/github-android-setup.sh"
            script.parent.mkdir(parents=True)
            script.symlink_to(ROOT / "scripts/ci/github-android-setup.sh")
            (root / "python3").symlink_to(sys.executable)
            for name, body in (("rustup", 'echo "$@"'), ("sdkmanager", "exit 0")):
                stub = root / name
                stub.write_text("#!/bin/sh\n" + body + "\n", encoding="utf-8")
                stub.chmod(0o755)
            env = {"PATH": f"{root}:/usr/bin:/bin", "GITHUB_ENV": str(root / "env"),
                   "GITHUB_OUTPUT": str(root / "output")}

            def run(*args, **extra):
                return subprocess.run(["bash", "-e", *args], env=dict(env, **extra),
                                      cwd=root, capture_output=True, text=True)

            pin = root / "rust-toolchain.toml"
            for invalid in ("stable", "1.90", "1.90.0\nother=value", 123):
                with self.subTest(invalid=invalid):
                    pin.write_text(f"[toolchain]\nchannel = {json.dumps(invalid)}\n", encoding="utf-8")
                    self.assertNotEqual(run("-c", command).returncode, 0)
                    self.assertNotEqual(run(script).returncode, 0)
                    self.assertFalse((root / "env").exists())
                    self.assertFalse((root / "output").exists())
            pin.write_text("[toolchain]\nchannel = '1.89.2' # selected source\n", encoding="utf-8")
            result = run("-c", command)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / "output").read_text(), "channel=1.89.2\n")
            for override in ("", "1.90.0"):
                result = run(script, RUSTUP_TOOLCHAIN=override)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), f"toolchain install {override or '1.89.2'} --profile minimal "
                                 "--target aarch64-linux-android --target x86_64-linux-android")


class WorkflowQueues(unittest.TestCase):
    def test_full_ci_override_and_fast_job_boundaries(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        plan = workflow_job(ci, "plan")
        self.assertIn("!contains(github.event.pull_request.labels.*.name, 'full-ci')", plan)
        self.assertIn('if [[ -n "$PR_BASE" ]]', plan)
        desktop = workflow_job(ci, "desktop")
        self.assertEqual(desktop.count("if: needs.plan.outputs.fast == 'false'"), 3)
        self.assertIn("if: matrix.media\n        run: bash scripts/ci/github-media.sh", desktop)
        self.assertIn("needs.plan.outputs.fast == 'false'", workflow_job(ci, "apple-device"))
        self.assertIn("fromJSON(needs.plan.outputs.android_apis)", workflow_job(ci, "android-emulator"))
        self.assertIn("python3 scripts/android-credits.py --check", workflow_job(ci, "android"))
        self.assertIn("needs: [dependency-audit, plan, quality, desktop, apple-simulator, apple-device, "
                      "android, android-emulator]", workflow_job(ci, "required"))

    def test_release_downloads_require_matching_digests(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        downloads = re.findall(r"actions/download-artifact@(\w+).*?\n        with:\n((?:          [^\n]+\n)+)", release)
        self.assertEqual(len(downloads), 2)
        for pin, inputs in downloads:
            self.assertRegex(pin, r"^[0-9a-f]{40}$")
            self.assertIn("          digest-mismatch: error\n", inputs)
        self.assertIn("pattern: release-*", downloads[0][1])
        self.assertIn("name: android-signing-identity", downloads[1][1])

    def previous_commit_binding(self, block, indent, inherited=None):
        # Inspect only the direct env mapping. Reject unsupported forms rather
        # than treating an unrecognized override as an inherited value.
        lines = iter(block.splitlines())
        for line in lines:
            if not re.match(" " * indent + r"""["']?env["']?\s*:""", line):
                continue
            self.assertEqual(line.strip(), "env:")
            for entry in lines:
                if not entry.strip() or entry.lstrip().startswith("#"):
                    continue
                if not entry.startswith(" " * (indent + 1)):
                    break
                key, separator, value = entry.strip().partition(":")
                self.assertTrue(separator, entry)
                self.assertNotEqual(key, "<<")
                if key.strip().strip("\"'") == "PREVIOUS_COMMIT":
                    return value.strip()
            break
        return inherited

    def assert_release_stamps(self, release):
        self.assertIn("previous_commit: ${{ steps.version.outputs.previous_commit }}",
                      workflow_job(release, "prepare"))
        command = "version.py --root . stamp"
        self.assertEqual(release.count(command), 4)
        for name in ("desktop", "android", "source", "publish"):
            job, steps = workflow_job(release, name).split("    steps:\n", 1)
            binding = self.previous_commit_binding(job, 4)
            stamps = [step for step in re.split(r"(?m)^      - ", steps) if command in step]
            self.assertEqual(len(stamps), 1, name)
            step = "        " + stamps[0]
            effective = self.previous_commit_binding(step, 8, binding)
            self.assertEqual(effective, "${{ needs.prepare.outputs.previous_commit }}", f"{name} PREVIOUS_COMMIT")
            stamp = next(line for line in step.splitlines() if command in line)
            self.assertIn('--previous-tag "$PREVIOUS_TAG" --previous-commit "$PREVIOUS_COMMIT"', stamp)

    def test_all_release_stamps_include_the_baseline_commit(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assert_release_stamps(release)

    def test_stamp_cannot_clear_the_inherited_baseline(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        stamps = list(re.finditer(r"(?m)^      - name: Stamp .*\n", release))
        self.assertEqual(len(stamps), 4)
        for stamp in stamps:
            with self.subTest(step=stamp[0]):
                prefix = release[:stamp.end()] + "        env:\n          PREVIOUS_COMMIT: "
                suffix = "\n" + release[stamp.end():]
                self.assert_release_stamps(prefix + "${{ needs.prepare.outputs.previous_commit }}" + suffix)
                with self.assertRaisesRegex(AssertionError, "PREVIOUS_COMMIT"):
                    self.assert_release_stamps(prefix + "''" + suffix)

    def test_android_release_environment_is_limited_to_main_after_checks(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        job = workflow_job(release, "android")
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
        job = workflow_job(ci, "apple-simulator")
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
        item = (workflows / "triage-item.yml").read_text(encoding="utf-8")
        # Matching the literal pre-rollout group protects against both a stale
        # catalog write and an in-flight label deletion by the old workflow.
        legacy_lock = "cinlum-maintainer-triage"
        catalog = workflow_job(triage, "catalog")
        self.assertIn("    needs: select\n", catalog)
        self.assertNotIn("always()", catalog)
        self.assertNotIn("!cancelled()", catalog)
        self.assertIn(f"    concurrency:\n      group: {legacy_lock}\n", catalog)
        self.assertIn("run: python3 scripts/github_triage.py --sync-labels", catalog)
        item_lock = "cinlum-maintainer-triage-${{ matrix.number }}"
        channel = "release-${{ github.event_name == 'schedule' && 'nightly' || inputs.channel }}"
        publication = "cinlum-release-publication"
        for text, job, groups in ((release, "publish", [channel, publication]),
                                  (finalizer, "finalize", [publication]),
                                  (triage, "triage", [legacy_lock, item_lock]),
                                  (item, "reconcile", [legacy_lock])):
            with self.subTest(job=job):
                # Match the entire mapping, including indentation, so an extra
                # key or a changed cancellation policy also fails the gate.
                blocks = re.findall(r"(?m)^( *)concurrency:\n((?:\1  [^\n]+\n)+)", text)
                expected = []
                for group in groups:
                    indent = "" if group == channel else "    "
                    fields = [f"group: {group}", "cancel-in-progress: false"]
                    if group != item_lock:
                        fields.append("queue: max")
                    expected.append((indent, "".join(f"{indent}  {field}\n" for field in fields)))
                self.assertEqual(blocks, expected)
                self.assertEqual(len(re.findall(r"(?m)^ *[\"']?queue[\"']? *:", text)),
                                 sum(group != item_lock for group in groups))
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


class AppleBuildReuse(unittest.TestCase):
    def test_only_second_ios_family_reuses_native_build(self):
        # Exercise the build portion without starting a simulator or installing tools.
        script = (ROOT / "scripts/ci/github-apple.sh").read_text().split("args=(", 1)[0]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ci = root / "scripts/ci"
            ci.mkdir(parents=True)
            (root / "apps/apple").mkdir(parents=True)
            (ci / "github-apple.sh").write_text(script)
            (ci / "github-xcodegen.sh").write_text("echo xcodegen")
            (root / "scripts/check-home-loading.sh").write_text("echo home")
            for tool in ("git", "xcrun", "rustc", "rustup", "cargo", "uname", "xcodegen", "xcodebuild"):
                stub = root / tool
                stub.write_text("#!/bin/sh\n" + ("echo arm64" if tool == "uname" else 'echo "$0 $@"') + "\n")
                stub.chmod(0o755)
            output = root / "outputs"

            def run(platform, mode, family, ready=""):
                env = {"PATH": f"{root}:/usr/bin:/bin", "GITHUB_OUTPUT": str(output),
                       "CINLUM_REUSE_IOS_SIM": ready}
                return subprocess.check_output(["bash", ci / "github-apple.sh", platform, mode, family],
                                               text=True, env=env)

            first = run("iOS", "simulator", "iPhone")
            self.assertIn("home", first)
            self.assertIn("cargo rustc", first)
            self.assertEqual(output.read_text(), "ios_sim_ready=true\n")
            self.assertNotIn("cargo ", run("iOS", "simulator", "iPad", "true"))
            self.assertIn("cargo rustc", run("iOS", "simulator", "iPad"))
            self.assertIn("cargo rustc", run("tvOS", "simulator", "AppleTV", "true"))
            self.assertIn("cargo rustc", run("iOS", "device", "device", "true"))


if __name__ == "__main__":
    unittest.main()
