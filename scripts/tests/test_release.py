from __future__ import annotations

import contextlib
import importlib.util
import hashlib
import io
import json
import os
from pathlib import Path, PureWindowsPath
import shutil
import tarfile
import tempfile
import sys
import unittest
from unittest import mock
import zipfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))


def module(name: str):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / f"{name}.py")
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


version = module("version")
release = module("release")


class VersionGateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name).resolve()
        for relative in (
            "VERSION", "Cargo.toml", "Cargo.lock", "apps/apple/project.yml",
            "apps/android/app/build.gradle.kts", "scripts/build-desktop.sh",
        ):
            target = self.root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / relative, target)
        (self.root / "VERSION").write_text("3.0.0\n")
        version.sync("3.0.0", root=self.root)

    def tearDown(self):
        self.temp.cleanup()

    def check(self):
        with contextlib.redirect_stdout(io.StringIO()):
            version.check(self.root)

    def test_all_platform_versions_are_synced_and_drift_fails(self):
        self.check()
        gradle = self.root / "apps/android/app/build.gradle.kts"
        gradle.write_text(gradle.read_text().replace('versionName = "3.0.0"', 'versionName = "99.0.0"'))
        with self.assertRaisesRegex(ValueError, "Android version"):
            self.check()

    def test_nightly_stamp_keeps_apple_numeric_and_updates_every_mirror(self):
        data = version.describe("nightly", 12301, "a" * 40, "20261212", self.root)
        version.sync(data["version"], data["build"], data["base_version"], self.root)
        (self.root / "release-version.json").write_text(json.dumps(data))
        self.check()
        self.assertEqual(data["tag"], "v3.0.0-nightly.20261212.12301")
        self.assertIn('MARKETING_VERSION: "3.0.0"', (self.root / "apps/apple/project.yml").read_text())
        self.assertIn('CURRENT_PROJECT_VERSION: "12301"', (self.root / "apps/apple/project.yml").read_text())
        self.assertEqual(version.base_version(self.root), "3.0.0")

    def test_scope_is_stamped_and_invalid_stable_scope_fails_before_mutation(self):
        data = version.describe("nightly", 12301, "a" * 40, "20261212", self.root,
                                platforms=["android"])
        with contextlib.redirect_stdout(io.StringIO()):
            version.stamp(data, self.root)
        saved = json.loads((self.root / "release-version.json").read_text())
        self.assertEqual(saved["platforms"], ["android"])
        self.assertEqual(saved["source_nightly_platforms"], [])
        original = (self.root / "release-version.json").read_bytes()
        with self.assertRaisesRegex(ValueError, "Stable releases"):
            version.stamp(dict(data, channel="stable"), self.root)
        self.assertEqual((self.root / "release-version.json").read_bytes(), original)
        stable_data = version.describe("stable", 12401, "a" * 40, "20261212", self.root,
                                       source_nightly=data["tag"], nightly_platforms=["android"])
        self.assertEqual(stable_data["platforms"], list(version.ALL_OS))
        self.assertEqual(stable_data["source_nightly_platforms"], ["android"])

    def test_stable_tag_has_no_prerelease_suffix(self):
        data = version.describe("stable", 100, "b" * 40, "20261212", self.root)
        self.assertEqual(data["version"], "3.0.0")
        self.assertEqual(data["tag"], "v3.0.0")

    def test_promoted_candidate_preserves_source_and_advances_version_without_changing_main(self):
        data = version.describe("stable", 902, "a" * 40, "20261212", self.root,
                                base="3.0.1", source_nightly="v3.0.1-nightly.20261212.801",
                                previous_tag="v3.0.0", previous_commit="c" * 40, workflow_sha="b" * 40)
        with contextlib.redirect_stdout(io.StringIO()):
            version.stamp(data, self.root)
        self.check()
        self.assertEqual(version.base_version(self.root), "3.0.1")
        self.assertEqual(data["source_version"], "3.0.0")
        self.assertEqual(data["commit"], "a" * 40)
        self.assertEqual(data["workflow_commit"], "b" * 40)
        self.assertEqual(json.loads((self.root / "release-version.json").read_bytes())["previous_commit"], "c" * 40)
        self.assertEqual(data["source_nightly"], "v3.0.1-nightly.20261212.801")

    def test_missing_tar_filter_stops_before_source_packaging(self):
        with mock.patch.object(tarfile, "data_filter", None, create=True), \
                mock.patch.object(release, "metadata") as metadata, \
                self.assertRaisesRegex(ValueError, "tarfile extraction filters"):
            release.source_archive(self.root)
        metadata.assert_not_called()
        self.assertFalse((self.root / "dist").exists())

    def test_source_bundle_preserves_the_candidate_version_overlay(self):
        data = version.describe("stable", 902, "a" * 40, "20261212", self.root,
                                base="3.0.1", source_nightly="v3.0.1-nightly.20261212.801")
        # A tracked source snapshot still has the development VERSION; packaging
        # must overlay every stamped mirror, including VERSION itself.
        tracked = io.BytesIO()
        with tarfile.open(fileobj=tracked, mode="w") as archive:
            for path in sorted(self.root.rglob("*")):
                if path.is_file():
                    archive.add(path, arcname=str(path.relative_to(self.root)))
        with contextlib.redirect_stdout(io.StringIO()):
            version.stamp(data, self.root)

        def fake_run(args, cwd=release.ROOT, **kwargs):
            if args[:2] == ["git", "archive"]:
                self.assertEqual(args, ["git", "archive", "--format=tar", data["commit"]])
                self.assertEqual(cwd, self.root)
                kwargs["stdout"].write(tracked.getvalue())
            elif args == [sys.executable, "scripts/version.py", "check"]:
                with contextlib.redirect_stdout(io.StringIO()):
                    version.check(cwd)
            elif args not in ([sys.executable, "scripts/credits.py", "--check"],
                              [sys.executable, "scripts/android-source.py", "--bundle", str(cwd / "android-source")]):
                self.fail(f"Unexpected source packaging command: {args}")

        def vendor(args, cwd, **kwargs):
            self.assertEqual(args[:3], ["cargo", "vendor", "--locked"])
            self.assertEqual(cwd, Path(args[-1]).parent)
            self.assertNotIn("untracked edit", (cwd / "Cargo.toml").read_text(encoding="utf-8"))
            return "[source.vendored-sources]\ndirectory = 'vendor'\n"

        with mock.patch.object(release, "metadata", return_value=data), \
             mock.patch.object(release, "run", side_effect=fake_run), \
             mock.patch.object(release.subprocess, "check_output", side_effect=vendor):
            archive_path = release.source_archive(self.root)
            first_digest = hashlib.sha256(archive_path.read_bytes()).digest()
            for name in ("Cargo.toml", "Cargo.lock", "apps/apple/project.yml",
                         "apps/android/app/build.gradle.kts", "scripts/build-desktop.sh"):
                with (self.root / name).open("a", encoding="utf-8") as handle:
                    handle.write("\n# untracked edit\n")
            for name in ("VERSION", "scripts/build-desktop.sh"):
                os.utime(self.root / name, (123456789, 123456789))
            release.source_archive(self.root)
            self.assertEqual(hashlib.sha256(archive_path.read_bytes()).digest(), first_digest)
            with mock.patch.dict(data, source_version="3.0.1"), self.assertRaisesRegex(ValueError, "source version"):
                release.source_archive(self.root)
        with tarfile.open(archive_path) as archive:
            for member in archive:
                self.assertEqual((member.uid, member.gid, member.mtime), (0, 0, 0))
                self.assertEqual((member.uname, member.gname), ("", ""))
            prefix = "Cinlum-3.0.1-source/"
            with io.TextIOWrapper(archive.extractfile(prefix + "VERSION"), encoding="utf-8") as member:
                self.assertEqual(member.read(), "3.0.1\n")
            bundled = json.load(archive.extractfile(prefix + "release-version.json"))
            self.assertEqual(bundled["base_version"], "3.0.1")
            self.assertEqual(bundled["source_nightly"], data["source_nightly"])

    def test_candidate_metadata_rejects_mismatched_nightly_and_version_rollback(self):
        for kwargs in ({"base": "2.9.9"}, {"base": "3.0.01"},
                       {"source_nightly": "v9.0.0-nightly.20261212.101"},
                       {"previous_tag": "v2.9.9"}, {"previous_commit": "c" * 40},
                       {"previous_tag": "v2.9.9", "previous_commit": "main"},
                       {"source_nightly": "main"}, {"previous_tag": "v3.0.0\nunsafe"},
                       {"workflow_sha": "main"}):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                version.describe("stable", 902, "a" * 40, "20261212", self.root, **kwargs)
        self.check()

    def test_invalid_stamp_inputs_fail_before_writing(self):
        for kwargs in (
            {"build": 0}, {"build": 2_100_000_001}, {"sha": "main"},
            {"date": "20260231"}, {"date": "2026-12-12"}, {"channel": "preview"},
        ):
            data = dict(channel="stable", build=101, sha="c" * 40, date="20261212", root=self.root)
            data.update(kwargs)
            with self.assertRaises(ValueError):
                version.describe(**data)
        self.check()

    def run_cli(self, *args):
        with mock.patch.object(sys, "argv", ["version.py", "--root", str(self.root), *args]):
            version.main()

    def test_set_rejects_non_ascii_digits(self):
        with self.assertRaisesRegex(ValueError, "VERSION"):
            self.run_cli("set", "3.0.1٢")
        self.check()

    def test_non_object_stamps_are_invalid(self):
        for value in ("null", "false", "[]", '""'):
            (self.root / "release-version.json").write_text(value)
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "JSON object"):
                self.check()

    def test_empty_object_is_not_an_unstamped_checkout(self):
        (self.root / "release-version.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "commit"):
            self.check()

    def mirror_state(self):
        return {p.relative_to(self.root): (p.read_bytes(), p.stat().st_mode)
                for p in self.root.rglob("*") if p.is_file()}

    def test_repeated_stamp_cannot_replace_the_original_source_version(self):
        args = ("stamp", "--channel", "stable", "--sha", "a" * 40,
                "--build", "101", "--base-version", "3.0.1")
        with contextlib.redirect_stdout(io.StringIO()):
            self.run_cli(*args)
        before = self.mirror_state()
        with self.assertRaisesRegex(ValueError, "already stamped"):
            self.run_cli(*args)
        self.assertEqual(self.mirror_state(), before)
        self.assertEqual(json.loads((self.root / "release-version.json").read_text())["source_version"], "3.0.0")

    def test_stamp_identity_is_required_before_platform_validation(self):
        data = version.describe("stable", 1, "a" * 40, "20261212", self.root)
        for key, invalid in (("commit", ["abc", "A" * 40, 4, None]), ("channel", ["", "dev", [], None])):
            for value in invalid:
                item = dict(data, platforms=[])
                if value is None:
                    del item[key]
                else:
                    item[key] = value
                (self.root / "release-version.json").write_text(json.dumps(item))
                with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                    self.check()

    def test_android_version_code_must_be_a_complete_integer(self):
        gradle = self.root / "apps/android/app/build.gradle.kts"
        original = gradle.read_text(encoding="utf-8")
        for expression in ("1 + 1", "1L", "1_000", "1.toInt()"):
            gradle.write_text(original.replace("versionCode = 1", "versionCode = " + expression), encoding="utf-8")
            before = self.mirror_state()
            with self.subTest(expression=expression):
                with self.assertRaisesRegex(ValueError, "versionCode"):
                    self.check()
                with self.assertRaisesRegex(ValueError, "version markers"):
                    self.run_cli("set", "3.1.0")
                self.assertEqual(self.mirror_state(), before)

    def test_set_prepares_all_replacements_and_restores_every_installed_mirror(self):
        data = version.describe("nightly", 123, "a" * 40, "20261212", self.root)
        with contextlib.redirect_stdout(io.StringIO()):
            version.stamp(data, self.root)
        before = self.mirror_state()
        replace = os.replace

        def fail_last(source, target):
            if target == self.root / "VERSION":
                self.assertNotEqual((self.root / "Cargo.toml").read_bytes(), before[Path("Cargo.toml")][0])
                raise OSError("installation failed")
            replace(source, target)

        with mock.patch.object(version.os, "replace", side_effect=fail_last), self.assertRaisesRegex(OSError, "installation"):
            self.run_cli("set", "3.1.0")
        self.assertEqual(self.mirror_state(), before)
        with mock.patch.object(version, "check", side_effect=ValueError("validation")), self.assertRaisesRegex(ValueError, "validation"):
            self.run_cli("set", "3.1.0")
        self.assertEqual(self.mirror_state(), before)

    def test_read_only_mirror_is_not_replaced_in_a_writable_directory(self):
        project = self.root / "apps/apple/project.yml"
        mode = project.stat().st_mode
        project.chmod(0o444)
        try:
            before = self.mirror_state()
            with mock.patch.object(version.os, "replace") as install, self.assertRaises(PermissionError):
                self.run_cli("set", "3.1.0")
            install.assert_not_called()
            self.assertEqual(self.mirror_state(), before)
        finally:
            project.chmod(mode)

    def test_staging_failure_never_starts_installation(self):
        before = self.mirror_state()
        create = tempfile.NamedTemporaryFile

        def fail_late(**kwargs):
            if kwargs["dir"] == self.root / "scripts":
                raise OSError("staging failed")
            return create(**kwargs)

        with mock.patch.object(version.tempfile, "NamedTemporaryFile", side_effect=fail_late), \
                mock.patch.object(version.os, "replace") as install, self.assertRaisesRegex(OSError, "staging"):
            self.run_cli("set", "3.1.0")
        install.assert_not_called()
        self.assertEqual(self.mirror_state(), before)

    def test_output_write_and_close_failures_never_install_edits(self):
        before = self.mirror_state()
        args = ("stamp", "--channel", "stable", "--sha", "a" * 40,
                "--build", "101", "--base-version", "3.0.1", "--github-output")
        for operation in ("write", "short", "close"):
            destination = mock.MagicMock()
            if operation == "write":
                destination.__enter__.return_value.write.side_effect = OSError("write")
            elif operation == "short":
                destination.__enter__.return_value.write.return_value = 0
            else:
                destination.__enter__.return_value.write.side_effect = len
                destination.__exit__.side_effect = OSError("close")
            with self.subTest(operation=operation), mock.patch.dict(os.environ, GITHUB_OUTPUT="fixture"), \
                    mock.patch.object(version, "open", return_value=destination, create=True), \
                    mock.patch.object(version.os, "replace") as install, \
                    contextlib.redirect_stdout(io.StringIO()), \
                    self.assertRaisesRegex(OSError, "Incomplete" if operation == "short" else operation):
                self.run_cli(*args)
            install.assert_not_called()
            self.assertEqual(self.mirror_state(), before)
        output = self.root / "outputs"
        with mock.patch.dict(os.environ, GITHUB_OUTPUT=str(output)), contextlib.redirect_stdout(io.StringIO()):
            self.run_cli(*args)
        self.assertIn("source_version=3.0.0", output.read_text(encoding="utf-8"))
        self.check()

    def test_install_failure_retries_a_transient_restore_and_reports_persistent_failure(self):
        first, second, last = (self.root / name for name in ("first", "second", "last"))
        for path in (first, second, last):
            path.write_bytes(b"old")
        replace, original_open = os.replace, Path.open
        failures = {first: 1, second: 2}

        def fail_last(source, target):
            if target == last:
                raise OSError("installation failed")
            replace(source, target)

        def flaky_open(path, mode="r", **kwargs):
            if mode == "r+b" and failures[path]:
                failures[path] -= 1
                raise OSError("restore failed")
            return original_open(path, mode, **kwargs)

        with mock.patch.object(version.os, "replace", side_effect=fail_last), \
                mock.patch.object(Path, "open", flaky_open), self.assertRaisesRegex(OSError, "installation") as error:
            with version.install_edits({path: "new contents" for path in (first, second, last)}):
                pass
        self.assertEqual(error.exception.__notes__, [f"Could not restore {second}: restore failed"])
        self.assertEqual([path.read_bytes() for path in (first, second, last)], [b"old", b"new contents", b"old"])

    def test_stamp_checks_output_before_modifying_sources(self):
        for output in ("", str(self.root), str(self.root / "VERSION")):
            with self.subTest(output=output), mock.patch.dict(os.environ, GITHUB_OUTPUT=output):
                with self.assertRaises((ValueError, OSError)):
                    self.run_cli("stamp", "--channel", "stable", "--sha", "a" * 40,
                                 "--build", "101", "--base-version", "3.0.1", "--github-output")
                self.assertFalse((self.root / "release-version.json").exists())
                self.assertEqual(version.base_version(self.root), "3.0.0")
                self.check()

    def test_github_output_cannot_alias_the_not_yet_created_stamp(self):
        stamp = self.root / "release-version.json"
        before = self.mirror_state()
        args = ("stamp", "--channel", "stable", "--sha", "a" * 40,
                "--build", "101", "--base-version", "3.0.1", "--github-output")
        for path in (stamp, self.root / "apps" / ".." / stamp.name):
            with self.subTest(path=path), mock.patch.dict(os.environ, GITHUB_OUTPUT=str(path)), \
                    mock.patch.object(version, "install_edits") as stage:
                with self.assertRaisesRegex(ValueError, "separate from version files"):
                    self.run_cli(*args)
                stage.assert_not_called()
                self.assertFalse(stamp.exists())
                self.assertEqual(self.mirror_state(), before)
        output = self.root / "github-output"
        with mock.patch.dict(os.environ, GITHUB_OUTPUT=str(output)):
            self.run_cli(*args)
        self.assertIn("version=3.0.1\n", output.read_text(encoding="utf-8"))
        self.assertEqual(json.loads(stamp.read_bytes())["version"], "3.0.1")

    def test_bad_late_marker_preserves_all_mirrors_and_stamp(self):
        gradle = self.root / "apps/android/app/build.gradle.kts"
        original = gradle.read_text(encoding="utf-8")
        (self.root / "release-version.json").write_text("existing stamp")
        for text in (original.replace("versionName", "missing"), original + '        versionName = "3.0.0"'):
            gradle.write_text(text, encoding="utf-8")
            before = self.mirror_state()
            for command in (["set", "3.0.1"], ["stamp", "--channel", "stable", "--sha", "a" * 40,
                                             "--build", "101", "--base-version", "3.0.1"]):
                with self.subTest(command=command), mock.patch.object(Path, "write_text") as write:
                    with self.assertRaisesRegex(ValueError, "version markers"):
                        self.run_cli(*command)
                    write.assert_not_called()
                    self.assertEqual(self.mirror_state(), before)
                    self.assertEqual((self.root / "release-version.json").read_text(), "existing stamp")

    def test_numeric_version_constraints(self):
        for invalid in ("03.0.0", "3.0", "3.0.0-nightly", "3.0.70000", "../main", "3.0.0\ninjected"):
            (self.root / "VERSION").write_text(invalid)
            with self.assertRaises(ValueError):
                version.base_version(self.root)

    def test_version_bump_preserves_utf8_with_windows_text_defaults(self):
        cargo = self.root / "Cargo.toml"
        marker = "# UTF-8: Māori — 日本語\n"
        cargo.write_text(cargo.read_text(encoding="utf-8") + marker, encoding="utf-8")
        (self.root / "VERSION").write_text("3.1.0\n", encoding="utf-8")
        read_text, temporary_file = Path.read_text, tempfile.NamedTemporaryFile

        def windows_read(path, *args, **kwargs):
            kwargs.setdefault("encoding", "cp1252")
            return read_text(path, *args, **kwargs)

        def windows_stage(*args, **kwargs):
            kwargs.setdefault("encoding", "cp1252")
            return temporary_file(*args, **kwargs)

        with mock.patch.object(Path, "read_text", windows_read), \
                mock.patch.object(tempfile, "NamedTemporaryFile", windows_stage):
            version.sync("3.1.0", root=self.root)
            self.check()
        self.assertIn(marker, cargo.read_text(encoding="utf-8"))


class DesktopTargetTests(unittest.TestCase):
    def test_package_verifies_and_copies_from_same_target_outside_checkout(self):
        data = {"channel": "stable", "version": "3.0.0", "base_version": "3.0.0",
                "build": 1, "commit": "a" * 40, "tag": "v3.0.0"}
        with tempfile.TemporaryDirectory() as folder, contextlib.chdir(folder):
            root = Path.cwd() / "checkout"
            (root / "assets/shaders").mkdir(parents=True)
            for target in (None, "relative target", str(Path.cwd() / "absolute target")):
                build = root / (target or "target") / "release"
                app = build / "Cinlum.app"
                (app / "Contents/MacOS").mkdir(parents=True)
                info = {"CFBundleIdentifier": "com.cinlum.desktop", "CFBundleShortVersionString": "3.0.0",
                        "CFBundleVersion": "1", "LSMinimumSystemVersion": "15.0"}
                (app / "Contents/Info.plist").write_bytes(release.plistlib.dumps(info))
                for platform, relative in (("windows-x64", "cinlum.exe"), ("macos-arm64", "Cinlum.app/Contents/MacOS/Cinlum")):
                    binary = build / relative
                    binary.write_bytes(str(binary).encode())
                    env = {} if target is None else {"CARGO_TARGET_DIR": target}

                    def check_stage(args, cwd):
                        if args[0] == "ditto":
                            self.assertEqual((Path(args[-2]) / relative).read_bytes(), binary.read_bytes())

                    with self.subTest(target=target, platform=platform), mock.patch.dict(os.environ, env, clear=True), \
                            mock.patch.object(release, "metadata", return_value=data), \
                            mock.patch.object(release, "verify_binary") as verify, \
                            mock.patch.object(release.subprocess, "check_output", return_value="minos 15.0"), \
                            mock.patch.object(release, "run", side_effect=check_stage) as run:
                        output = release.package(platform, root)
                        verify.assert_called_once_with(binary, data, platform, root)
                        self.assertIn(str(binary), [arg for call in run.call_args_list for arg in call.args[0]])
                        if platform.startswith("macos"):
                            self.assertEqual(run.call_args.args[0][0], "ditto")
                        else:
                            with zipfile.ZipFile(output) as archive:
                                self.assertEqual(archive.read("Cinlum/cinlum.exe"), binary.read_bytes())


class WindowsArchiveTests(unittest.TestCase):
    def test_complete_notice_bundle_fits_downloads_with_outer_zip_directory(self):
        # Use the real notice bundler and the largest supported build number so
        # a new upstream license path cannot silently break normal extraction.
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stage = root / "Cinlum-65535.65535.65535-nightly.20261212.2100000000-windows-x64"
            stage.mkdir()
            module("credits").bundle(stage / "licenses")
            output = root / (stage.name + ".zip")
            release.zip_directory(stage, output)
            expected = {"Cinlum/" + path.relative_to(stage).as_posix()
                        for path in stage.rglob("*") if path.is_file()}
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(set(archive.namelist()), expected)
                for member in archive.namelist():
                    extracted = PureWindowsPath("C:/Users") / ("u" * 20) / "Downloads" / output.stem / member
                    self.assertLessEqual(len(str(extracted).encode("utf-16-le")) // 2 + 1, 260, member)

    def test_oversized_notice_path_fails_before_creating_zip(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stage = root / "s"
            notice = stage / ("nested" * 17) / "LICENSE.txt"
            notice.parent.mkdir(parents=True)
            notice.write_bytes(b"Upstream copyright and license must remain intact.\n")
            output = root / ("Cinlum-" + "x" * 105 + ".zip")
            extracted = (PureWindowsPath("C:/Users") / ("u" * 20) / "Downloads" / output.stem
                         / "Cinlum" / notice.relative_to(stage).as_posix())
            self.assertGreater(len(str(extracted).encode("utf-16-le")) // 2 + 1, 260)
            with self.assertRaisesRegex(ValueError, "Windows archive path exceeds"):
                release.zip_directory(stage, output)
            self.assertFalse(output.exists())


class ReleaseCompletenessTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.data = {"name": "Cinlum", "version": "3.0.0", "commit": "d" * 40, "channel": "stable"}
        for platform in release.REQUIRED_KINDS:
            suffix = ".apk" if platform == "android" else ".tar.gz" if platform in {"source", "linux-x64", "linux-arm64"} else ".zip"
            (self.root / f"Cinlum-3.0.0-{platform}{suffix}").write_bytes(b"fixture-artifact-" + platform.encode())
        self.identity = {"schema_version": 1, "certificate_sha256": "a" * 64,
                         "apk_sha256": release.digest(self.root / "Cinlum-3.0.0-android.apk")}

    def tearDown(self):
        self.temp.cleanup()

    def test_complete_set_is_hashed_with_manifest(self):
        manifest = release.finalize(self.root, self.data, self.identity, notes="Changes by @alice")
        self.assertEqual(len(manifest["artifacts"]), 6)
        self.assertEqual(manifest["macos_architectures"], ["arm64"])
        self.assertEqual(manifest["android_signing_certificate_sha256"], "a" * 64)
        checksums = (self.root / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(len(checksums), 7)
        for line in checksums:
            checksum, filename = line.split("  ", 1)
            self.assertEqual(checksum, release.digest(self.root / filename))

    def test_intel_archive_cannot_be_added_to_new_release(self):
        (self.root / "Cinlum-3.0.0-macos-x64.zip").write_bytes(b"old package")
        with self.assertRaisesRegex(ValueError, "Unexpected release asset"):
            release.finalize(self.root, self.data, self.identity, notes="Changes")

    def test_blank_notes_prevent_manifest_creation(self):
        with self.assertRaisesRegex(ValueError, "Release notes"):
            release.finalize(self.root, self.data, self.identity, notes="  \n")
        self.assertFalse((self.root / "release-manifest.json").exists())

    def test_android_without_verified_identity_cannot_create_manifest(self):
        with self.assertRaisesRegex(ValueError, "signing identity"):
            release.finalize(self.root, self.data, notes="Changes by @alice")
        self.assertFalse((self.root / "release-manifest.json").exists())

    def test_identity_for_other_apk_cannot_create_manifest(self):
        (self.root / "Cinlum-3.0.0-android.apk").write_bytes(b"different artifact")
        with self.assertRaisesRegex(ValueError, "different APK"):
            release.finalize(self.root, self.data, self.identity, notes="Changes by @alice")
        self.assertFalse((self.root / "release-manifest.json").exists())

    def test_missing_platform_prevents_manifest(self):
        (self.root / "Cinlum-3.0.0-android.apk").unlink()
        with self.assertRaisesRegex(ValueError, "Missing.*android"):
            release.finalize(self.root, self.data, notes="Changes by @alice")
        self.assertFalse((self.root / "release-manifest.json").exists())

    def test_unexpected_or_wrong_version_asset_is_rejected(self):
        (self.root / "Cinlum-2.0.0-windows-x64.zip").write_bytes(b"wrong-version")
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            release.finalize(self.root, self.data, notes="Changes by @alice")

    def test_empty_binary_is_rejected(self):
        (self.root / "Cinlum-3.0.0-android.apk").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "Empty"):
            release.finalize(self.root, self.data, notes="Changes by @alice")

    def test_unsigned_android_name_cannot_be_a_release_asset(self):
        self.assertIsNone(release.classify("Cinlum-3.0.0-android-unsigned.apk", "3.0.0"))


class BuiltIdentityTests(unittest.TestCase):
    def test_correct_compiled_identity_is_accepted(self):
        expected = dict(name="Cinlum", version="3.0.0", commit="a" * 40, build=101, channel="stable")
        actual = dict(expected, os="macos", arch="aarch64")
        release.validate_identity(actual, expected, "macos-arm64")

    def test_stale_or_wrong_platform_binary_is_rejected(self):
        expected = dict(name="Cinlum", version="3.0.0", commit="a" * 40, build=101, channel="stable")
        actual = dict(expected, os="linux", arch="x86_64")
        for field, value in (("commit", "b" * 40), ("build", 1), ("version", "2.0.0"), ("arch", "aarch64"), ("os", "windows"), ("channel", "nightly")):
            with self.subTest(field=field), self.assertRaises(ValueError):
                release.validate_identity(dict(actual, **{field: value}), expected, "linux-x64")


if __name__ == "__main__":
    unittest.main()
