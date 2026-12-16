#!/usr/bin/env python3
"""Fast packaging fixtures: no Cargo compilation, Apple SDK, signing, or VM."""

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
SCANNER_PATH = ROOT / "scripts/lib/verify-no-debug-bridge.py"
SCANNER_SPEC = importlib.util.spec_from_file_location("cinlum_binary_guard", SCANNER_PATH)
SCANNER = importlib.util.module_from_spec(SCANNER_SPEC)
SCANNER_SPEC.loader.exec_module(SCANNER)
MARKERS = (
    b"VELORRA_DEBUG_DIR", b"VELORRA_BACKGROUND", b"VELORRA_WINDOW_SIZE",
    b"command.json", b"response.json", b"state.json", b"Unknown cinlum debug action",
)

STUB = r'''
import json, os, pathlib, subprocess, sys
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
with open(os.environ["FIXTURE_CALLS"], "a") as log:
    build_env = {key: os.environ.get(key) for key in ("MACOSX_DEPLOYMENT_TARGET", "CINLUM_BUILD_COMMIT", "CINLUM_BUILD_NUMBER", "CINLUM_BUILD_CHANNEL")}
    log.write(json.dumps([name, args, os.environ.get("LC_ALL"), build_env]) + "\n")
if name == "uname":
    print(os.environ.get("FIXTURE_ARCH", "arm64") if args == ["-m"] else os.environ.get("FIXTURE_OS", "Darwin"))
elif name == "sw_vers":
    print(os.environ.get("FIXTURE_OS_BUILD", "26A428"))
elif name == "cargo":
    if args and args[0] == "metadata":
        print(json.dumps({"workspace_members": [], "packages": [{"id": "velorra@0.3.0", "name": "velorra", "version": "0.3.0", "license": "MIT", "source": os.environ["FIXTURE_VELORRA_SOURCE"], "manifest_path": os.environ["FIXTURE_VELORRA_MANIFEST"]}]}))
    elif args and args[0] == "build":
        assert "--message-format=json-render-diagnostics" in args
        path = os.environ["FIXTURE_ARTIFACT"]
        for kind, target, binary in [("bin", "helper", path), ("lib", "cinlum", None),
                                     ("custom-build", "build-script-build", "/other")]:
            print(json.dumps(dict(reason="compiler-artifact", target=dict(kind=[kind], name=target), executable=binary)))
        for _ in range(int(os.environ.get("FIXTURE_ARTIFACT_COUNT", "1"))):
            print(json.dumps(dict(reason="compiler-artifact", target=dict(kind=["bin"], name="cinlum"), executable=path)))
        print(json.dumps(dict(reason="build-finished", success=True)))
    sys.exit(int(os.environ.get("FIXTURE_CARGO_FAILURE", "0")))
elif name == "codesign":
    pass
elif name == "python3":
    if os.environ.get("FIXTURE_PYTHON_FAILURE"):
        sys.exit(int(os.environ["FIXTURE_PYTHON_FAILURE"]))
    sys.exit(subprocess.call([sys.executable] + args))
elif name == "cp":
    status = subprocess.call(["/bin/cp"] + args)
    if not status and os.environ.get("FIXTURE_CORRUPT_COPY") and args[-1].endswith("/Contents/MacOS/Cinlum"):
        with open(args[-1], "ab") as binary:
            binary.write(b"\0state.json\0")
    sys.exit(status)
elif name == "sips":
    if os.environ.get("FIXTURE_SIPS_FAILURE"):
        sys.exit(7)
    pathlib.Path(args[-1]).write_bytes(pathlib.Path(args[3]).read_bytes() + args[1].encode())
elif name == "iconutil":
    if os.environ.get("FIXTURE_ICONUTIL_FAILURE"):
        sys.exit(8)
    iconset = pathlib.Path(args[2])
    expected = {f"icon_{size}x{size}{scale}.png" for size in (16, 32, 128, 256, 512) for scale in ("", "@2x")}
    assert {p.name for p in iconset.iterdir()} == expected
    pathlib.Path(args[-1]).write_bytes(b"icns" + b"".join(p.read_bytes() for p in sorted(iconset.iterdir())))
else:
    raise AssertionError(name)
'''


class DesktopPackagingTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="cinlum-packaging-test-", dir="/private/tmp" if Path("/private/tmp").exists() else None)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.calls_file = self.root / "calls.jsonl"
        self.helper = ROOT / "scripts/lib/build-support.sh"
        for name in ("uname", "sw_vers", "cargo", "codesign", "python3", "cp", "sips", "iconutil"):
            stub = self.bin / name
            stub.write_text(f"#!{sys.executable}\n" + STUB)
            stub.chmod(0o755)
        self.env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}", FIXTURE_CALLS=str(self.calls_file), CINLUM_CI_BENCH_EVENTS="0")
        self.source = self.root / "source.png"
        self.source.write_bytes(b"fixture PNG source")
        self.icon = self.root / "AppIcon.icns"
        self.cache = self.root / "target/.cinlum-cache/icons"

    def calls(self, name):
        if not self.calls_file.exists():
            return []
        return [row for row in map(json.loads, self.calls_file.read_text().splitlines()) if row[0] == name]

    def shell(self, script, *args, env=None, helper=None):
        return subprocess.run(["/bin/bash", "-c", 'set -euo pipefail; source "$1"; shift; ' + script, "fixture", str(helper or self.helper), *map(str, args)], env=env or self.env, text=True, capture_output=True)

    def make_icon(self, **kwargs):
        return self.shell('cinlum_phase icon cinlum_macos_icon "$1" "$2" "$3"', self.source, self.icon, self.cache, **kwargs)

    def assert_ok(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def fixture_project(self, operating_system="Darwin"):
        project = self.root / "project"
        (project / "scripts/lib").mkdir(parents=True)
        shutil.copy2(ROOT / "scripts/build-desktop.sh", project / "scripts/build-desktop.sh")
        shutil.copy2(self.helper, project / "scripts/lib/build-support.sh")
        shutil.copy2(ROOT / "scripts/lib/desktop-artifact.py", project / "scripts/lib/desktop-artifact.py")
        shutil.copy2(SCANNER_PATH, project / "scripts/lib/verify-no-debug-bridge.py")
        shutil.copy2(ROOT / "scripts/credits.py", project / "scripts/credits.py")
        shutil.copy2(ROOT / "Cargo.lock", project / "Cargo.lock")
        (project / "licenses").mkdir()
        (project / "licenses/credits-header.md").write_text("# Fixture credits\n")
        (project / "licenses/upstream-sources.json").write_text("[]\n")
        for relative in ("asset-sources.json", "standard/sources.json", "rust-std/source.json", "tooling/sources.json"):
            manifest = project / "licenses" / relative
            manifest.parent.mkdir(parents=True, exist_ok=True)
            manifest.write_text(json.dumps({"files": [], "rust_version": "fixture"}))
        (project / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "fixture"')
        (project / "licenses/android-dependencies.json").write_text(json.dumps({"packages": [{
            "group": "fixture", "name": "component", "version": "1", "licenses": [{"name": "MIT"}],
            "scopes": ["releaseRuntimeClasspath"], "notices": [], "source_metadata": [],
        }]}))
        (project / "licenses/apple").mkdir()
        apple = json.loads((ROOT / "licenses/apple/dependencies.json").read_text(encoding="utf-8"))
        for notice in apple["files"]:
            shutil.copy2(ROOT / notice["path"], project / notice["path"])
        (project / "licenses/apple/dependencies.json").write_text(json.dumps({**apple, "frameworks": []}))
        (project / "apps/apple").mkdir(parents=True)
        (project / "apps/apple/project.yml").write_text(
            f'packages:\n  MPVKit:\n    revision: "{apple["mpvkit_revision"]}" # pinned\n')
        (project / "scripts/apple-codecs.py").write_text(f'REVISION = "{apple["ffmpeg_revision"]}"\n')
        for name in ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md", "TRADEMARKS.md"):
            (project / name).write_text(f"Project notice fixture: {name}\n")
        (project / "assets/typography/licenses").mkdir(parents=True)
        license_file = Path("assets/typography/licenses/Inter-OFL.txt")
        shutil.copy2(ROOT / license_file, project / license_file)
        (project / "assets/shaders").mkdir(parents=True)
        (project / "assets/shaders/fixture.metal").write_text("shader fixture")
        shutil.copy2(self.source, project / "assets/cinlum.png")
        (project / "target/ci").mkdir(parents=True)
        binary = project / "target/ci/cinlum"
        binary.write_bytes(b"\0clean executable fixture\0")
        binary.chmod(0o755)
        dependency = self.root / "resolved-velorra"
        (dependency / "licenses/nested").mkdir(parents=True)
        (dependency / "Cargo.toml").write_text('[package]\nname = "velorra"\nversion = "0.3.0"\n')
        for name in ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md", "licenses/nested/component.txt"):
            (dependency / name).write_text(f"Resolved dependency notice: {name}\n")
        locked = tomllib.loads((project / "Cargo.lock").read_text())
        velorra_source = next(p["source"] for p in locked["package"] if p["name"] == "velorra")
        env = dict(self.env, FIXTURE_OS=operating_system, CINLUM_CARGO_PROFILE="ci", FIXTURE_ARTIFACT=str(binary),
                   CARGO_TARGET_DIR=str(project / "target"), FIXTURE_VELORRA_MANIFEST=str(dependency / "Cargo.toml"),
                   FIXTURE_VELORRA_SOURCE=velorra_source)
        subprocess.run([sys.executable, str(project / "scripts/credits.py"), "--write"],
                       env=env, check=True, capture_output=True, text=True)
        self.calls_file.unlink(missing_ok=True)
        return project, env

    def run_project(self, project, env):
        return subprocess.run(["/bin/bash", str(project / "scripts/build-desktop.sh")], env=env, text=True, capture_output=True)

    def stamp_project(self, project):
        for relative in ("scripts/version.py", "scripts/release_platforms.py", "VERSION", "Cargo.toml", "Cargo.lock", "apps/apple/project.yml", "apps/android/app/build.gradle.kts"):
            destination = project / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / relative, destination)
        result = subprocess.run([sys.executable, str(project / "scripts/version.py"), "stamp", "--channel", "nightly", "--build", "123", "--sha", "1" * 40, "--date", "20261212"], text=True, capture_output=True)
        self.assert_ok(result)

    def test_intel_mac_stops_before_cargo(self):
        project, env = self.fixture_project()
        result = self.run_project(project, dict(env, FIXTURE_ARCH="x86_64"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Apple silicon", result.stderr)
        self.assertFalse(self.calls("cargo"))

    def test_macos_build_pins_deployment_target_and_respects_explicit_override(self):
        project, env = self.fixture_project()
        env.pop("MACOSX_DEPLOYMENT_TARGET", None)
        self.assert_ok(self.run_project(project, env))
        self.assertEqual(self.calls("cargo")[0][3]["MACOSX_DEPLOYMENT_TARGET"], "15.0")
        self.calls_file.unlink()
        self.assert_ok(self.run_project(project, dict(env, MACOSX_DEPLOYMENT_TARGET="26.0")))
        self.assertEqual(self.calls("cargo")[0][3]["MACOSX_DEPLOYMENT_TARGET"], "26.0")

    def test_source_release_stamp_is_exported_to_compiler_and_ci_env_takes_priority(self):
        project, env = self.fixture_project("Linux")
        self.stamp_project(project)
        expected = {"CINLUM_BUILD_COMMIT": "1" * 40, "CINLUM_BUILD_NUMBER": "123", "CINLUM_BUILD_CHANNEL": "nightly"}
        for key in expected:
            env.pop(key, None)
        self.assert_ok(self.run_project(project, env))
        actual = self.calls("cargo")[0][3]
        self.assertEqual({key: actual[key] for key in expected}, expected)
        self.calls_file.unlink()
        override = {"CINLUM_BUILD_COMMIT": "2" * 40, "CINLUM_BUILD_NUMBER": "124", "CINLUM_BUILD_CHANNEL": "stable"}
        self.assert_ok(self.run_project(project, dict(env, **override)))
        actual = self.calls("cargo")[0][3]
        self.assertEqual({key: actual[key] for key in override}, override)

    def test_invalid_source_release_stamp_stops_before_cargo(self):
        project, env = self.fixture_project("Linux")
        self.stamp_project(project)
        (project / "release-version.json").write_text("invalid JSON")
        result = self.run_project(project, env)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.calls("cargo"), [])

    def test_clean_binary_uses_one_guard_helper_invocation(self):
        binary = self.root / "clean"
        binary.write_bytes(b"\0clean\0" * 64)
        self.assert_ok(self.shell('verify_no_debug_bridge "$1"', binary))
        scans = self.calls("python3")
        self.assertEqual(len(scans), 1)
        self.assertEqual(scans[0][1], [str(SCANNER_PATH), str(binary)])

    def test_every_original_marker_is_rejected_after_binary_nul(self):
        for marker in MARKERS:
            with self.subTest(marker=marker):
                binary = self.root / "forbidden"
                binary.write_bytes(b"prefix\0" + marker + b"\0suffix")
                result = self.shell('verify_no_debug_bridge "$1"', binary)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("forbidden debug-bridge marker", result.stderr)
        self.assertEqual(len(self.calls("python3")), len(MARKERS))

    def test_every_marker_at_every_chunk_boundary_and_with_tiny_chunks(self):
        self.assertEqual(SCANNER.MARKERS, MARKERS)
        for marker in MARKERS:
            for split in range(1, len(marker)):
                with self.subTest(marker=marker, split=split):
                    data = b"\0" * (64 - split) + marker + b"\0suffix\n"
                    self.assertEqual(SCANNER.find_marker(io.BytesIO(data), 64), marker)
            with self.subTest(marker=marker, chunk_size=3):
                self.assertEqual(SCANNER.find_marker(io.BytesIO(b"\0" + marker + b"\0"), 3), marker)

    def test_guard_is_byte_exact_and_empty_file_is_clean(self):
        self.assertIsNone(SCANNER.find_marker(io.BytesIO(b"\0commandXjson\0STATE.JSON\n"), 8))
        for marker in MARKERS:
            midpoint = len(marker) // 2
            data = marker[:midpoint] + b"\0" + marker[midpoint:]
            self.assertIsNone(SCANNER.find_marker(io.BytesIO(data), 8))
        binary = self.root / "empty"
        binary.write_bytes(b"")
        self.assert_ok(self.shell('verify_no_debug_bridge "$1"', binary))

    def test_midstream_read_error_fails_closed(self):
        class BadRead(io.BytesIO):
            def read(self, size):
                if self.tell():
                    raise OSError("simulated I/O failure")
                return super().read(size)
        with self.assertRaises(OSError):
            SCANNER.find_marker(BadRead(b"clean binary data"), 4)
        binary = self.root / "read-error"
        binary.write_bytes(b"clean")
        error = io.StringIO()
        with mock.patch.object(SCANNER, "find_marker", side_effect=OSError("simulated I/O failure")):
            with contextlib.redirect_stderr(error):
                self.assertEqual(SCANNER.main([str(binary)]), 2)
        self.assertIn("Could not check Cinlum binary", error.getvalue())

    def test_missing_python_and_other_helper_failures_stop_the_phase(self):
        binary = self.root / "clean"
        binary.write_bytes(b"clean")
        missing = self.shell('PATH=/cinlum-fixture-no-python; cinlum_phase guard verify_no_debug_bridge "$1"; echo BAD_CONTINUATION', binary)
        self.assertEqual(missing.returncode, 127)
        self.assertNotIn("BAD_CONTINUATION", missing.stdout)
        self.assertIn("status=127", missing.stderr)
        for status in (3, 17):
            with self.subTest(status=status):
                result = self.shell('cinlum_phase guard verify_no_debug_bridge "$1"; echo BAD_CONTINUATION', binary, env=dict(self.env, FIXTURE_PYTHON_FAILURE=str(status)))
                self.assertEqual(result.returncode, status)
                self.assertNotIn("BAD_CONTINUATION", result.stdout)

    @unittest.skipUnless(hasattr(os, "mkfifo"), "Requires POSIX FIFOs")
    def test_fifo_without_writer_is_rejected_without_waiting(self):
        fifo = self.root / "pipe"
        os.mkfifo(fifo)
        result = subprocess.run([sys.executable, str(SCANNER_PATH), str(fifo)],
                                timeout=5, capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("expected a regular file", result.stderr)

    def test_directory_input_fails_closed(self):
        result = self.shell('verify_no_debug_bridge "$1"', self.root)
        self.assertEqual(result.returncode, 2)
        self.assertIn("Could not check Cinlum binary", result.stderr)

    def test_read_error_fails_and_reports_phase_status(self):
        result = self.shell('cinlum_phase guard verify_no_debug_bridge "$1"', self.root / "missing")
        self.assertEqual(result.returncode, 2)
        self.assertIn("Could not check Cinlum binary", result.stderr)
        self.assertIn("BENCH_PHASE_END guard", result.stderr)
        self.assertIn("status=2", result.stderr)

    def test_phase_preserves_nested_errexit_and_callers_exit_trap(self):
        result = self.shell('trap \'printf "OUTER_STATUS=%s\\n" "$?"\' EXIT; fail_inside() { false; echo BAD_INNER; }; cinlum_phase nested fail_inside; echo BAD_OUTER')
        self.assertEqual(result.returncode, 1)
        self.assertNotIn("BAD_", result.stdout)
        self.assertIn("status=1", result.stderr)
        self.assertIn("OUTER_STATUS=1", result.stdout)

    def test_linux_source_guard_runs_before_staging_notices(self):
        project, env = self.fixture_project("Linux")
        (project / "target/ci/cinlum").write_bytes(b"fixture\0" + MARKERS[0])
        result = self.run_project(project, env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("forbidden debug-bridge marker", result.stderr)
        self.assertFalse((project / "target/ci/licenses").exists())

    def test_installer_build_explicitly_opts_in_to_the_test_feed(self):
        project, env = self.fixture_project("Linux")
        self.assert_ok(self.run_project(project, dict(env, CINLUM_RELEASE_TEST="1")))
        args = self.calls("cargo")[0][1]
        self.assertEqual(args[args.index("--features") + 1], "cinlum-desktop/release-test")
        self.assertIn("--locked", args)

    def test_linux_build_keeps_guard_and_selects_desktop_binary(self):
        project, env = self.fixture_project("Linux")
        result = self.run_project(project, env)
        self.assert_ok(result)
        self.assertEqual(self.calls("cargo")[0][1], ["build", "--workspace", "--bin", "cinlum", "--profile", "ci",
                                                     "--locked", "--message-format=json-render-diagnostics"])
        self.assertEqual(len(self.calls("python3")), 3)
        self.assertFalse((project / "target/ci/Cinlum.app").exists())
        notices = project / "target/ci/licenses/velorra"
        self.assertEqual((notices.parent / "LICENSE").read_bytes(), (project / "LICENSE").read_bytes())
        self.assertEqual((notices.parent / "CREDITS.md").read_bytes(), (project / "CREDITS.md").read_bytes())
        self.assertEqual((notices.parent / "Inter-OFL.txt").read_bytes(),
                         (ROOT / "assets/typography/licenses/Inter-OFL.txt").read_bytes())
        dependency = Path(env["FIXTURE_VELORRA_MANIFEST"]).parent
        for name in ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md", "licenses/nested/component.txt"):
            self.assertEqual((notices / name).read_bytes(), (dependency / name).read_bytes())
        self.assertIn("with the distributed executable", result.stdout)

    def test_repeat_portable_packaging_replaces_only_generated_notice_trees(self):
        project, env = self.fixture_project("Linux")
        self.assert_ok(self.run_project(project, env))
        notices = project / "target/ci/licenses"
        sibling = notices / "independent.txt"
        sibling.write_text("keep")
        stale = [notices / relative for relative in (
            "licenses/removed.txt", "velorra/obsolete.txt", "velorra/licenses/nested/old.txt")]
        for path in stale:
            path.write_text("obsolete")
        self.assert_ok(self.run_project(project, env))
        for path in stale:
            self.assertFalse(path.exists())
        self.assertEqual(sibling.read_text(), "keep")
        self.assertTrue((notices / "velorra/licenses/nested/component.txt").is_file())
        self.assertEqual((notices / "Inter-OFL.txt").read_bytes(),
                         (project / "assets/typography/licenses/Inter-OFL.txt").read_bytes())

    def test_invalid_flat_notice_leaves_both_trees_and_prior_files_intact(self):
        project, env = self.fixture_project("Linux")
        self.assert_ok(self.run_project(project, env))
        notices = project / "target/ci/licenses"
        retained = [notices / relative for relative in ("licenses/old", "velorra/old", "LICENSE")]
        for path in retained:
            path.write_text("previous")
        last = notices / "Inter-OFL.txt"
        last.unlink()
        for kind in ("directory", "link", "dangling link", "fifo"):
            if kind == "fifo" and not hasattr(os, "mkfifo"):
                continue
            with self.subTest(kind=kind):
                if kind == "directory":
                    last.mkdir()
                elif kind == "fifo":
                    os.mkfifo(last)
                else:
                    last.symlink_to(retained[0] if kind == "link" else notices / "missing")
                result = self.run_project(project, env)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Refusing to replace non-regular notice file", result.stderr)
                for path in retained:
                    self.assertEqual(path.read_text(), "previous")
                if kind == "directory":
                    last.rmdir()
                else:
                    last.unlink()

    def test_unknown_or_linked_notice_destination_leaves_both_trees_intact(self):
        project, env = self.fixture_project("Linux")
        notices = project / "target/ci/licenses"
        for tree in ("licenses", "velorra"):
            for linked in (False, True):
                with self.subTest(tree=tree, linked=linked):
                    target = notices / tree
                    actual = self.root / ("external-" + tree) if linked else target
                    actual.mkdir(parents=True)
                    (actual / "keep").write_text("independent")
                    if linked:
                        target.symlink_to(actual, target_is_directory=True)
                    result = self.run_project(project, env)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Refusing to replace", result.stderr)
                    self.assertEqual((actual / "keep").read_text(), "independent")
                    self.assertEqual(list(notices.iterdir()), [target])
                    if linked:
                        target.unlink()
                    else:
                        (actual / "keep").unlink()
                        actual.rmdir()

    def test_macos_keeps_both_guards_signing_assets_and_cache_hit(self):
        project, env = self.fixture_project()
        first = self.run_project(project, env)
        self.assert_ok(first)
        self.assertIn("BENCH_ICON_CACHE miss", first.stdout)
        app = project / "target/ci/Cinlum.app"
        self.assertEqual((app / "Contents/Resources/LICENSE").read_bytes(), (project / "LICENSE").read_bytes())
        self.assertEqual((app / "Contents/Resources/CREDITS.md").read_bytes(), (project / "CREDITS.md").read_bytes())
        self.assertTrue((app / "Contents/Resources/shaders/fixture.metal").exists())
        self.assertTrue((app / "Contents/Resources/AppIcon.icns").read_bytes().startswith(b"icns"))
        notices = app / "Contents/Resources/licenses/velorra"
        dependency = Path(env["FIXTURE_VELORRA_MANIFEST"]).parent
        for name in ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md", "licenses/nested/component.txt"):
            self.assertEqual((notices / name).read_bytes(), (dependency / name).read_bytes())
        self.assertEqual(self.calls("cargo")[1][1], ["metadata", "--locked", "--features",
                                                     "cinlum-desktop/release-test", "--format-version", "1"])
        self.assertEqual(len(self.calls("python3")), 4)
        self.assertEqual(len(self.calls("sips")), 10)
        self.assertEqual(len(self.calls("iconutil")), 1)
        self.assertEqual([call[1][:-1] for call in self.calls("codesign")], [["--force", "--deep", "--sign", "-"], ["--verify", "--deep", "--strict"]])
        second = self.run_project(project, env)
        self.assert_ok(second)
        self.assertIn("BENCH_ICON_CACHE hit", second.stdout)
        self.assertEqual(len(self.calls("python3")), 8)
        self.assertEqual(len(self.calls("sips")), 10)

    def test_missing_velorra_notice_stops_packaging_before_signing(self):
        project, env = self.fixture_project()
        dependency = Path(env["FIXTURE_VELORRA_MANIFEST"]).parent
        for name in ("LICENSE", "COPYRIGHT", "THIRD_PARTY_NOTICES.md", "licenses"):
            with self.subTest(name=name):
                original = dependency / name
                held = dependency / (name + ".held")
                original.rename(held)
                try:
                    result = self.run_project(project, env)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Missing required Velorra", result.stderr)
                    self.assertEqual(self.calls("codesign"), [])
                finally:
                    held.rename(original)

    def test_stale_dependency_credits_stop_packaging_before_signing(self):
        project, env = self.fixture_project()
        (project / "CREDITS.md").write_text("stale inventory\n")
        result = self.run_project(project, env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Credits are out of date", result.stderr)
        self.assertEqual(self.calls("codesign"), [])

    def test_modified_copy_is_rejected_by_second_guard_before_signing(self):
        project, env = self.fixture_project()
        result = self.run_project(project, dict(env, FIXTURE_CORRUPT_COPY="1"))
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.calls("python3")), 3)
        self.assertEqual(self.calls("codesign"), [])
        self.assertIn("BENCH_PHASE_END desktop_bundle_guard", result.stderr)

    def test_cargo_failure_stops_packaging(self):
        project, env = self.fixture_project()
        result = self.run_project(project, dict(env, FIXTURE_CARGO_FAILURE="9"))
        self.assertEqual(result.returncode, 9)
        self.assertEqual(len(self.calls("python3")), 1)
        self.assertFalse((project / "target/ci/Cinlum.app").exists())

    def test_native_target_packages_only_the_reported_cargo_artifact(self):
        project, env = self.fixture_project()
        Path(env["FIXTURE_ARTIFACT"]).write_bytes(MARKERS[0])
        target = "aarch64-apple-darwin"
        binary = project / "custom output" / target / "debug/cinlum"
        binary.parent.mkdir(parents=True)
        binary.write_bytes(b"current executable")
        env.update(CARGO_BUILD_TARGET=target, CINLUM_CARGO_PROFILE="dev", FIXTURE_ARTIFACT=str(binary))
        self.assert_ok(self.run_project(project, env))
        self.assertEqual((binary.parent / "Cinlum.app/Contents/MacOS/Cinlum").read_bytes(), binary.read_bytes())
        self.assertFalse((project / "target/ci/Cinlum.app").exists())

    def test_missing_or_ambiguous_artifacts_never_fall_back_to_existing_binary(self):
        project, env = self.fixture_project("Linux")
        for count in ("0", "2"):
            result = self.run_project(project, dict(env, FIXTURE_ARTIFACT_COUNT=count))
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("exactly one Cargo executable", result.stderr)
            self.assertFalse((project / "target/ci/licenses").exists())

    def test_windows_artifact_path_round_trips_as_ascii_json(self):
        script = ROOT / "scripts/lib/desktop-artifact.py"
        for layout in ("release", "x86_64-pc-windows-msvc/release"):
            binary = self.root / "targét dir" / layout / "cinlum.exe"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b"fixture")
            result = subprocess.run([sys.executable, str(script), "release", "--windows"],
                                    env=dict(self.env, FIXTURE_ARTIFACT=str(binary)), capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout.decode("ascii")), str(binary))

    def test_icon_cache_invalidates_source_recipe_os_and_tools(self):
        self.assert_ok(self.make_icon())
        first = self.icon.read_bytes()
        self.source.write_bytes(b"changed PNG source")
        self.assert_ok(self.make_icon())
        self.assertNotEqual(self.icon.read_bytes(), first)
        recipe_helper = self.root / "changed-recipe.sh"
        recipe_helper.write_text(self.helper.read_text().replace("cinlum-icon-v1;", "cinlum-icon-v2;"))
        self.assert_ok(self.make_icon(helper=recipe_helper))
        self.assert_ok(self.make_icon(env=dict(self.env, FIXTURE_OS_BUILD="26A999")))
        with (self.bin / "sips").open("a") as tool:
            tool.write("\n# fixture tool update\n")
        self.assert_ok(self.make_icon())
        self.assertEqual(len(self.calls("sips")), 50)
        self.assertEqual(len(list(self.cache.glob("*.icns"))), 5)

    def test_corrupt_or_unpaired_cache_regenerates(self):
        self.assert_ok(self.make_icon())
        expected = self.icon.read_bytes()
        next(self.cache.glob("*.icns")).write_bytes(b"broken")
        self.assert_ok(self.make_icon())
        self.assertEqual(self.icon.read_bytes(), expected)
        next(self.cache.glob("*.sha256")).unlink()
        self.assert_ok(self.make_icon())
        self.assertEqual(len(self.calls("sips")), 30)
        self.assertEqual(list(self.cache.glob(".icon-tmp.*")), [])

    def test_failed_icon_conversion_publishes_nothing_and_cleans_only_staging(self):
        self.cache.mkdir(parents=True)
        sentinel = self.cache / "unrelated-file"
        sentinel.write_text("keep")
        for failure, status in (("FIXTURE_SIPS_FAILURE", 7), ("FIXTURE_ICONUTIL_FAILURE", 8)):
            with self.subTest(failure=failure):
                result = self.make_icon(env=dict(self.env, **{failure: "1"}))
                self.assertEqual(result.returncode, status, result.stdout + result.stderr)
                self.assertFalse(self.icon.exists())
                self.assertEqual(set(self.cache.iterdir()), {sentinel})

    def test_missing_required_icon_stops_macos_packaging_before_signing(self):
        project, env = self.fixture_project()
        (project / "assets/cinlum.png").unlink()
        result = self.run_project(project, env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("AppIcon.icns requires", result.stderr)
        self.assertEqual(self.calls("codesign"), [])

    def test_each_missing_icon_tool_fails_by_default(self):
        for tool in ("sips", "iconutil"):
            directory = self.root / ("only-" + tool)
            directory.mkdir()
            (directory / tool).symlink_to(self.bin / tool)
            result = self.shell('PATH="$4"; cinlum_macos_icon "$1" "$2" "$3"',
                                self.source, self.icon, self.cache, directory)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("AppIcon.icns requires", result.stderr)
            self.assertFalse(self.icon.exists())

    def test_missing_optional_icon_source_still_skips(self):
        self.source.unlink()
        result = self.shell('cinlum_phase icon cinlum_macos_icon "$1" "$2" "$3" --allow-missing',
                            self.source, self.icon, self.cache)
        self.assert_ok(result)
        self.assertIn("BENCH_ICON_CACHE skipped", result.stdout)
        self.assertFalse(self.cache.exists())


if __name__ == "__main__":
    unittest.main()
