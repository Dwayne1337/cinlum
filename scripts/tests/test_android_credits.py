#!/usr/bin/env python3
"""Preserve Android upstream bytes and provenance under portable archive paths."""

import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock
import zipfile


SPEC = importlib.util.spec_from_file_location(
    "cinlum_android_credits", Path(__file__).resolve().parents[1] / "android-credits.py"
)
CREDITS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CREDITS)


class AndroidCreditStorageTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / "licenses/standard").mkdir(parents=True)
        (self.root / "licenses/standard/MIT.txt").write_bytes(b"Standard MIT text\r\n")
        (self.root / "licenses/android-overrides.json").write_text("{}\n", encoding="utf-8")
        self.pom = self.root / "component-1.0.pom"
        self.pom.write_bytes(
            b'<?xml version="1.0" encoding="UTF-8"?>\r\n'
            b'<project xmlns="http://maven.apache.org/POM/4.0.0">\r\n'
            b'<licenses><license><name>MIT</name><url>https://opensource.org/license/mit</url>'
            b'</license></licenses></project>\r\n'
        )
        patcher = mock.patch.object(CREDITS, "ROOT", self.root)
        patcher.start()
        self.addCleanup(patcher.stop)

    @mock.patch.object(CREDITS.subprocess, "check_call")
    def test_lock_refresh_includes_compile_classpaths(self, run):
        CREDITS.resolve(self.root / "inventory.json", write_locks=True)
        args = run.call_args.args[0]
        self.assertIn(":app:dependencies", args)
        self.assertIn("--write-locks", args)
        CREDITS.resolve(self.root / "inventory.json")
        args = run.call_args.args[0]
        self.assertNotIn(":app:dependencies", args)
        self.assertNotIn("--write-locks", args)

    def test_rejects_lock_refresh_with_resolved_inventory(self):
        resolved = self.root / "resolved.json"
        resolved.write_text(json.dumps([self.package("fixture")]), encoding="utf-8")
        argv = ["android-credits.py", "--write", "--write-locks", "--resolved", str(resolved)]
        with mock.patch.object(CREDITS.sys, "argv", argv), mock.patch.object(CREDITS, "resolve") as resolve:
            with mock.patch.object(CREDITS.sys, "stderr", new_callable=io.StringIO) as stderr:
                with self.assertRaises(SystemExit) as error:
                    CREDITS.main()
        self.assertEqual(error.exception.code, 2)
        self.assertIn("--resolved", stderr.getvalue().splitlines()[-1])
        resolve.assert_not_called()
        self.assertFalse((self.root / "licenses/android-dependencies.json").exists())

    def archive(self, filename, entries):
        path = self.root / filename
        with zipfile.ZipFile(path, "w") as archive:
            for name, data in entries.items():
                archive.writestr(name, data)
        return str(path)

    def package(self, name, artifacts=(), poms=None):
        return {"group": "org.example", "name": name, "version": "1.0",
                "scopes": ["releaseRuntimeClasspath"], "artifacts": list(artifacts),
                "poms": poms if poms is not None else [str(self.pom)]}

    def test_shared_notice_bytes_retain_every_artifact_and_nested_entry(self):
        notice = "Copyright \u0141ukasz\r\nOriginal upstream notice.\r\n".encode("utf-8")
        nested = io.BytesIO()
        with zipfile.ZipFile(nested, "w") as archive:
            archive.writestr("META-INF/LICENSE.txt", notice)
        aar = self.archive("first-1.0.aar", {
            "classes.jar": nested.getvalue(), "META-INF/NOTICE.md": notice,
        })
        jar = self.archive("first-1.0-tests.jar", {"COPYING": notice})
        other = self.archive("second-1.0.jar", {"licenses/LICENSE": notice})
        raw = [self.package("first", [jar, aar]), self.package("second", [other])]
        generated, count = CREDITS.generate(raw)
        digest = hashlib.sha256(notice).hexdigest()
        expected_path = Path("licenses/android/notices") / (digest + ".txt")
        stored = {path: data for path, data in generated.items() if path.parts[:3] == ("licenses", "android", "notices")}
        self.assertEqual(stored, {expected_path: notice})
        self.assertEqual(count, 2)
        inventory = json.loads(generated[Path("licenses/android-dependencies.json")])
        provenance = {(package["id"], item["artifact_filename"], item["archive_entry"], item["sha256"])
                      for package in inventory["packages"] for item in package["notices"]
                      if "artifact_filename" in item}
        self.assertEqual(provenance, {
            ("org.example:first:1.0", "first-1.0.aar", "classes.jar/META-INF/LICENSE.txt", digest),
            ("org.example:first:1.0", "first-1.0.aar", "META-INF/NOTICE.md", digest),
            ("org.example:first:1.0", "first-1.0-tests.jar", "COPYING", digest),
            ("org.example:second:1.0", "second-1.0.jar", "licenses/LICENSE", digest),
        })
        reordered = [dict(package, artifacts=list(reversed(package["artifacts"]))) for package in reversed(raw)]
        self.assertEqual(CREDITS.generate(reordered), (generated, count))

    def test_long_upstream_paths_use_fixed_length_storage_with_full_provenance(self):
        filename = "component-" + "x" * 200 + ".aar"
        entry = "nested/" * 30 + "LICENSE-original.txt"
        notice = b"Original notice\r\n"
        artifact = self.archive(filename, {entry: notice})
        generated, _ = CREDITS.generate([self.package("component", [artifact])])
        inventory = json.loads(generated[Path("licenses/android-dependencies.json")])
        notice_record = inventory["packages"][0]["notices"][0]
        self.assertEqual(notice_record["artifact_filename"], filename)
        self.assertEqual(notice_record["archive_entry"], entry)
        self.assertEqual(generated[Path(notice_record["path"])], notice)
        self.assertEqual(len(notice_record["path"]), 93)
        self.assertTrue(all(len(path.as_posix()) <= 93 for path in generated))

    def test_shared_pom_bytes_preserve_source_filenames_and_parent_order(self):
        alias = self.root / "other-component-1.0.pom"
        alias.write_bytes(self.pom.read_bytes())
        parent = self.root / "parent-2.0.pom"
        parent.write_bytes(b'<project xmlns="http://maven.apache.org/POM/4.0.0">\r\n<name>Parent</name></project>\r\n')
        raw = [self.package("first", poms=[str(self.pom), str(parent)]),
               self.package("second", poms=[str(alias), str(parent)])]
        generated, _ = CREDITS.generate(raw)
        inventory = json.loads(generated[Path("licenses/android-dependencies.json")])
        self.assertEqual([package["id"] for package in inventory["packages"]],
                         ["org.example:first:1.0", "org.example:second:1.0"])
        for package, primary in zip(inventory["packages"], (self.pom, alias), strict=True):
            self.assertEqual([item["source_filename"] for item in package["source_metadata"]], [primary.name, parent.name])
            self.assertEqual([item["parent_index"] for item in package["source_metadata"]], [0, 1])
            for item, original in zip(package["source_metadata"], (primary, parent)):
                data = original.read_bytes()
                digest = hashlib.sha256(data).hexdigest()
                self.assertEqual(item["sha256"], digest)
                self.assertEqual(item["path"], f"licenses/android/poms/{digest}.txt")
                self.assertEqual(generated[Path(item["path"])], data)
        stored = [path for path in generated if path.parts[:3] == ("licenses", "android", "poms")]
        self.assertEqual(len(stored), 2)

    def test_standard_and_override_notices_keep_original_records(self):
        upstream = self.root / "licenses/extra-NOTICE.txt"
        upstream.write_bytes(b"Unmodified override notice\r\n")
        record = {"path": "licenses/extra-NOTICE.txt", "sha256": hashlib.sha256(upstream.read_bytes()).hexdigest(),
                  "source": "https://example.test/NOTICE", "description": "Original override provenance"}
        overrides = {"org.example:component:1.0": {"notices": [record]}}
        (self.root / "licenses/android-overrides.json").write_text(json.dumps(overrides), encoding="utf-8")
        generated, _ = CREDITS.generate([self.package("component")])
        inventory = json.loads(generated[Path("licenses/android-dependencies.json")])
        self.assertEqual(inventory["format_version"], 1)
        self.assertEqual(inventory["packages"][0]["notices"], [
            {"path": "licenses/standard/MIT.txt", "sha256": hashlib.sha256(b"Standard MIT text\r\n").hexdigest()},
            record,
        ])


if __name__ == "__main__":
    unittest.main()
