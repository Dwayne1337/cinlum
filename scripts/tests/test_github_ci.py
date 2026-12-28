"""Regression tests for CI's no-tests and isolated Simulator failure modes."""

import hashlib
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
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts/ci" / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


sys.path.insert(0, str(ROOT / "scripts/ci"))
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
            (self.ci, "plan", ["quality", "desktop", "desktop-package", "ios-build", "ios-tests", "apple-simulator",
                                 "apple-device", "android", "android-emulator"]),
            (self.release, "prepare", ["desktop", "source"]),
            (self.release, "checks", ["android", "publish"]),
        ):
            self.assertNotIn("RUSTUP_TOOLCHAIN:", workflow.split("\njobs:\n")[0])
            for name in jobs:
                with self.subTest(dependency=dependency, job=name):
                    job = workflow_job(workflow, name)
                    self.assertIn("      RUSTUP_TOOLCHAIN: ${{ needs." + dependency + ".outputs.rust_toolchain }}",
                                  job.split("    steps:\n")[0])

    def test_unsigned_packaging_overlaps_checks_but_publication_waits(self):
        prepare = workflow_job(self.release, "prepare")
        self.assertIn("rust_toolchain: ${{ steps.rust.outputs.channel }}", prepare)
        self.assertIn("CANDIDATE: ${{ steps.version.outputs.commit }}", prepare)
        self.assertIn('os.environ["CANDIDATE"] + ":rust-toolchain.toml"', prepare)
        for name in ("desktop", "source"):
            job = workflow_job(self.release, name)
            self.assertIn("    needs: prepare\n    if: needs.prepare.outputs.should_release == 'true'", job)
            self.assertNotIn("needs.checks", job)
            self.assertIn("ref: ${{ needs.prepare.outputs.sha }}", job)
        self.assertIn("&& needs.prepare.outputs.has_desktop == 'true'", workflow_job(self.release, "desktop"))
        publish = workflow_job(self.release, "publish")
        self.assertIn("needs: [prepare, checks, desktop, android, source]", publish)
        self.assertIn("needs.checks.result == 'success'", publish)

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
        ci = SourceToolchain.ci
        plan = workflow_job(ci, "plan")
        self.assertIn("!contains(github.event.pull_request.labels.*.name, 'full-ci')", plan)
        self.assertIn('if [[ -n "$PR_BASE" ]]', plan)
        desktop = workflow_job(ci, "desktop")
        package = workflow_job(ci, "desktop-package")
        self.assertIn("needs: plan\n", package)
        self.assertIn("if: needs.plan.outputs.has_desktop == 'true' && needs.plan.outputs.fast == 'false'", package)
        self.assertIn("fromJSON(needs.plan.outputs.desktop_matrix)", package)
        self.assertIn("Build and verify Unix release bundle", package)
        self.assertIn("Build and verify Windows release bundle", package)
        self.assertNotIn("Build and verify", desktop)
        self.assertIn("brew install mpv ffmpeg &", desktop)
        self.assertLess(desktop.index('wait "$media_pid"\n'), desktop.index("bash scripts/ci/github-media.sh"))
        self.assertIn("if: matrix.media\n        run: bash scripts/ci/github-media.sh", desktop)
        self.assertIn("needs.plan.outputs.has_apple_device == 'true'", workflow_job(ci, "apple-device"))
        self.assertIn("fromJSON(needs.plan.outputs.android_apis)", workflow_job(ci, "android-emulator"))
        self.assertIn("python3 scripts/android-credits.py --check", workflow_job(ci, "android"))
        self.assertIn("needs: [dependency-audit, plan, quality, desktop, desktop-package, ios-build, ios-tests, apple-simulator, apple-device, "
                      "android, android-emulator]", workflow_job(ci, "required"))

    def test_desktop_checks_propagate_brew_and_cargo_failures(self):
        job = workflow_job(SourceToolchain.ci, "desktop")
        step = job.split("      - name: Run workspace tests and Clippy", 1)[1].split("\n      - ", 1)[0]
        command = textwrap.dedent(step.split("        run: |\n", 1)[1])
        stubs = """
            brew() { echo installing; return "$BREW_STATUS"; }
            cargo() { echo "$1"; return "$CARGO_STATUS"; }
        """
        for install, brew, cargo, expected in (
            ("true", 0, 0, 0), ("true", 17, 0, 17), ("true", 0, 19, 19), ("false", 17, 0, 0),
        ):
            with self.subTest(install=install, brew=brew, cargo=cargo):
                result = subprocess.run(["bash", "-eo", "pipefail", "-c", stubs + command],
                                        env={**os.environ, "INSTALL_MEDIA": install, "BREW_STATUS": str(brew),
                                             "CARGO_STATUS": str(cargo)}, text=True, capture_output=True)
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual("installing" in result.stdout, install == "true")
                self.assertEqual("clippy" in result.stdout, cargo == 0)

    def test_playback_reuses_workspace_features_and_selects_desktop_binary(self):
        desktop = workflow_job(SourceToolchain.ci, "desktop")
        self.assertIn('"cargo", "test", "--locked", "--profile", "ci", "--workspace",', desktop)
        self.assertIn('"--bin", "cinlum", "--", "--ignored", "--exact"', desktop)
        media = (ROOT / "scripts/ci/github-media.sh").read_text()
        self.assertIn('cargo test --workspace --bin cinlum --locked --profile ci "$test_name"', media)
        self.assertIn("--ignored --exact --test-threads=1", media)

    def test_ci_skips_pushes_and_limits_shared_cache_writes(self):
        ci = SourceToolchain.ci
        triggers = ci.split("permissions:", 1)[0]
        self.assertNotIn("  push:", triggers)
        for event in ("pull_request", "workflow_dispatch", "workflow_call"):
            self.assertIn(f"  {event}:", triggers)
        self.assertIn("github.ref == 'refs/heads/main' &&", ci)
        self.assertIn("github.event_name == 'workflow_dispatch' && !inputs.ref", ci)
        self.assertIn("github.event_name == 'schedule' && inputs.ref == github.sha", ci)
        self.assertNotIn("'push'", ci)

    def test_desktop_bundles_share_only_the_release_profile_cache(self):
        ci = SourceToolchain.ci
        release = SourceToolchain.release
        # A shared key omits the job suffix. Tests keep their job-specific key.
        key = "shared-key: desktop-${{ matrix.runner }}"
        self.assertIn(key, workflow_job(ci, "desktop-package"))
        self.assertIn(f"{key}\n          save-if: 'false'", workflow_job(release, "desktop"))
        self.assertNotIn("shared-key:", workflow_job(ci, "desktop"))

    def test_release_packaging_consumes_ci_caches_without_publishing_them(self):
        ci = SourceToolchain.ci
        release = SourceToolchain.release
        key = "key: desktop-${{ matrix.runner }}"
        self.assertIn(f"\n          {key}\n", workflow_job(ci, "desktop"))
        self.assertIn("\n          key: android-all-abis\n", workflow_job(ci, "android"))
        build = workflow_job(release, "android-build")
        self.assertIn("shared-key: android-all-abis-android\n          save-if: 'false'", build)
        self.assertIn("cache-read-only: true", build)
        self.assertIn("uses: ./.github/workflows/ci.yml", workflow_job(release, "checks"))
        for step in re.split(r"(?m)^      - ", ci):
            if "uses: actions/cache/save@" in step:
                self.assertIn("env.SAVE_MAIN_CACHE == 'true'", step)
        device = workflow_job(ci, "apple-device")
        self.assertNotIn("matrix:", device)
        for platform in ("iOS", "tvOS"):
            self.assertIn(f"run: bash scripts/ci/github-apple.sh {platform} device", device)

    def test_release_downloads_require_matching_digests(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        downloads = re.findall(r"actions/download-artifact@(\w+).*?\n        with:\n((?:          [^\n]+\n)+)", release)
        self.assertEqual(len(downloads), 3)
        for pin, inputs in downloads:
            self.assertRegex(pin, r"^[0-9a-f]{40}$")
            self.assertIn("          digest-mismatch: error\n", inputs)
        self.assertIn("artifact-ids: ${{ needs.android-build.outputs.artifact }}", downloads[0][1])
        self.assertIn("pattern: release-*", downloads[1][1])
        self.assertIn("name: android-signing-identity", downloads[2][1])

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
        self.assertEqual(release.count(command), 5)
        for name in ("desktop", "android-build", "android", "source", "publish"):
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
        self.assertEqual(len(stamps), 5)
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
        build = workflow_job(release, "android-build")
        self.assertIn("    needs: prepare\n", build)
        self.assertIn("needs.prepare.outputs.should_release == 'true'", build)
        self.assertIn("needs.prepare.outputs.has_android == 'true'", build)
        self.assertIn("ref: ${{ needs.prepare.outputs.sha }}", build)
        self.assertIn("./gradlew --no-daemon :app:assembleRelease", build)
        self.assertNotIn("secrets.", build)
        self.assertNotIn("environment:", build)
        self.assertIn("    needs: [prepare, checks, android-build]", job)
        self.assertIn("    if: github.ref == 'refs/heads/main' && needs.prepare.outputs.has_android == 'true'", job)
        self.assertIn("    environment: android-release", job)
        self.assertNotIn("gradlew", job)
        self.assertIn("needs.android-build.outputs.sha256", job)
        self.assertLess(job.index("sha256sum"), job.index("secrets.ANDROID_"))
        self.assertIn('apksigner" sign', job)
        self.assertIn("android_signing.py inspect-apk", job)
        self.assertEqual(job.count("secrets.ANDROID_"), 4)
        self.assertEqual(release.count("secrets.ANDROID_"), 4)

    def test_release_credentials_are_limited_to_their_steps(self):
        release = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        prepare = workflow_job(release, "prepare")
        self.assertIn("github.event_name == 'schedule' && steps.version.outputs.should_release == 'true'", prepare)
        self.assertIn("steps.access.outputs.paused != 'true'", prepare)
        self.assertIn("secrets.NIGHTLY_VARIABLES_READ_TOKEN", prepare)
        self.assertEqual(release.count("secrets.RELEASE_TAG_TOKEN"), 1)
        publication = workflow_job(release, "publish").split("Draft, attach, verify and optionally publish")[1]
        self.assertIn("secrets.RELEASE_TAG_TOKEN", publication)
        self.assertIn("secrets.NIGHTLY_VARIABLES_READ_TOKEN", publication)

    def test_android_inventory_queue_rechecks_main_before_submission(self):
        workflow = (ROOT / ".github/workflows/android-dependencies.yml").read_text(encoding="utf-8")
        self.assertIn("\nconcurrency:\n  group: android-dependency-graph\n"
                      "  cancel-in-progress: false\n  queue: max\n\n", workflow)
        release = SourceToolchain.release
        inventory = workflow_job(release, "android-dependencies")
        self.assertIn("needs: [prepare, checks]", inventory)
        self.assertIn("github.event_name == 'schedule' && needs.prepare.outputs.sha == github.sha", inventory)
        self.assertIn("uses: ./.github/workflows/android-dependencies.yml", inventory)
        self.assertIn("github.event.workflow_run.event == 'workflow_dispatch'", workflow)
        self.assertIn('-f event=workflow_dispatch -f branch=main -f head_sha="$SOURCE_SHA" -f status=success', workflow)
        prepare, submit = workflow.split("      - name: Submit exact main snapshot")
        for stage in (prepare, submit):
            self.assertIn('git/ref/heads/main" --jq \'.object.sha\'', stage)
            self.assertIn('if [[ "$SOURCE_SHA" != "$current_main" ]]; then', stage)
        self.assertLess(submit.index('exit 0'), submit.index('gh api --method POST'))

    def test_tvos_icon_regression_runs_on_macos(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        job = workflow_job(ci, "apple-simulator")
        self.assertIn("    runs-on: macos-", job)
        self.assertIn("        run: |\n"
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
    def test_cached_generator_archive_is_verified_before_extraction(self):
        helper = (ROOT / "scripts/ci/github-xcodegen.sh").read_text()
        pin = re.search(r"(?m)^sha256=([0-9a-f]{64})$", helper)[1]
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            ci = root / "scripts/ci"
            ci.mkdir(parents=True)
            tools = root / "relative tools"
            folder = tools / "cinlum-xcodegen"
            folder.mkdir(parents=True)
            fixture = b"fixture"
            digest = hashlib.sha256(fixture).hexdigest()
            archive = folder / f"xcodegen-{digest}.zip"
            script = ci / "github-xcodegen.sh"
            script.write_text(helper.replace(pin, digest))
            (tools / "curl").write_text("#!/bin/sh\nexit 1\n")
            (tools / "unzip").write_text(
                "#!/bin/sh\nmkdir -p xcodegen/bin\n"
                "echo '#!/bin/sh' > xcodegen/bin/xcodegen\n"
                "echo 'echo Version: 2.49.0' >> xcodegen/bin/xcodegen\nchmod +x xcodegen/bin/xcodegen\n")
            for tool in ("curl", "unzip"):
                (tools / tool).chmod(0o755)
            env = {"PATH": f"{tools}:/usr/bin:/bin", "RUNNER_TEMP": tools.name}
            archive.write_bytes(b"corrupt")
            result = subprocess.run(["bash", script], env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((folder / "xcodegen").exists())
            archive.write_bytes(fixture)
            result = subprocess.run(["bash", script], env=env, capture_output=True, text=True, check=True)
            path = Path(result.stdout.strip())
            self.assertTrue(path.is_absolute())
            self.assertTrue(path.samefile(folder / "xcodegen/bin/xcodegen"))


class AppleCodecCache(unittest.TestCase):
    def test_cached_outputs_bind_to_sdk_architecture_and_package_binaries(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            env = dict(BUILT_PRODUCTS_DIR=temporary, DERIVED_FILE_DIR=temporary, ARCHS="arm64",
                       PLATFORM_NAME="iphoneos", CINLUM_CODEC_CACHE=str(root / "cache"))
            with patch.dict(os.environ, env):
                codecs = load("../apple-codecs")
                for name in ("Libavcodec", "Libavformat"):
                    binary = root / (name + ".framework") / name
                    binary.parent.mkdir()
                    binary.write_bytes(b"MPVKit")
                cache = codecs.cache_directory()
                for key, value in (("PLATFORM_NAME", "iphonesimulator"), ("ARCHS", "x86_64"),
                                   ("SDK_PRODUCT_BUILD_VERSION", "different")):
                    with patch.dict(os.environ, {key: value}):
                        self.assertNotEqual(cache, codecs.cache_directory())
                binary.write_bytes(b"changed")
                self.assertNotEqual(cache, codecs.cache_directory())
                self.assertFalse(codecs.restore(cache))
                cache.mkdir(parents=True)
                codecs.ROOT.mkdir()
                for name in codecs.OUTPUTS:
                    (cache / name).write_bytes(name.encode())
                manifest = {name: codecs.digest(cache / name) for name in codecs.OUTPUTS}
                (cache / "sha256.json").write_text(json.dumps(manifest))
                self.assertTrue(codecs.restore(cache))
                self.assertEqual({name: codecs.digest(codecs.ROOT / name) for name in codecs.OUTPUTS}, manifest)
                (cache / codecs.OUTPUTS[0]).write_bytes(b"corrupt")
                with self.assertRaises(RuntimeError):
                    codecs.restore(cache)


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

    def test_rejects_boolean_inventory_version(self):
        with self.assertRaises(ValueError):
            ANDROID_AUDIT.coordinates({**self.inventory, "format_version": True})

    def test_rejects_dynamic_maven_versions(self):
        for version in ("1.+", "latest.release", "latest.integration", "[1,2)"):
            package = {**self.inventory["packages"][0], "version": version, "id": f"example:fixture:{version}"}
            with self.subTest(version=version), self.assertRaises(ValueError):
                ANDROID_AUDIT.coordinates({**self.inventory, "packages": [package]})

    def test_request_batch_reraises_last_failure_after_retries(self):
        failures = [TimeoutError(message) for message in ("first", "second", "last")]
        _, queries = ANDROID_AUDIT.coordinates(self.inventory)
        with patch("urllib.request.urlopen", side_effect=failures) as request, patch("time.sleep") as sleep:
            with self.assertRaises(TimeoutError) as error:
                ANDROID_AUDIT.request_batch(queries)
        self.assertIs(error.exception, failures[-1])
        self.assertEqual(request.call_count, 3)
        self.assertEqual(sleep.call_count, 2)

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

    def test_passing_junit_report_cannot_hide_a_runner_error(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            (path / "passed.xml").write_text('<testsuite errors="0"><testcase/></testsuite>')
            for failed in ('<testsuite errors="1"/>', '<testsuites failures="1"/>',
                           '<testsuites><testsuite><error/></testsuite></testsuites>'):
                with self.subTest(failed=failed), self.assertRaisesRegex(ValueError, "JUnit suite"):
                    (path / "device.xml").write_text(failed)
                    RESULTS.junit_counts(path)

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

    def test_prefers_general_runtime_when_versions_match(self):
        prefix = "com.apple.CoreSimulator.SimRuntime.iOS-27-2"
        general = {"identifier": prefix, "version": "27.2", "isAvailable": True,
                   "supportedDeviceTypes": [{"identifier": "phone"}, {"identifier": "pad"}]}
        specialized = {**general, "identifier": prefix + "-iPhone19-4",
                       "supportedDeviceTypes": [{"identifier": "duo"}]}
        for choices in ([specialized, general], [general, specialized]):
            self.assertEqual(SIMULATOR.select_runtime(choices, "iOS"), general)

    def test_device_must_match_runtime_and_requested_family(self):
        devices = [{"name": "iPhone 16", "identifier": "phone"}, {"name": "iPad (A16)", "identifier": "pad"}]
        runtime = {"name": "iOS fixture", "supportedDeviceTypes": [devices[1]]}
        with self.assertRaises(ValueError):
            SIMULATOR.select_device_type(devices, runtime, "iPhone")
        self.assertEqual(SIMULATOR.select_device_type(devices, runtime, "iPad")["identifier"], "pad")


class AppleSimulatorJobs(unittest.TestCase):
    def test_simulator_families_use_separate_runners_and_artifacts(self):
        build = workflow_job(SourceToolchain.ci, "ios-build")
        job = workflow_job(SourceToolchain.ci, "ios-tests")
        self.assertIn("needs: [plan, ios-build]", job)
        self.assertIn("fail-fast: false", job)
        self.assertIn("family: [iPhone, iPad]", job)
        self.assertIn("CINLUM_TEST_FAMILY: ${{ matrix.family }}", job)
        self.assertIn("APPLE_JOB: iOS-${{ matrix.family }}", job)
        self.assertIn("artifact-ids: ${{ needs.ios-build.outputs.products }}", job)
        self.assertIn("digest-mismatch: error", job)
        self.assertIn("products: ${{ steps.upload.outputs.artifact-id }}", build)
        self.assertIn("if-no-files-found: error", build)
        self.assertIn("bash scripts/ci/github-apple.sh iOS simulator build", build)
        self.assertIn("CINLUM_IOS_TEST_ONLY: ${{ needs.ios-build.outputs.legacy != 'true' }}", job)
        self.assertEqual(job.count("bash scripts/ci/github-apple.sh"), 1)
        self.assertNotIn("continue-on-error", build + job)

    def test_only_a_single_xcode_launch_timeout_retries_on_a_new_simulator(self):
        failure = {"targetName": "Cinlum-iOSUITests", "failureText": (
            "Failed to launch <XCUIApplicationImpl: com.cinlum.ios> via Xcode: "
            "Timed out while launching application via Xcode.")}
        timeout = {"result": "Failed", "failedTests": 1, "testFailures": [failure]}
        passed = {"result": "Passed", "passedTests": 2, "failedTests": 0}
        assertion = {**timeout, "testFailures": [{**failure, "failureText": "XCTAssertTrue failed"}]}
        query = {**timeout, "testFailures": [{**failure, "failureText":
                 "Failed to get matching snapshots: Timed out while evaluating UI query."}]}
        mixed = {**timeout, "failedTests": 2, "testFailures": [failure, *assertion["testFailures"]]}
        cases = [
            (timeout, passed, 0, 2),
            (timeout, timeout, 65, 2),
            (assertion, passed, 65, 1),
            (mixed, passed, 65, 1),
            (query, passed, 65, 1),
            (timeout, {**passed, "passedTests": 0}, 1, 2),
        ]
        for first, second, expected, attempts in cases:
            with self.subTest(first=first, second=second), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                ci = root / "scripts/ci"
                ci.mkdir(parents=True)
                (ci / "github-xcodegen.sh").write_text("echo xcodegen")
                for name in ("github-apple.sh", "github-test-results.py"):
                    (ci / name).write_text((ROOT / "scripts/ci" / name).read_text())
                (ci / "github-simulator.py").write_text(
                    "import pathlib\nprint('second' if pathlib.Path('first-run').exists() else 'first')\n")
                products = root / "Build/Products"
                products.mkdir(parents=True)
                (products / "Cinlum.xctestrun").touch()
                (root / "python3").symlink_to(sys.executable)
                for name, script in {
                    "uname": "echo arm64",
                    "rustup": 'echo "$PWD/rustc"',
                    "rustc": "echo rustc",
                    "git": "echo HEAD",
                    "cargo": "exit 0",
                    "xcodegen": "exit 0",
                    "xcodebuild": """
                        echo "$*"
                        case "$*" in
                          *build-for-testing*) exit 0 ;;
                          *id=first*) touch first-run; echo "$FIRST" > summary; exit 65 ;;
                          *id=second*) echo "$SECOND" > summary; exit "$SECOND_STATUS" ;;
                        esac
                    """,
                    "xcrun": """
                        case "$1 $2" in
                          "xcresulttool get") cat summary ;;
                          "simctl delete") echo "$3" >> deleted ;;
                        esac
                    """,
                }.items():
                    (root / name).write_text("#!/bin/sh\n" + textwrap.dedent(script))
                    (root / name).chmod(0o755)
                env = {"PATH": f"{root}:/usr/bin:/bin",
                       "CINLUM_APPLE_DERIVED_DATA": str(root), "FIRST": json.dumps(first),
                       "SECOND": json.dumps(second), "SECOND_STATUS": "65" if second == timeout else "0"}
                result = subprocess.run(["bash", ci / "github-apple.sh", "iOS", "simulator", "iPad"],
                                        text=True, capture_output=True, env=env)
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
                self.assertEqual((root / "deleted").read_text().splitlines(), ["first", "second"][:attempts])
                self.assertEqual(len(list(root.rglob("test-summary.json"))), attempts)
                self.assertEqual(result.stdout.count("test-without-building"), attempts)

    def test_one_build_supplies_two_independent_simulator_results(self):
        # Exercise the full shell flow with fake tools and no Simulator.
        script = (ROOT / "scripts/ci/github-apple.sh").read_text()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ci = root / "scripts/ci"
            ci.mkdir(parents=True)
            (root / "apps/apple").mkdir(parents=True)
            (ci / "github-apple.sh").write_text(script)
            (ci / "github-ios-products.sh").write_text((ROOT / "scripts/ci/github-ios-products.sh").read_text())
            (ci / "github-xcodegen.sh").write_text("echo xcodegen")
            (root / "scripts/check-home-loading.sh").write_text("echo home")
            for tool in ("git", "xcrun", "rustc", "rustup", "cargo", "uname", "xcodegen", "xcodebuild"):
                stub = root / tool
                stub.write_text("#!/bin/sh\n" + ("echo arm64" if tool == "uname" else 'echo "$0 $@"') + "\n")
                stub.chmod(0o755)
            (root / "python3").symlink_to(sys.executable)
            (ci / "github-test-results.py").write_text("print('verified')")
            (root / "cargo").write_text(textwrap.dedent("""\
                #!/bin/sh
                echo "cargo $*"
                if [ "$1" = rustc ] && [ -n "$PROBE_OVERLAP" ]; then
                  touch compiling
                  for i in 1 2 3 4 5; do [ -f bindgen ] && break; sleep 1; done
                  [ -f bindgen ] || exit 25
                fi
                case "$*" in
                  build*uniffi-bindgen*) touch bindgen; exit "${BINDGEN_ERROR:-0}" ;;
                esac
            """))
            (root / "xcodebuild").write_text(textwrap.dedent("""\
                #!/bin/sh
                echo "xcodebuild $*"
                case "$*" in
                  -version)
                    if [ -n "$PROBE_STARTUP" ]; then
                      touch checking
                      for i in 1 2 3 4 5; do [ -f booting ] && break; sleep 1; done
                      [ -f booting ] || exit 28
                    fi ;;
                  *test-without-building*)
                    if [ -n "$PROBE_STARTUP" ]; then
                      touch testing
                      for i in 1 2 3 4 5; do [ -f monitoring ] && break; sleep 1; done
                      [ -f monitoring ] || exit 29
                    fi ;;
                  *-resolvePackageDependencies*)
                    if [ -n "$PROBE_OVERLAP" ]; then
                      for i in 1 2 3 4 5; do [ -f compiling ] && break; sleep 1; done
                      [ -f compiling ] || exit 26
                    fi
                    exit "${PACKAGE_ERROR:-0}" ;;
                  *build-for-testing*)
                    if [ -n "$BUILD_ERROR" ]; then exit "$BUILD_ERROR"; fi
                    products="$CINLUM_APPLE_DERIVED_DATA/Build/Products/Release-iphonesimulator"
                    mkdir -p "$products"
                    touch "$products/runner"
                    chmod +x "$products/runner"
                    ln -s runner "$products/link"
                    touch "$CINLUM_APPLE_DERIVED_DATA/Build/Products/Cinlum.xctestrun" ;;
                esac
            """))

            def run(platform, mode, family, **extra):
                env = {**extra, "PATH": f"{root}:/usr/bin:/bin",
                       "RUNNER_TEMP": str(root), "CINLUM_APPLE_DERIVED_DATA": str(root / "Derived Data" / family)}
                return subprocess.check_output(["bash", ci / "github-apple.sh", platform, mode, family],
                                               text=True, env=env, timeout=15)

            (ci / "github-simulator.py").write_text(
                "import sys, pathlib\n"
                "retry = sys.argv[2] == 'iPad' and pathlib.Path('replaced').exists()\n"
                "print(sys.argv[2] + ('-retry' if retry else ''))\n")
            (root / "xcrun").write_text(textwrap.dedent("""\
                #!/bin/sh
                if [ "$1 $2" = "simctl boot" ] && [ -n "$PROBE_STARTUP" ]; then
                  touch booting
                  for i in 1 2 3 4 5; do [ -f checking ] && break; sleep 1; done
                  [ -f checking ] || exit 30
                fi
                if [ "$1 $2" = "simctl bootstatus" ]; then
                  if [ -n "$PROBE_STARTUP" ]; then
                    touch monitoring
                    for i in 1 2 3 4 5; do [ -f testing ] && break; sleep 1; done
                    [ -f testing ] || exit 31
                  fi
                  exit "${STATUS_ERROR:-0}"
                fi
                case "$1 $2 $3" in
                  "simctl boot iPad") echo boot-iPad; exit "${BOOT_ERROR:-0}" ;;
                  "simctl boot iPad-retry") exit "${RETRY_ERROR:-0}" ;;
                  "simctl delete iPad") touch replaced ;;
                esac
                if [ "$1 $2" = "simctl delete" ]; then echo "$3" >> deleted; fi
            """))
            log = run("iOS", "simulator", "build", PROBE_OVERLAP="1")
            self.assertTrue((root / "ios-tests.tar").is_file())
            self.assertFalse((root / "deleted").exists())
            self.assertEqual(log.count("-resolvePackageDependencies"), 1)
            self.assertLess(log.index("-resolvePackageDependencies"), log.index("-skipPackageUpdates"))
            self.assertEqual(log.count("generate --spec project.yml"), 2)
            self.assertIn("generic/platform=iOS Simulator ARCHS=arm64 build-for-testing", log)
            self.assertIn("--library target/aarch64-apple-ios-sim/release/libcinlum_core.a", log)
            generator = "cargo build --locked --profile ci -p uniffi-bindgen --jobs 1"
            self.assertLess(log.index("-resolvePackageDependencies"), log.index(generator))
            self.assertLess(log.index(generator), log.index("cargo run"))
            self.assertIn("-skipPackageUpdates COMPILER_INDEX_STORE_ENABLE=NO", log)
            self.assertNotIn("cargo build --locked -p cinlum-core", log)
            self.assertIn("cargo rustc", log)
            self.assertNotIn("test-without-building", log)
            for family in ("iPhone", "iPad"):
                log = run("iOS", "simulator", family, CINLUM_IOS_TEST_ONLY="true", PROBE_STARTUP="1")
                for marker in ("booting", "checking", "testing", "monitoring"):
                    (root / marker).unlink()
                app = root / "Derived Data" / family / "Build/Products/Release-iphonesimulator"
                self.assertTrue((app / "link").is_symlink())
                self.assertTrue(os.access(app / "link", os.X_OK))
                self.assertIn(f"platform=iOS Simulator,id={family}", log)
                self.assertNotIn("cargo ", log)
                self.assertNotIn("build-for-testing", log)
                self.assertIn("-xctestrun", log)
                self.assertEqual(log.count("test-without-building"), 1)
                self.assertEqual(log.count("verified"), 1)
                self.assertEqual((root / "deleted").read_text().splitlines(), [family])
                (root / "deleted").unlink()

            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "iPhone", PACKAGE_ERROR="27")
            self.assertEqual(failure.exception.returncode, 27)
            self.assertNotIn(generator, failure.exception.output)
            self.assertNotIn("build-for-testing", failure.exception.output)
            self.assertFalse((root / "deleted").exists())

            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "build", BINDGEN_ERROR="33")
            self.assertEqual(failure.exception.returncode, 33)
            self.assertNotIn("cargo run", failure.exception.output)
            self.assertNotIn("build-for-testing", failure.exception.output)
            self.assertFalse((root / "deleted").exists())

            # Build failures must survive tee. A failed build never boots a device.
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "iPhone", BUILD_ERROR="23")
            self.assertEqual(failure.exception.returncode, 23)
            self.assertNotIn("test-without-building", failure.exception.output)
            self.assertFalse((root / "deleted").exists())
            (root / "git").write_text("#!/bin/sh\necho different-source\n")
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "iPhone", CINLUM_IOS_TEST_ONLY="true")
            self.assertNotIn("test-without-building", failure.exception.output)
            self.assertEqual((root / "deleted").read_text().splitlines(), ["iPhone"])
            (root / "deleted").unlink()
            (root / "git").write_text('#!/bin/sh\necho "$0 $@"\n')
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "iPhone", CINLUM_IOS_TEST_ONLY="true", STATUS_ERROR="32")
            self.assertEqual(failure.exception.returncode, 32)
            self.assertNotIn("verified", failure.exception.output)
            self.assertEqual((root / "deleted").read_text().splitlines(), ["iPhone"])

            for code, retry, expected in (("60", "0", 0), ("60", "60", 60), ("2", "0", 2)):
                with self.subTest(boot=code, retry=retry):
                    (root / "replaced").unlink(missing_ok=True)
                    (root / "deleted").write_text("")
                    try:
                        log = run("iOS", "simulator", "iPad", CINLUM_IOS_TEST_ONLY="true",
                                  BOOT_ERROR=code, RETRY_ERROR=retry)
                        self.assertEqual(expected, 0)
                    except subprocess.CalledProcessError as error:
                        self.assertEqual(error.returncode, expected)
                        log = error.output
                    self.assertEqual(log.count("verified"), 0 if expected else 1)
                    devices = ["iPad", "iPad-retry"] if code == "60" else ["iPad"]
                    self.assertEqual((root / "deleted").read_text().splitlines(), devices)
            (root / "replaced").unlink(missing_ok=True)
            (root / "ios-tests.tar").unlink()
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("iOS", "simulator", "iPhone", CINLUM_IOS_TEST_ONLY="true")
            self.assertNotIn("test-without-building", failure.exception.output)
            tv = run("tvOS", "simulator", "AppleTV")
            self.assertNotIn("-resolvePackageDependencies", tv)
            self.assertIn("cargo rustc", tv)
            self.assertIn("home", tv)
            self.assertIn("cargo build --locked -p cinlum-core --release", tv)
            (root / "scripts/check-home-loading.sh").write_text("exit 19")
            with self.assertRaises(subprocess.CalledProcessError) as failure:
                run("tvOS", "simulator", "AppleTV")
            self.assertEqual(failure.exception.returncode, 19)
            self.assertIn("cargo rustc", run("iOS", "device", "device"))


if __name__ == "__main__":
    unittest.main()
