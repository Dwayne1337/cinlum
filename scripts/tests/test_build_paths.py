"""Build wrapper path selection with fixture Gradle and Cargo commands."""
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]


class BuildPathTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.project = self.root / "fixture project"
        (self.project / "scripts").mkdir(parents=True)

    def test_android_sdk_precedence_and_missing_root_fallback(self):
        script = self.project / "scripts/build-android.sh"
        shutil.copyfile(SCRIPTS / script.name, script)
        android = self.project / "apps/android"
        android.mkdir(parents=True)
        gradle = android / "gradlew"
        gradle.write_text('#!/bin/bash\nprintf "%s\\n" "${ANDROID_HOME-unset}" "$@"\n', encoding="utf-8")
        gradle.chmod(0o755)
        default = self.root / ("Library/Android/sdk" if platform.system() == "Darwin" else "Android/Sdk")
        default.mkdir(parents=True)
        alternate = self.root / "alternate sdk"
        alternate.mkdir()
        for sdk, home, local, expected in (
                (str(alternate), None, False, "unset"),
                (None, None, False, str(default)),
                ("", None, False, str(default)),
                (str(self.root / "missing"), None, False, str(default)),
                (None, str(alternate), False, str(alternate)),
                (None, None, True, "unset")):
            with self.subTest(sdk=sdk, home=home, local=local):
                env = {"HOME": str(self.root), "PATH": os.defpath}
                if sdk is not None:
                    env["ANDROID_SDK_ROOT"] = sdk
                if home is not None:
                    env["ANDROID_HOME"] = home
                if local:
                    (android / "local.properties").touch()
                result = subprocess.run(["bash", str(script), "--offline"], cwd=self.root, env=env,
                                        capture_output=True, text=True, check=True)
                self.assertEqual(result.stdout.splitlines(), [expected, ":app:assembleDebug", "--offline"])

    def test_apple_bindings_use_host_cargo_output_before_cross_compilation(self):
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("cargo", "xcodegen", "xcodebuild"):
            stub = tools / name
            stub.write_text(
                '#!/bin/bash\n'
                '[[ "$CARGO_TARGET_DIR" == "$PROJECT/target" && -z "${CARGO_BUILD_TARGET+x}" ]] || exit 1\n'
                'if [[ ${0##*/} == cargo ]]; then echo "$*" >> "$LOG"; fi\n'
            )
            stub.chmod(0o755)
        for platform in ("ios", "tvos"):
            script = self.project / f"scripts/build-{platform}.sh"
            shutil.copyfile(SCRIPTS / script.name, script)
            for mode, suffix in (("simulator", "-sim"), ("device", "")):
                with self.subTest(platform=platform, mode=mode):
                    log = self.root / f"{platform}-{mode}"
                    env = {"PATH": f"{tools}:{os.defpath}", "PROJECT": str(self.project), "LOG": str(log),
                           "CARGO_TARGET_DIR": "elsewhere", "CARGO_BUILD_TARGET": "aarch64-apple-ios"}
                    subprocess.run(["bash", str(script), mode], cwd=self.root, env=env, check=True,
                                   capture_output=True, text=True)
                    build, bindgen, app = log.read_text().splitlines()
                    self.assertTrue(build.startswith("build "))
                    self.assertNotIn("--target", build)
                    self.assertTrue(bindgen.startswith("run "))
                    self.assertIn("--library target/release/libcinlum_core.dylib", bindgen)
                    self.assertIn(f"--target aarch64-apple-{platform}{suffix}", app)

    def test_test_script_reports_apple_results_only_on_darwin(self):
        script = self.project / "scripts/test.sh"
        shutil.copyfile(SCRIPTS / script.name, script)
        for system in ("iOS", "tvOS"):
            source = self.project / "apps/apple" / system / "Fixture.swift"
            source.parent.mkdir(parents=True)
            source.touch()
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("dirname", "mkdir", "find", "sort"):
            (tools / name).symlink_to(shutil.which(name))
        for name in ("cargo", "uname", "xcrun", "xcodebuild", "swiftc", "build-desktop.sh", "check-home-loading.sh"):
            stub = (script.parent if name.endswith(".sh") else tools) / name
            stub.write_text('#!/bin/bash\n'
                            '[[ ${0##*/} != cargo || -z "${CARGO_BUILD_TARGET+x}" ]] || exit 1\n'
                            'echo "${0##*/}" >> "$LOG"\n'
                            'if [[ ${0##*/} == uname ]]; then echo "$OS"; fi\n')
            stub.chmod(0o755)
        apple = self.project / "apps/apple"
        (apple / "project.yml").touch()
        (apple / "Cinlum.xcodeproj").mkdir()
        log = self.root / "missing"
        result = subprocess.run(["/bin/bash", str(script)], cwd=self.root, capture_output=True,
                                text=True, env={"PATH": str(tools), "OS": "Darwin", "LOG": str(log)})
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("brew install xcodegen", result.stderr)
        self.assertNotIn("xcodebuild", log.read_text())
        for platform, expected in (("Linux", "skipped"), ("Darwin", "passed")):
            if platform == "Darwin":
                generator = tools / "xcodegen"
                generator.write_text('#!/bin/bash\n[[ -f project.yml && "$*" == "generate --spec project.yml" ]] || exit 1\n'
                                     'echo xcodegen >> "$LOG"\n')
                generator.chmod(0o755)
            log = self.root / platform
            result = subprocess.run(["/bin/bash", str(script)], cwd=self.root, capture_output=True,
                                    text=True, env={"PATH": str(tools), "OS": platform, "LOG": str(log),
                                                   "CARGO_BUILD_TARGET": "aarch64-apple-ios"})
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(log.read_text().splitlines().count("swiftc"), 2 if platform == "Darwin" else 0)
            if platform == "Darwin":
                calls = log.read_text().splitlines()
                self.assertLess(calls.index("xcodegen"), calls.index("xcodebuild"))
            self.assertIn("Rust workspace tests and GPUI desktop build passed", result.stdout)
            self.assertIn(f"iOS/tvOS Swift checks {expected}", result.stdout)
            self.assertEqual(result.stdout.count("iOS/tvOS Swift checks"), 1)

    @unittest.skipUnless(shutil.which("pwsh"), "Requires PowerShell")
    def test_powershell_reads_cargo_output_when_invoked_outside_project(self):
        script = self.project / "scripts/build-desktop.ps1"
        shutil.copyfile(SCRIPTS / script.name, script)
        # Stop just after ReadAllBytes. No compilation or packaging is needed.
        probe = """
            function python {
                if ($args[0] -like '*desktop-artifact.py' -and $args[1] -eq 'release' -and $args[2] -eq '--windows') {
                    $global:LASTEXITCODE = 0
                    return ($env:FIXTURE_ARTIFACT | ConvertTo-Json -Compress)
                }
                if ($args[1] -ne '--bundle' -or $args[3] -ne '--desktop' -or $args[4] -ne 'portable') {
                    throw 'unexpected notice arguments'
                }
                if ($args[2] -ne (Join-Path (Split-Path -Parent $env:FIXTURE_ARTIFACT) 'licenses')) {
                    throw 'notices must accompany the selected binary'
                }
                throw 'reached notice bundling'
            }
            try { & $env:FIXTURE_SCRIPT }
            catch {
                if ($_.Exception.Message -ne 'reached notice bundling') { throw }
                exit 0
            }
            exit 1
        """
        for target, triple in (("out", ""), (str(self.root / "absolute target"), "x86_64-pc-windows-msvc")):
            with self.subTest(target=target):
                binary = self.project / target / triple / "release/cinlum.exe"
                binary.parent.mkdir(parents=True)
                binary.write_bytes(b"fixture")
                result = subprocess.run(["pwsh", "-NoProfile", "-NonInteractive", "-Command", probe],
                                        cwd=self.root, capture_output=True, text=True,
                                        env=dict(os.environ, CARGO_TARGET_DIR=target, CARGO_BUILD_TARGET=triple,
                                                 FIXTURE_SCRIPT=str(script), FIXTURE_ARTIFACT=str(binary)))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
