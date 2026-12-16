"""Create and verify the release draft under the workflow's publication lock."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys

from android_signing import validate_manifest_signer
from finalize_release import (FinalizationRepository, draft_snapshot, finish_verified_draft, parse_json,
                              sha256_file,
                              verify_artifact_inventory)
from release_channel import CHECKSUMS, MANIFEST, ScheduledNightlySkipped, validate_publication, verify_checksums
from release_notes import verify_notes
from release_platforms import expected_kinds, historical_kinds


def nightly_paused(repository: str, reader: str) -> bool:
    # Repository vars in the workflow context can predate the build. Read live
    # state, including all pages, so a denied/404 response cannot mean "unset".
    if not reader:
        raise ValueError("Scheduled publication requires NIGHTLY_VARIABLES_READ_TOKEN")
    result = subprocess.run(
        ["gh", "api", "--paginate", "--slurp", f"repos/{repository}/actions/variables?per_page=30"],
        env={**os.environ, "GH_TOKEN": reader}, capture_output=True, timeout=60,
    )
    if result.returncode:
        raise ValueError("Could not read the current scheduled nightly pause setting")
    pages = json.loads(result.stdout)
    if not isinstance(pages, list) or not pages:
        raise ValueError("Missing repository variable listing")
    values = {}
    for page in pages:
        if not isinstance(page.get("variables"), list):
            raise ValueError("Invalid repository variable listing")
        for variable in page["variables"]:
            name = variable["name"].upper()
            if not name or name in values:
                raise ValueError("Invalid or repeated repository variable")
            values[name] = variable["value"]
    if any(type(page.get("total_count")) is not int or page["total_count"] != len(values) for page in pages):
        raise ValueError("Incomplete repository variable listing")
    pause = values.get("PAUSE_NIGHTLY", "false").strip().lower()
    if pause not in {"true", "false"}:
        raise ValueError("PAUSE_NIGHTLY must be true, false or absent")
    return pause == "true"


def gh(*args, token: str = ""):
    env = {**os.environ, "GH_TOKEN": token} if token else None
    subprocess.run(["gh", *args], check=True, env=env)


def create_release(repository, manifest: dict, directory: Path, *, event: str,
                   publish: bool, reader: str = "", tag_token: str = "") -> None:
    repo = repository.repository
    tag, sha = manifest["tag"], manifest["commit"]
    nightly = manifest["channel"] == "nightly"
    notes = directory.parent / "release-notes.md"
    verify_notes(manifest, notes.read_bytes().decode("utf-8"))
    files = sorted(path for path in directory.iterdir() if path.is_file())
    expected = {path.name: {"size": path.stat().st_size, "digest": "sha256:" + sha256_file(path)} for path in files}
    # Only existing drafts can use a retired packaging contract.
    if historical_kinds(manifest) != expected_kinds(manifest):
        raise ValueError("New release inventory differs from the current build platforms")
    verify_artifact_inventory(manifest, expected)
    verify_checksums((directory / CHECKSUMS).read_bytes(),
                     {name: asset["digest"].removeprefix("sha256:") for name, asset in expected.items()
                      if name != CHECKSUMS})
    if event == "schedule" and nightly_paused(repo, reader):
        raise ScheduledNightlySkipped("PAUSE_NIGHTLY is set; no tag created")
    # Historical commits can require Workflows write access when main has advanced.
    ref = ("api", "--method", "POST", f"repos/{repo}/git/refs", "-f", f"ref=refs/tags/{tag}", "-f", f"sha={sha}")
    try:
        gh(*ref, token=tag_token)
    except subprocess.CalledProcessError as error:
        raise ValueError(f"Could not create {tag} at {sha}. Check tag rules and RELEASE_TAG_TOKEN "
                         "permissions (Contents and Workflows write) if GitHub returned 403.") from error
    args = ["release", "create", tag, "--repo", repo, "--verify-tag", "--draft",
            "--target", sha, "--title", f"Cinlum {manifest['version']}", "--notes-file", str(notes)]
    if nightly:
        args += ["--prerelease", "--latest=false"]
    gh(*args)
    gh("release", "upload", tag, *map(str, files), "--repo", repo)
    # Use REST asset records (numeric IDs, upload state and SHA-256), including
    # the manifest and SHA256SUMS themselves. Publish only this verified ID.
    draft = repository.draft(tag)
    snapshot = draft_snapshot(draft, tag)
    if draft.get("prerelease") is not nightly:
        raise ValueError("Draft channel differs from the selected release")
    verify_notes(manifest, draft.get("body"))
    assets = snapshot["assets"]
    verify_artifact_inventory(manifest, assets)
    if {name: {key: asset[key] for key in ("size", "digest")} for name, asset in assets.items()} != expected:
        raise ValueError("Uploaded assets differ from local release files; release remains a draft")

    def check_hold() -> None:
        if event == "schedule" and nightly_paused(repo, reader):
            raise ScheduledNightlySkipped("PAUSE_NIGHTLY is set; release remains a draft")

    if publish:
        check_hold()
    if not nightly:
        # The selected nightly and its ref can change during the upload.
        repository.clear_tag_cache()
        validate_publication(repository, manifest, existing_draft=draft, event=event)
    finish_verified_draft(repository, snapshot, manifest=manifest, publish=publish, check_hold=check_hold)
    if publish:
        print(f"Published {tag} (release {snapshot['id']})")
    else:
        gh("release", "view", tag, "--repo", repo)


def main() -> None:
    tag_token = os.environ.pop("RELEASE_TAG_TOKEN", "")
    reader = os.environ.pop("NIGHTLY_VARIABLES_READ_TOKEN", "")
    event = os.environ["GITHUB_EVENT_NAME"]
    repository = FinalizationRepository(os.environ["GITHUB_REPOSITORY"], Path.cwd())
    directory = Path("dist")
    manifest = parse_json((directory / MANIFEST).read_bytes())
    candidate = parse_json(Path("release-version.json").read_bytes())
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if (event not in {"workflow_dispatch", "schedule"} or os.environ["GITHUB_REF"] != "refs/heads/main"
            or candidate["workflow_commit"] != os.environ["GITHUB_SHA"]
            or candidate["commit"] != head or candidate["commit"] != os.environ["RELEASE_SHA"]
            or candidate["tag"] != os.environ["RELEASE_TAG"] or candidate["channel"] != os.environ["RELEASE_CHANNEL"]
            or any(manifest.get(key) != value for key, value in candidate.items())):
        raise ValueError("Publication metadata differs from the selected main-branch candidate")
    validate_publication(repository, candidate, event=event)
    validate_manifest_signer(repository, manifest)
    create_release(repository, manifest, directory, event=event, reader=reader, tag_token=tag_token,
                   publish=os.environ["PUBLISH_RELEASE"] == "true")


if __name__ == "__main__":
    try:
        main()
    except ScheduledNightlySkipped as skipped:
        print(f"Skipping scheduled publication: {skipped}")
    except (ValueError, KeyError, TypeError, AttributeError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"Release publication error: {error}")
