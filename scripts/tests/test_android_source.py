#!/usr/bin/env python3
"""Exercise Android source coverage, download integrity and APK native gates."""

import copy
import hashlib
import importlib.util
import io
from pathlib import Path
import tempfile
import tarfile
import unittest
from unittest import mock
import zipfile


SPEC = importlib.util.spec_from_file_location("cinlum_android_source", Path(__file__).resolve().parents[1] / "android-source.py")
SOURCE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SOURCE)


class AndroidSourceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        output = io.BytesIO()
        with zipfile.ZipFile(output, "w") as archive:
            archive.writestr("Example.java", "class Example {}\n")
        self.payload = output.getvalue()
        self.archive = {
            "id": "maven:example:library:1.0", "kind": "maven-sources",
            "path": "maven/example-sources.jar", "url": "https://example.invalid/sources.jar",
            "sha256": hashlib.sha256(self.payload).hexdigest(), "bytes": len(self.payload),
            "source_files": 1,
        }
        artifacts = [{"filename": "library-1.0.jar", "sha256": "b" * 64}]
        self.packages = {"example:library:1.0": {"artifacts": artifacts}}
        self.manifest = {
            "format_version": 1,
            "packages": [{"id": "example:library:1.0", "artifacts": artifacts,
                          "sources": [self.archive["id"]], "disposition": "source-provided"}],
            "sources": [self.archive],
            "native_libraries": {"libcinlum_core.so": {"sources": []}},
        }

    def test_locked_runtime_change_requires_an_updated_source_review(self):
        SOURCE.validate_manifest(self.manifest, self.packages)
        changed = copy.deepcopy(self.packages)
        changed["example:library:1.0"]["artifacts"][0]["sha256"] = "c" * 64
        with self.assertRaisesRegex(ValueError, "artifact changed"):
            SOURCE.validate_manifest(self.manifest, changed)
        changed["example:added:1.0"] = {"artifacts": []}
        with self.assertRaisesRegex(ValueError, "coverage differs"):
            SOURCE.validate_manifest(self.manifest, changed)

    def test_binary_cannot_be_silently_classified_as_metadata_only(self):
        self.manifest["packages"][0].update(disposition="metadata-only", sources=[])
        with self.assertRaisesRegex(ValueError, "cannot be metadata-only"):
            SOURCE.validate_manifest(self.manifest, self.packages)

    def test_download_is_verified_before_cache_use_and_tampering_fails(self):
        with mock.patch.object(SOURCE.urllib.request, "urlopen", return_value=io.BytesIO(self.payload)) as request:
            path = SOURCE.collect(self.archive, self.root)
            self.assertEqual(path.read_bytes(), self.payload)
            self.assertEqual(SOURCE.collect(self.archive, self.root), path)
            request.assert_called_once()
        path.write_bytes(b"corrupt source")
        with self.assertRaisesRegex(ValueError, "bytes/hash differ"):
            SOURCE.collect(self.archive, self.root)

    def test_same_length_corrupt_download_is_never_installed(self):
        changed = bytearray(self.payload)
        changed[0] ^= 1
        with mock.patch.object(SOURCE.urllib.request, "urlopen", return_value=io.BytesIO(changed)) as request:
            with self.assertRaisesRegex(ValueError, "bytes/hash differ"):
                SOURCE.collect(self.archive, self.root)
            request.assert_called_once()
        self.assertFalse((self.root / self.archive["sha256"]).exists())
        self.assertEqual(list(self.root.iterdir()), [])

    def test_unsafe_bundle_paths_are_rejected(self):
        for value in ("../private", "/absolute", "C:/private", "native\\outside"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                SOURCE.safe_relative(value)

    def test_gitiles_download_timestamps_do_not_change_verified_source_archive(self):
        data = b"native source\n"
        record = {"files": [{"path": "source.cpp", "bytes": len(data), "mode": 0o644,
                             "sha256": hashlib.sha256(data).hexdigest()}]}
        outputs = []
        for timestamp in (1, 2000000000):
            downloaded = self.root / f"download-{timestamp}.tar.gz"
            normalized = self.root / f"normalized-{timestamp}.tar"
            with tarfile.open(downloaded, "w:gz") as archive:
                info = tarfile.TarInfo("source.cpp")
                info.size = len(data)
                info.mode = 0o644
                info.mtime = timestamp
                archive.addfile(info, io.BytesIO(data))
            SOURCE.canonicalize_tar(downloaded, normalized, record)
            outputs.append(normalized.read_bytes())
        self.assertEqual(*outputs)
        record["files"][0]["sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "content changed"):
            SOURCE.canonicalize_tar(downloaded, normalized, record)

    def test_apk_native_library_without_source_coverage_is_rejected(self):
        apk = self.root / "app.apk"
        with zipfile.ZipFile(apk, "w") as archive:
            for abi in SOURCE.SUPPORTED_ABIS:
                archive.writestr(f"lib/{abi}/libcinlum_core.so", b"native fixture")
        SOURCE.verify_apk(apk, self.manifest)
        with zipfile.ZipFile(apk, "a") as archive:
            archive.writestr("lib/arm64-v8a/libunreviewed.so", b"native fixture")
        with self.assertRaisesRegex(ValueError, "differ from verified source coverage"):
            SOURCE.verify_apk(apk, self.manifest)


if __name__ == "__main__":
    unittest.main()
