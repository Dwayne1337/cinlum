"""Android release identity: signature success, exact APK binding, and history."""
from __future__ import annotations

import copy
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import android_signing as signing

CERTIFICATE = "a" * 64
FIELD = signing.CERTIFICATE_FIELD


def publication(certificate=CERTIFICATE, *, platforms=None, draft=False, tag="v3.0.0-nightly.20261213.101"):
    selected = platforms or ["android"]
    manifest = {"name": "Cinlum", "tag": tag, "channel": "nightly", "platforms": selected}
    assets = [{"name": "release-manifest.json"}]
    if "android" in selected:
        manifest[FIELD] = certificate
        assets.append({"name": "Cinlum-3.0.0-android.apk"})
    return {"tag_name": tag, "draft": draft, "published_at": None if draft else "2026-12-13T10:00:00Z",
            "assets": assets, "_manifest": manifest}


class Repository:
    def __init__(self, releases):
        self.history = releases

    def releases(self):
        return copy.deepcopy(self.history)

    def manifest(self, release):
        return copy.deepcopy(release["_manifest"])


class ApkSignerTests(unittest.TestCase):
    def test_only_one_primary_certificate_digest_is_accepted(self):
        text = f"Verifies\nNumber of signers: 1\nSigner #1 certificate SHA-256 digest: {CERTIFICATE.upper()}\n"
        self.assertEqual(signing.certificate_from_output(text), CERTIFICATE)
        for invalid in ("", text + text, text.replace("#1", "#2"),
                        text + f"Signer #2 certificate SHA-256 digest: {'b' * 64}\n",
                        text.replace(CERTIFICATE.upper(), "too-short")):
            with self.subTest(output=invalid), self.assertRaises(ValueError):
                signing.certificate_from_output(invalid)

    def test_failed_signature_verification_never_returns_identity(self):
        with mock.patch.object(signing.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "apksigner")), \
                mock.patch.object(signing, "sha256_file") as digest, self.assertRaises(subprocess.CalledProcessError):
            signing.inspect_apk(Path("app.apk"), Path("apksigner"))
        digest.assert_not_called()

    def test_successful_inspection_is_bound_to_exact_apk_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            apk = Path(temporary) / "app.apk"
            apk.write_bytes(b"signed fixture")
            result = subprocess.CompletedProcess([], 0, f"Signer #1 certificate SHA-256 digest: {CERTIFICATE}\n")
            with mock.patch.object(signing.subprocess, "run", return_value=result) as run:
                identity = signing.inspect_apk(apk, Path("apksigner"))
            self.assertTrue(run.call_args.kwargs["check"])
            self.assertEqual(signing.validate_identity(identity, apk), CERTIFICATE)
            apk.write_bytes(b"replaced fixture")
            with self.assertRaisesRegex(ValueError, "different APK"):
                signing.validate_identity(identity, apk)

    def test_rejects_invalid_schema_version_with_matching_apk(self):
        with tempfile.TemporaryDirectory() as temporary:
            apk = Path(temporary) / "app.apk"
            apk.write_bytes(b"signed fixture")
            identity = {"schema_version": 1, "certificate_sha256": CERTIFICATE,
                        "apk_sha256": signing.sha256_file(apk)}
            self.assertEqual(signing.validate_identity(identity, apk), CERTIFICATE)
            for version in (True, 1.0, 2):
                with self.subTest(version=version), self.assertRaises(ValueError):
                    signing.validate_identity({**identity, "schema_version": version}, apk)

    def test_incomplete_or_unrecognized_sidecar_fails_closed(self):
        for identity in (None, {}, {"schema_version": True}, {"schema_version": 2},
                         {"schema_version": 1, "certificate_sha256": CERTIFICATE, "apk_sha256": "b" * 64, "extra": 1}):
            with self.subTest(identity=identity), self.assertRaises(ValueError):
                signing.validate_identity(identity, Path("unused.apk"))


class PublishedIdentityTests(unittest.TestCase):
    def setUp(self):
        self.candidate = {"channel": "nightly", "platforms": ["android"], FIELD: CERTIFICATE}

    def test_first_publication_establishes_identity_and_same_key_remains_valid(self):
        signing.validate_manifest_signer(Repository([]), self.candidate)
        signing.validate_manifest_signer(Repository([publication()]), self.candidate)

    def test_other_os_latest_and_unpublished_drafts_do_not_reset_identity(self):
        history = [publication(platforms=["macos"]), publication("b" * 64, draft=True), publication()]
        signing.validate_manifest_signer(Repository(history), self.candidate)
        with self.assertRaisesRegex(ValueError, "differs"):
            signing.validate_manifest_signer(Repository(history), {**self.candidate, FIELD: "b" * 64})

    def test_all_published_android_identities_must_agree(self):
        history = [publication(), publication("b" * 64, tag="v2.9.9-nightly.20261212.1")]
        with self.assertRaisesRegex(ValueError, "differs"):
            signing.validate_manifest_signer(Repository(history), self.candidate)

    def test_missing_historical_manifest_or_fingerprint_is_not_a_new_bootstrap(self):
        missing_manifest = publication()
        missing_manifest["assets"] = [{"name": "old.apk"}]
        missing_fingerprint = publication()
        del missing_fingerprint["_manifest"][FIELD]
        for item in (missing_manifest, missing_fingerprint):
            with self.subTest(item=item), self.assertRaises(ValueError):
                signing.validate_manifest_signer(Repository([item]), self.candidate)

    def test_inconsistent_tag_platform_or_assets_fail_closed(self):
        mismatched_tag = publication()
        mismatched_tag["_manifest"]["tag"] = "v0.0.1"
        missing_apk = publication()
        missing_apk["assets"] = [{"name": "release-manifest.json"}]
        wrong_scope = publication(platforms=["macos"])
        wrong_scope["assets"].append({"name": "unexpected.apk"})
        for item in (mismatched_tag, missing_apk, wrong_scope):
            with self.subTest(item=item), self.assertRaises(ValueError):
                signing.validate_manifest_signer(Repository([item]), self.candidate)

    def test_history_read_failure_does_not_allow_key_change(self):
        repository = Repository([])
        with mock.patch.object(repository, "releases", side_effect=ValueError("history unavailable")), \
                self.assertRaisesRegex(ValueError, "unavailable"):
            signing.validate_manifest_signer(repository, self.candidate)

    def test_non_android_release_needs_no_signer_but_cannot_claim_one(self):
        repository = Repository([])
        with mock.patch.object(repository, "releases") as history:
            signing.validate_manifest_signer(repository, {"channel": "nightly", "platforms": ["macos"]})
        history.assert_not_called()
        with self.assertRaises(ValueError):
            signing.validate_manifest_signer(repository, {**self.candidate, "platforms": ["macos"]})


if __name__ == "__main__":
    unittest.main()
