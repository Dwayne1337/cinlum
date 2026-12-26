"""Platform selection contracts: every nonempty subset, exact gates and payloads."""
from __future__ import annotations

import itertools
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import release_platforms as platforms
import release


class SelectionTests(unittest.TestCase):
    def test_artifact_suffixes_and_packager_classification(self):
        expected = {"android": ".apk", "source": ".tar.gz", "linux-x64": ".tar.gz",
                    "linux-arm64": ".tar.gz", "windows-x64": ".zip",
                    "macos-arm64": ".zip"}
        self.assertEqual({kind: platforms.artifact_suffix(kind) for kind in platforms.ALL_KINDS}, expected)
        for kind, suffix in expected.items():
            self.assertEqual(platforms.artifact_name({"version": "1.0.0"}, kind), f"Cinlum-1.0.0-{kind}{suffix}")
        with self.assertRaises(ValueError):
            platforms.artifact_suffix("unknown")

    def test_windows_installer_owns_a_separate_directory_from_profiles(self):
        old = {"desktop_format": "velopack", "version": "1.0.0"}
        current = {**old, "windows_package_id": "Cinlum.Desktop"}
        self.assertEqual(platforms.artifact_name(old, "windows-x64-update"),
                         "Cinlum-1.0.0-windows-x64-full.nupkg")
        self.assertEqual(platforms.artifact_name(current, "windows-x64-update"),
                         "Cinlum.Desktop-1.0.0-windows-x64-full.nupkg")
        for kind in ("windows-x64", "windows-x64-feed", "linux-x64-update", "macos-arm64-update"):
            self.assertEqual(platforms.artifact_name(current, kind), platforms.artifact_name(old, kind))
        for unsafe in (old, {**old, "windows_package_id": "cinlum"}):
            with self.assertRaisesRegex(ValueError, "Windows"):
                release.make_installer(ROOT, ROOT, "windows-x64", unsafe, ROOT)

    def test_installer_feed_binds_platform_version_size_and_hash(self):
        data = {"desktop_format": "velopack", "version": "1.0.0", "platforms": ["linux"]}
        self.assertEqual(len(platforms.expected_kinds(data)), 7)
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            package = directory / "Cinlum-1.0.0-linux-arm64-full.nupkg"
            package.write_bytes(b"update")
            feed = directory / "releases.linux-arm64.json"
            asset = dict(PackageId="Cinlum", Type="Full", Version="1.0.0", FileName=package.name,
                         Size=6, SHA256=release.digest(package).upper())
            feed.write_text(json.dumps({"Assets": [asset]}))
            release.verify_feed(directory, data, "linux-arm64")
            for key, bad in (("PackageId", "Other"), ("Type", "Delta"), ("Version", "1.0.1"),
                             ("FileName", "Cinlum-1.0.0-linux-x64-full.nupkg"), ("Size", 7), ("SHA256", "0"*64)):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "Invalid update feed"):
                    feed.write_text(json.dumps({"Assets": [{**asset, key: bad}]}))
                    release.verify_feed(directory, data, "linux-arm64")
            (directory / "Cinlum-1.0.0-linux-arm64.tar.gz").write_bytes(b"legacy")
            with self.assertRaisesRegex(ValueError, "Unexpected release asset"):
                release.finalize(directory, data, notes="Changes")

    def test_only_historical_mac_releases_require_an_intel_archive(self):
        old = {"platforms": ["macos"]}
        new = {**old, "macos_architectures": ["arm64"]}
        self.assertEqual(platforms.historical_kinds(old), {"macos-arm64", "macos-x64", "source"})
        self.assertEqual(platforms.historical_kinds(new), {"macos-arm64", "source"})
        with self.assertRaises(ValueError):
            platforms.historical_kinds({**old, "macos_architectures": ["x64"]})
        self.assertNotIn("macos-x64", platforms.INSTALLERS)

    def test_restoring_an_intel_runner_does_not_change_frozen_arm_inventory(self):
        restored = (*platforms.DESKTOP, {"platform": "macos-x64"})
        manifest = {"platforms": ["macos"], "macos_architectures": ["arm64"]}
        with mock.patch.object(platforms, "DESKTOP", restored):
            self.assertIn("macos-x64", platforms.expected_kinds(manifest))
            self.assertEqual(platforms.historical_kinds(manifest), {"macos-arm64", "source"})

    def selections(self):
        for count in range(1, len(platforms.ALL_OS) + 1):
            yield from map(list, itertools.combinations(platforms.ALL_OS, count))

    def test_every_nonempty_os_subset_has_exact_matrices_and_gate(self):
        runners = {
            "linux-x64": "ubuntu-24.04", "linux-arm64": "ubuntu-24.04-arm",
            "windows-x64": "windows-2025", "macos-arm64": "macos-26",
        }
        for selection in self.selections():
            with self.subTest(selection=selection):
                expected = {"source"}
                if "macos" in selection:
                    expected.add("macos-arm64")
                if "linux" in selection:
                    expected.update(("linux-arm64", "linux-x64"))
                if "windows" in selection:
                    expected.add("windows-x64")
                if "android" in selection:
                    expected.add("android")
                data = {"channel": "nightly", "platforms": selection}
                self.assertEqual(platforms.expected_kinds(data), expected)
                plan = platforms.plan(selection)
                rows = plan["desktop_matrix"]["include"]
                actual_desktop = {(row["platform"], row["runner"]) for row in rows}
                expected_desktop = {(name, runners[name]) for name in expected - {"android", "source"}}
                self.assertEqual(actual_desktop, expected_desktop)
                self.assertEqual(len(rows), len(expected_desktop))
                self.assertEqual(plan["has_desktop"], bool(actual_desktop))
                expected_media = (["macos-26"] if "macos" in selection else []) + (
                    ["ubuntu-24.04"] if "linux" in selection else [])
                self.assertCountEqual([row["runner"] for row in rows if row["media"]], expected_media)
                self.assertEqual(plan["has_android"], "android" in selection)
                self.assertEqual(plan["full"], len(selection) == 4)
                jobs = platforms.required_ci_jobs(selection)
                self.assertIn("quality", jobs)
                self.assertIn("dependency-audit", jobs)
                self.assertEqual("desktop" in jobs, bool(actual_desktop))
                bundles = [row for row in rows if row["platform"] != "macos-arm64"]
                self.assertEqual(plan["bundle_matrix"], {"include": bundles})
                self.assertEqual(plan["has_bundles"], bool(bundles))
                self.assertEqual("desktop-package" in jobs, bool(bundles))
                self.assertIn("plan", jobs)
                self.assertEqual("android" in jobs, "android" in selection)
                self.assertEqual("android-emulator" in jobs, "android" in selection)
                self.assertEqual("apple-simulator" in jobs, len(selection) == 4)
                self.assertEqual("apple-device" in jobs, len(selection) == 4)
                result = {job: {"result": "success" if job in jobs else "skipped"}
                          for job in platforms.CI_JOBS}
                platforms.verify_ci_results(selection, result)
                for job in platforms.CI_JOBS:
                    for invalid in ("failure", "cancelled", "skipped" if job in jobs else "success"):
                        broken = {**result, job: {"result": invalid}}
                        with self.assertRaises(ValueError):
                            platforms.verify_ci_results(selection, broken)
                with self.assertRaises(ValueError):
                    platforms.verify_ci_results(selection, {k: v for k, v in result.items() if k != "quality"})

    def test_invalid_or_empty_selection_rejected_and_old_manifest_means_all(self):
        for invalid in ([], ["source"], ["ios"], ["android", "android"], ["Windows"],
                        ["linux", None], "android", None, {}, [True]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                platforms.validate_platforms(invalid)
        self.assertEqual(platforms.validate_platforms(["android", "macos"]), ["macos", "android"])
        self.assertEqual(platforms.expected_kinds({"channel": "nightly"}), platforms.ALL_KINDS)
        self.assertEqual(platforms.expected_kinds({"channel": "stable"}), platforms.ALL_KINDS)
        with self.assertRaisesRegex(ValueError, "Stable releases"):
            platforms.expected_kinds({"channel": "stable", "platforms": ["android"]})

    def test_every_selected_payload_set_is_finalized_and_mandatory_source_is_checked(self):
        for selection in self.selections():
            with self.subTest(selection=selection), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                data = {"channel": "nightly", "platforms": selection,
                        "version": "3.0.0-nightly.20261213.101"}
                expected = platforms.expected_kinds(data)
                filenames = {}
                for kind in expected:
                    suffix = ".apk" if kind == "android" else ".tar.gz" if kind in {
                        "source", "linux-x64", "linux-arm64"} else ".zip"
                    path = root / f"Cinlum-{data['version']}-{kind}{suffix}"
                    path.write_bytes(kind.encode())
                    filenames[kind] = path
                identity = ({"schema_version": 1, "certificate_sha256": "a" * 64,
                             "apk_sha256": release.digest(filenames["android"])}
                            if "android" in expected else None)
                manifest = release.finalize(root, data, identity, notes="Release notes")
                self.assertEqual(set(item["kind"] for item in manifest["artifacts"]), expected)
                self.assertEqual(manifest["platforms"], selection)
                checksums = (root / "SHA256SUMS").read_text().splitlines()
                self.assertEqual(len(checksums), len(expected) + 1)
                for line in checksums:
                    sha, filename = line.split("  ", 1)
                    self.assertEqual(sha, release.digest(root / filename))
                (root / "SHA256SUMS").unlink()
                (root / "release-manifest.json").unlink()
                for kind, path in filenames.items():
                    path.unlink()
                    with self.assertRaisesRegex(ValueError, "Missing release assets"):
                        release.finalize(root, data, notes="Release notes")
                    path.write_bytes(kind.encode())
                extra = platforms.ALL_KINDS - expected
                if extra:
                    kind = sorted(extra)[0]
                    suffix = ".apk" if kind == "android" else ".tar.gz" if kind.startswith("linux") else ".zip"
                    path = root / f"Cinlum-{data['version']}-{kind}{suffix}"
                    path.write_bytes(b"unexpected unselected binary")
                    with self.assertRaisesRegex(ValueError, "Unexpected release asset"):
                        release.finalize(root, data, notes="Release notes")

    def test_matrix_cli_outputs_valid_json_and_booleans(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary) / "output"
            import os
            result = subprocess.run(
                [sys.executable, str(ROOT / "scripts/release_platforms.py"), "plan",
                 "--platforms", '["android"]', "--github-output"],
                env=dict(os.environ, GITHUB_OUTPUT=str(output)), check=True, text=True, capture_output=True,
            )
            fields = dict(line.split("=", 1) for line in output.read_text().splitlines())
            self.assertEqual(json.loads(fields["platforms"]), ["android"])
            self.assertEqual(json.loads(fields["desktop_matrix"]), {"include": []})
            self.assertEqual(fields["has_android"], "true")
            self.assertEqual(fields["has_desktop"], "false")
            self.assertEqual(json.loads(result.stdout)["platforms"], ["android"])


if __name__ == "__main__":
    unittest.main()
