#!/usr/bin/env python3
"""Keep release credits independent of source layout and host platform."""

import importlib.util
import io
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import subprocess
import sys
import tempfile
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / "credits.py"
SPEC = importlib.util.spec_from_file_location("cinlum_credits", SCRIPT)
CREDITS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CREDITS)


class CreditsSourceLayoutTests(unittest.TestCase):
    def test_notice_replacement_rejects_source_aliases_and_preserves_output_on_copy_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            source = root / "external/licenses"
            source.mkdir(parents=True)
            licenses = root / "licenses"
            licenses.symlink_to(source, target_is_directory=True)
            destination = root / "bundle"
            for name in ("android-dependencies.json", "rust-dependencies.json"):
                (source / name).write_text("{}")
            for name in CREDITS.PROJECT_FILES:
                (root / name).write_text("notice")
            with mock.patch.object(CREDITS, "ROOT", root), mock.patch.object(CREDITS, "LICENSES", licenses), \
                    mock.patch.object(CREDITS, "verify_android_inputs"), mock.patch.object(CREDITS, "verify_apple_inputs"):
                for alias in (root, source, source.parent, source / "nested"):
                    with self.subTest(alias=alias), self.assertRaisesRegex(ValueError, "separate staging"):
                        CREDITS.bundle(alias)
                CREDITS.bundle(destination)
                old = destination / "licenses/old.txt"
                old.write_text("last complete output")
                (root / "TRADEMARKS.md").unlink()
                with self.assertRaises(FileNotFoundError):
                    CREDITS.bundle(destination)
                self.assertEqual(old.read_text(), "last complete output")
                self.assertEqual(list(destination.glob(".notices-*")), [])

    def test_only_active_provenance_pins_count(self):
        for relative, error, replacement in (
                ("rust-toolchain.toml", "Rust standard-library", '[toolchain]\nchannel = "changed"'),
                ("apps/apple/project.yml", "MPVKit", "packages:\n  MPVKit:\n    revision: " + "1" * 40),
                ("scripts/apple-codecs.py", "FFmpeg", 'REVISION = "' + "1" * 40 + '"')):
            path = CREDITS.ROOT / relative
            commented = "\n".join("# " + line for line in path.read_text(encoding="utf-8").splitlines())
            read = Path.read_text

            def changed(source, *args, **kwargs):
                return commented + "\n" + replacement if source == path else read(source, *args, **kwargs)

            with self.subTest(path=relative), mock.patch.object(Path, "read_text", changed), \
                    self.assertRaisesRegex(ValueError, error):
                CREDITS.verify_static_inputs()

    def test_xcodegen_pin_is_scoped_to_the_direct_package_setting(self):
        expected = "a" * 40
        project = (f"packages:\n  Other:\n    revision: {'b' * 40}\n  MPVKit: # active\n"
                   f"    revision: '{expected}' # selected\n    nested:\n      revision: {'c' * 40}\n")
        self.assertEqual(CREDITS.mpvkit_revision(project), expected)
        self.assertIsNone(CREDITS.mpvkit_revision(project + "    revision: " + "d" * 40))
        self.assertIsNone(CREDITS.mpvkit_revision(project.replace("MPVKit:", "Different:")))

    def test_bundle_checks_android_notices_and_source_metadata_before_copying(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            licenses = root / "licenses"
            licenses.mkdir()
            destination = root / "bundle"
            package = {field: [{"path": "licenses/" + field, "sha256": CREDITS.sha256(b"valid")}]
                       for field in ("notices", "source_metadata")}
            (licenses / "android-dependencies.json").write_text(json.dumps({"packages": [package]}))
            for field in package:
                (licenses / field).write_bytes(b"valid")
            with mock.patch.object(CREDITS, "ROOT", root), mock.patch.object(CREDITS, "LICENSES", licenses):
                CREDITS.verify_android_inputs()
                for field in package:
                    for missing in (True, False):
                        if missing:
                            (licenses / field).unlink()
                        else:
                            (licenses / field).write_bytes(b"changed")
                        with self.subTest(field=field, missing=missing), self.assertRaisesRegex(ValueError, field):
                            CREDITS.bundle(destination)
                        self.assertFalse(destination.exists())
                    (licenses / field).write_bytes(b"valid")

    def test_generation_and_bundling_require_intact_apple_archive(self):
        manifest = CREDITS.LICENSES / "apple/dependencies.json"
        files = json.loads(manifest.read_bytes())["files"]
        self.assertEqual({entry["path"] for entry in files},
                         {f"licenses/apple/{name}" for name in (
                             "FFmpeg-COPYING.LGPLv2.1", "FFmpeg-COPYING.LGPLv3", "FFmpeg-LICENSE.md",
                             "MPVKit-LGPL-3.0.txt", "MPVKit-Package.swift")})
        read_bytes, iterdir = Path.read_bytes, Path.iterdir
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary) / "bundle"
            for entry in files:
                target = CREDITS.ROOT / entry["path"]
                for missing in (True, False):
                    with self.subTest(path=target.name, missing=missing), \
                            mock.patch.object(Path, "iterdir", lambda p: (f for f in iterdir(p) if not missing or f != target)), \
                            mock.patch.object(Path, "read_bytes", lambda p: b"changed" if not missing and p == target else read_bytes(p)):
                        with self.assertRaisesRegex(ValueError, "Apple notice"):
                            CREDITS.generate()
                        with self.assertRaisesRegex(ValueError, "Apple notice"):
                            CREDITS.bundle(destination)
                        self.assertFalse(destination.exists())

    def test_apple_notice_inventory_must_be_complete_and_unique(self):
        manifest = CREDITS.LICENSES / "apple/dependencies.json"
        data = json.loads(manifest.read_bytes())
        files = data.pop("files")
        read = Path.read_text
        for invalid in (None, [], files[:-1], files + files[:1]):
            contents = json.dumps(data if invalid is None else {**data, "files": invalid})

            def changed(path, *args, **kwargs):
                return contents if path == manifest else read(path, *args, **kwargs)

            with self.subTest(files=invalid), mock.patch.object(Path, "read_text", changed), \
                    self.assertRaisesRegex(ValueError, "Apple notice"):
                CREDITS.verify_apple_inputs()

    def test_missing_provenance_manifest_stops_verification(self):
        for relative in ("asset-sources.json", "standard/sources.json", "rust-std/source.json",
                         "tooling/sources.json", "apple/dependencies.json", "android-dependencies.json"):
            missing = CREDITS.LICENSES / relative
            read_text, is_file = Path.read_text, Path.is_file

            def read(path, *args, **kwargs):
                if path == missing:
                    raise FileNotFoundError(path)
                return read_text(path, *args, **kwargs)

            with self.subTest(relative=relative), mock.patch.object(Path, "read_text", read), \
                    mock.patch.object(Path, "is_file", lambda path: path != missing and is_file(path)):
                with self.assertRaises((FileNotFoundError, ValueError)):
                    CREDITS.verify_static_inputs()

    @unittest.skipUnless((CREDITS.ROOT / ".git").exists(), "Source archives have no Git index")
    def test_catalog_notices_are_tracked_and_match_hashes(self):
        tracked = set(subprocess.check_output(
            ["git", "ls-files", "-z", "--", "licenses"], cwd=CREDITS.ROOT,
        ).decode("utf-8").split("\0"))
        for package, record in CREDITS.read_overrides().items():
            for notice in record["files"]:
                with self.subTest(package=package, path=notice["path"]):
                    self.assertIn(notice["path"], tracked)

    def test_freetype_pcf_notice_is_part_of_generated_inventory(self):
        inventory = json.loads((CREDITS.LICENSES / "rust-dependencies.json").read_bytes())
        package = next(item for item in inventory["packages"] if item["name"] == "freetype-sys")
        notice = next(item for item in package["notices"] if item["path"].endswith("freetype2/src/pcf/README"))
        content = (CREDITS.ROOT / notice["path"]).read_bytes()
        self.assertIn(b"Copyright (C) 2000 by Francesco Zappa Nardelli", content)
        self.assertIn(b"Permission is hereby granted", content)
        self.assertEqual(CREDITS.sha256(content), notice["sha256"])

    def test_notice_order_matches_on_posix_and_windows_paths(self):
        notices = {
            "LICENSE": b"Root license\r\n",
            "copyright": b"Original copyright\n",
            "docs/LICENSE": b"Nested license\n",
            "docs-other/LICENSE": b"Another nested license\n",
            "THIRD_PARTY_NOTICES.md": b"Additional notices\n",
        }

        class FixtureIO:
            def rglob(self, pattern):
                return (self / relative for relative in notices)

            def is_file(self):
                return True

            def is_symlink(self):
                return False

            def read_bytes(self):
                return notices[self.relative_to("fixture").as_posix()]

        class PosixFixturePath(FixtureIO, PurePosixPath):
            pass

        class WindowsFixturePath(FixtureIO, PureWindowsPath):
            pass

        posix = CREDITS.source_notices(PosixFixturePath("fixture"))
        windows = CREDITS.source_notices(WindowsFixturePath("fixture"))
        expected = ["LICENSE", "THIRD_PARTY_NOTICES.md", "copyright",
                    "docs/LICENSE", "docs-other/LICENSE"]
        self.assertEqual(list(posix), expected)
        self.assertEqual(list(windows), expected)
        self.assertEqual(windows, notices)

    def test_utf8_metadata_and_credit_files_under_windows_codepage_defaults(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            licenses = root / "licenses"
            licenses.mkdir()
            (licenses / "upstream-sources.json").write_bytes(b"[]\n")
            (licenses / "credits-header.md").write_bytes("# Credits for \u0141ukasz\n".encode("utf-8"))
            source = "registry+https://github.com/rust-lang/crates.io-index"
            (root / "Cargo.lock").write_bytes(
                ('version = 4\n\n[[package]]\nname = "example"\nversion = "1.0.0"\n'
                 f'source = "{source}"\nchecksum = "' + "a" * 64 + '"\n').encode("utf-8")
            )
            dependency = root / "dependency"
            dependency.mkdir()
            (dependency / "LICENSE").write_bytes(b"MIT notice fixture\n")
            package = {"id": "example@1.0.0", "name": "example", "version": "1.0.0",
                       "license": "MIT", "source": source, "authors": ["\u0141ukasz"],
                       "manifest_path": str(dependency / "Cargo.toml")}
            payload = json.dumps({"workspace_members": [], "packages": [package]}, ensure_ascii=False).encode("utf-8")
            original_output, original_open = subprocess.check_output, io.open

            def metadata_output(args, **kwargs):
                return original_output([sys.executable, "-c", "import sys; sys.stdout.buffer.write(" + repr(payload) + ")"], **kwargs)

            def windows_text_open(file, mode="r", buffering=-1, encoding=None, *args, **kwargs):
                if "b" not in mode and encoding in (None, "locale"):
                    encoding = "cp1252"
                return original_open(file, mode, buffering, encoding, *args, **kwargs)

            with mock.patch.object(CREDITS, "ROOT", root), \
                    mock.patch.object(CREDITS, "LICENSES", licenses), \
                    mock.patch.object(CREDITS, "verify_static_inputs"), \
                    mock.patch.object(subprocess, "_text_encoding", return_value="cp1252"), \
                    mock.patch.object(subprocess, "check_output", side_effect=metadata_output), \
                    mock.patch.object(io, "open", side_effect=windows_text_open):
                generated, _ = CREDITS.generate()
            inventory = json.loads(generated[Path("licenses/rust-dependencies.json")])
            self.assertEqual(inventory["packages"][0]["authors"], ["\u0141ukasz"])
            self.assertIn("\u0141ukasz", generated[Path("CREDITS.md")].decode("utf-8"))

    def test_lockfile_checksums_are_identical_with_and_without_vendor_metadata(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            licenses = root / "licenses"
            licenses.mkdir()
            (licenses / "upstream-sources.json").write_text("[]\n")
            (licenses / "credits-header.md").write_text("# Fixture credits\n")
            source = "registry+https://github.com/rust-lang/crates.io-index"
            checksum = "a" * 64
            (root / "Cargo.lock").write_text(
                'version = 4\n\n[[package]]\nname = "example"\nversion = "1.0.0"\n'
                f'source = "{source}"\nchecksum = "{checksum}"\n'
            )
            dependency = root / "dependency"
            dependency.mkdir()
            (dependency / "LICENSE").write_bytes(b"Copyright upstream\r\nMIT license fixture\r\n")
            package = {
                "id": "example@1.0.0", "name": "example", "version": "1.0.0",
                "license": "MIT", "source": source,
                "manifest_path": str(dependency / "Cargo.toml"),
            }
            metadata = json.dumps({"workspace_members": [], "packages": [package]})
            with mock.patch.object(CREDITS, "ROOT", root), \
                    mock.patch.object(CREDITS, "LICENSES", licenses), \
                    mock.patch.object(CREDITS, "verify_static_inputs"), \
                    mock.patch.object(CREDITS.subprocess, "check_output", return_value=metadata):
                cached, _ = CREDITS.generate()
                (dependency / ".cargo-checksum.json").write_text(
                    json.dumps({"package": checksum, "files": {}})
                )
                vendored, _ = CREDITS.generate()
            self.assertEqual(cached, vendored)
            inventory = json.loads(cached[Path("licenses/rust-dependencies.json")])
            self.assertEqual(inventory["packages"][0]["source_checksum"], checksum)


if __name__ == "__main__":
    unittest.main()
