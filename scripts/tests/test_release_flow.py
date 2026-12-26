"""Exercise the frozen release scope across the scripts that exchange metadata.

No builds, network calls or live GitHub mutations are performed. Artifact files
contain small fixture payloads; their sizes and checksums are real.
"""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import release
import release_channel as channel
import release_notes as notes
import version

SOURCE_SHA, NEWER_MAIN_SHA = "a" * 40, "b" * 40
NOW = dt.datetime(2026, 12, 13, 12, tzinfo=dt.timezone.utc)
MIRRORS = (
    "VERSION", "Cargo.toml", "Cargo.lock", "apps/apple/project.yml",
    "apps/android/app/build.gradle.kts", "scripts/build-desktop.sh",
)
OS_TARGETS = {
    "macos": {"macos-arm64"},
    "windows": {"windows-x64"},
    "linux": {"linux-x64", "linux-arm64"},
    "android": {"android"},
}
EXTENSIONS = {
    "macos-arm64": ".pkg", "windows-x64": ".exe",
    "linux-x64": ".AppImage", "linux-arm64": ".AppImage", "android": ".apk",
    "source": ".tar.gz",
}


class PublishedRepository:
    """Git/GitHub metadata facade backed by finalized local release files."""

    def __init__(self):
        self.data = []
        self.tags = {}

    def releases(self):
        return self.data

    def tag_exists(self, tag):
        return tag in self.tags

    def tag_sha(self, tag):
        return self.tags[tag]

    def is_ancestor(self, older, newer):
        return older == newer or (older == SOURCE_SHA and newer == NEWER_MAIN_SHA)

    def desktop_build_script(self, sha):
        return (Path(__file__).resolve().parents[2] / "scripts/build-desktop.sh").read_text(encoding="utf-8")

    def source_version(self, sha):
        if sha not in {SOURCE_SHA, NEWER_MAIN_SHA}:
            raise AssertionError(f"Unexpected source lookup: {sha}")
        return "3.0.0"

    def manifest(self, item):
        return json.loads(item["_manifest_path"].read_text(encoding="utf-8"))

    def checksum_bytes(self, asset):
        release = next(item for item in self.data if asset in item["assets"])
        return release["_manifest_path"].with_name(asset["name"]).read_bytes()

    def publish(self, metadata, directory):
        item = {
            "id": metadata["build"], "tag_name": metadata["tag"], "draft": False,
            "prerelease": metadata["channel"] == "nightly",
            "published_at": NOW.isoformat(),
            "assets": [
                {"id": index, "name": path.name, "size": path.stat().st_size,
                 "state": "uploaded", "digest": "sha256:" + release.digest(path)}
                for index, path in enumerate(sorted(directory.iterdir()), start=1)
            ],
            "_manifest_path": directory / "release-manifest.json",
        }
        self.tags[metadata["tag"]] = metadata["commit"]
        self.data.append(item)
        return item


class ReleaseFlowTests(unittest.TestCase):
    def outputs(self, candidate, directory):
        directory.mkdir(parents=True)
        github_output = directory / "github-output"
        with mock.patch.dict(os.environ, {
            "GITHUB_OUTPUT": str(github_output),
            "GITHUB_STEP_SUMMARY": str(directory / "summary.md"),
        }):
            channel.write_result(candidate, directory / "candidate.json", github_output=True)
        frozen = json.loads((directory / "candidate.json").read_text(encoding="utf-8"))
        fields = dict(line.split("=", 1) for line in github_output.read_text(encoding="utf-8").splitlines())
        self.assertEqual(frozen["platforms"], json.loads(fields["platforms"]))
        return fields

    def stamp(self, outputs, root):
        for relative in MIRRORS:
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / relative, target)
        (root / "VERSION").write_text("3.0.0\n", encoding="utf-8")
        version.sync("3.0.0", root=root)
        command = [sys.executable, str(ROOT / "scripts/version.py"), "--root", str(root), "stamp"]
        for option, field in (
            ("channel", "channel"), ("build", "build"), ("sha", "commit"),
            ("date", "date"), ("base-version", "base_version"),
            ("source-nightly", "source_nightly"), ("previous-tag", "previous_tag"),
            ("previous-commit", "previous_commit"),
            ("workflow-sha", "workflow_commit"), ("platforms", "platforms"),
            ("source-nightly-platforms", "source_nightly_platforms"),
            ("source-nightly-identity", "source_nightly_identity"),
        ):
            command += ["--" + option, outputs[field]]
        result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        stamped = json.loads((root / "release-version.json").read_text(encoding="utf-8"))
        self.assertEqual(stamped["platforms"], json.loads(outputs["platforms"]))
        self.assertEqual(stamped["source_nightly_platforms"], json.loads(outputs["source_nightly_platforms"]))
        self.assertEqual(stamped["source_nightly_identity"], json.loads(outputs["source_nightly_identity"]))
        self.assertEqual(stamped["commit"], outputs["commit"])
        self.assertEqual(stamped["previous_commit"], outputs["previous_commit"])
        self.assertEqual(stamped["workflow_commit"], outputs["workflow_commit"])
        return stamped

    def verify_plan_and_ci(self, fields, selected, expected):
        self.assertEqual(set(json.loads(fields["platforms"])), set(selected))
        matrix = json.loads(fields["desktop_matrix"])
        self.assertEqual({entry["platform"] for entry in matrix["include"]}, expected - {"android"})
        self.assertEqual(fields["has_desktop"], str(bool(expected - {"android"})).lower())
        self.assertEqual(fields["has_android"], str("android" in selected).lower())
        self.assertEqual(fields["full"], str(len(selected) == 4).lower())
        expected_media = (["macos-26"] if "macos" in selected else []) + (
            ["ubuntu-24.04"] if "linux" in selected else [])
        self.assertCountEqual([row["runner"] for row in matrix["include"] if row["media"]], expected_media)
        # These job results model the workflow's conditional jobs using only the
        # serialized planner outputs, then pass through its real aggregate gate.
        required = {"dependency-audit", "plan", "quality"}
        for field, names in (
            ("has_desktop", {"desktop", "desktop-package"}),
            ("has_android", {"android", "android-emulator"}),
            ("full", {"ios-build", "ios-tests", "apple-simulator", "apple-device"}),
        ):
            if json.loads(fields[field]):
                required.update(names)
        jobs = {name: {"result": "success" if name in required else "skipped"} for name in (
            "dependency-audit", "plan", "quality", "desktop", "desktop-package",
            "ios-build", "ios-tests", "apple-simulator", "apple-device", "android", "android-emulator",
        )}
        result = subprocess.run(
            [sys.executable, str(ROOT / "scripts/release_platforms.py"), "verify-ci",
             "--platforms", fields["platforms"], "--results", json.dumps(jobs)],
            env={**os.environ, "GITHUB_EVENT_NAME": "workflow_dispatch"},
            capture_output=True, text=True, encoding="utf-8",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def finalize(self, metadata, root, expected):
        directory = root / "dist"
        directory.mkdir()
        required = expected | {"source"}
        for kind in expected | {"source"}:
            filename = f"Cinlum-{metadata['version']}-{kind}{EXTENSIONS[kind]}"
            payload = {"kind": kind, "source": metadata["commit"], "platforms": metadata["platforms"]}
            (directory / filename).write_text(json.dumps(payload) + "\n", encoding="utf-8")
            if kind not in ("android", "source"):
                required.update({kind + "-feed", kind + "-update"})
                package_id = "Cinlum.Desktop" if kind == "windows-x64" else "Cinlum"
                package = directory / f"{package_id}-{metadata['version']}-{kind}-full.nupkg"
                package.write_bytes(b"full package")
                asset = {"PackageId": package_id, "Version": metadata["version"], "Type": "Full",
                         "FileName": package.name, "SHA256": release.digest(package), "Size": package.stat().st_size}
                (directory / f"releases.{kind}.json").write_text(json.dumps({"Assets": [asset]}))
        apk = directory / f"Cinlum-{metadata['version']}-android.apk"
        identity = ({"schema_version": 1, "certificate_sha256": "a" * 64,
                     "apk_sha256": release.digest(apk)} if "android" in expected else None)
        body = notes.render(metadata, "example/cinlum", "Updates by Zoë", metadata["source_nightly"])
        notes_path = root / "release-notes.md"
        notes_path.write_bytes(body.encode("utf-8"))
        args = ["release.py", "--root", str(root), "finalize", "--notes", str(notes_path)]
        if identity:
            identity_path = root / "fixture-identity.json"
            identity_path.write_text(json.dumps(identity), encoding="utf-8")
            args.extend(["--android-signing-identity", str(identity_path)])
        with mock.patch.object(sys, "argv", args), mock.patch.object(release, "metadata", return_value=metadata), \
                mock.patch("builtins.print"):
            release.main()
        indexed = notes_path.read_bytes().decode("utf-8")
        self.assertTrue(indexed.startswith(body + "\n\n<!-- cinlum-history-v1 "))
        manifest = json.loads((directory / "release-manifest.json").read_text(encoding="utf-8"))
        notes.verify_notes(manifest, indexed)
        self.assertEqual(manifest["release_notes_sha256"], hashlib.sha256(indexed.encode("utf-8")).hexdigest())
        listing = PublishedRepository().publish(metadata, directory)
        listing["body"] = indexed
        self.assertEqual(notes.listed_manifest(listing), manifest)
        self.assertEqual(set(manifest["platforms"]), {target.split("-")[0] for target in expected})
        self.assertEqual({entry["kind"] for entry in manifest["artifacts"]}, required)
        assets = {entry["file"] for entry in manifest["artifacts"]}
        self.assertEqual({path.name for path in directory.iterdir()}, assets | {"release-manifest.json", "SHA256SUMS"})
        checksums = dict(line.split("  ", 1)[::-1]
                         for line in (directory / "SHA256SUMS").read_text(encoding="utf-8").splitlines())
        self.assertEqual(set(checksums), assets | {"release-manifest.json"})
        for filename, digest in checksums.items():
            self.assertEqual(digest, hashlib.sha256((directory / filename).read_bytes()).hexdigest())
        for entry in manifest["artifacts"]:
            self.assertEqual(entry["sha256"], checksums[entry["file"]])
            self.assertEqual(entry["bytes"], (directory / entry["file"]).stat().st_size)
        return directory, manifest

    def check_notes(self, metadata, choices):
        repository = "example/cinlum"
        source_nightly = metadata["source_nightly"]
        notes.validate(metadata, repository, metadata["previous_tag"], source_nightly)
        body = "## What's Changed\n\n* Improve playback by @cinlum-contributor in https://github.com/example/cinlum/pull/42"
        rendered = notes.render(metadata, repository, body, source_nightly)
        downloads = next(line for line in rendered.splitlines() if line.startswith("- Downloads:"))
        self.assertIn("matching source archive", downloads)
        for os_name, label in (("macos", "macOS"), ("windows", "Windows"), ("linux", "Linux"), ("android", "Android")):
            self.assertEqual(label in downloads, choices[os_name], downloads)
        self.assertIn("## Contributors", rendered)
        self.assertIn("@cinlum-contributor", rendered)
        self.assertIn(SOURCE_SHA, rendered)
        if source_nightly:
            self.assertIn(source_nightly, rendered)

    def test_all_fifteen_os_selections_survive_nightly_and_stable_flow(self):
        with tempfile.TemporaryDirectory(prefix="cinlum-release-flow-") as temporary:
            for mask in range(1, 16):
                choices = {name: bool(mask & (1 << index)) for index, name in enumerate(OS_TARGETS)}
                selected = [name for name, enabled in choices.items() if enabled]
                expected = set().union(*(OS_TARGETS[name] for name, enabled in choices.items() if enabled))
                with self.subTest(operating_systems=[name for name, enabled in choices.items() if enabled]):
                    root = Path(temporary) / str(mask)
                    repo = PublishedRepository()
                    candidate = channel.resolve(
                        repo, channel="nightly", event="workflow_dispatch", ref="refs/heads/main",
                        sha=SOURCE_SHA, build=101, now=NOW, platforms=selected,
                    )
                    fields = self.outputs(candidate, root / "nightly-output")
                    self.verify_plan_and_ci(fields, selected, expected)
                    nightly = self.stamp(fields, root / "nightly-source")
                    directory, nightly_manifest = self.finalize(nightly, root / "nightly-source", expected)
                    channel.validate_publication(repo, nightly_manifest)
                    published = repo.publish(nightly, directory)
                    verified = channel.verify_nightly(published, repo, NEWER_MAIN_SHA)
                    self.assertEqual(verified["commit"], SOURCE_SHA)
                    self.assertEqual(verified["platforms"], selected)
                    self.check_notes(nightly_manifest, choices)

                    # Stable rebuilds every platform at the tested source, while
                    # preserving which nightly downloads were actually tested.
                    promoted = channel.resolve(
                        repo, channel="stable", event="workflow_dispatch", ref="refs/heads/main",
                        sha=NEWER_MAIN_SHA, build=201, now=NOW + dt.timedelta(hours=1),
                        nightly_tag=nightly["tag"], nightly_manifest_sha256=release.digest(directory / channel.MANIFEST),
                    )
                    stable_fields = self.outputs(promoted, root / "stable-output")
                    self.assertEqual(stable_fields["source_nightly_platforms"], fields["platforms"])
                    all_targets = set().union(*OS_TARGETS.values())
                    self.verify_plan_and_ci(stable_fields, list(OS_TARGETS), all_targets)
                    stable = self.stamp(stable_fields, root / "stable-source")
                    self.assertEqual(stable["commit"], SOURCE_SHA)
                    self.assertEqual(stable["workflow_commit"], NEWER_MAIN_SHA)
                    self.assertEqual(stable["source_nightly"], nightly["tag"])
                    self.assertEqual(stable["source_nightly_platforms"], selected)
                    self.assertEqual(stable["version"], "3.0.0")
                    self.assertGreater(stable["build"], nightly["build"])
                    _, stable_manifest = self.finalize(stable, root / "stable-source", all_targets)
                    channel.validate_publication(repo, stable_manifest)
                    self.check_notes(stable_manifest, {name: True for name in OS_TARGETS})


if __name__ == "__main__":
    unittest.main()
