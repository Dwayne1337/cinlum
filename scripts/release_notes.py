#!/usr/bin/env python3
"""Write contributor-aware release notes for an exact Cinlum source snapshot.

GitHub generates the categorized changelog when there is a previous release in
the channel. A first release enumerates the selected commit's merged PRs instead
of letting GitHub choose an unrelated nightly as an implicit starting point.
This command generates text only; it never creates tags or publishes a release.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from release_platforms import (ALL_OS, DOWNLOAD_NAMES, OS_NAMES, artifact_name, historical_kinds,
                               release_platforms, source_nightly_platforms)

ROOT = Path(__file__).resolve().parents[1]
BODY_LIMIT = 125_000
FULL_NOTES = "release-notes-full.md"

SHA = re.compile(r"[0-9a-f]{40}")
VERSION = r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
STABLE = re.compile(rf"v{VERSION}")
NIGHTLY = re.compile(rf"v{VERSION}-nightly\.20\d{{6}}\.[1-9]\d*")
LOGIN = r"(?![A-Za-z0-9-]*--)[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?(?:\[bot\])?"
CATEGORIES = (
    ("Features", {"enhancement", "feature"}),
    ("Fixes", {"bug", "fix"}),
    ("Performance", {"performance"}),
    ("Accessibility and interface", {"accessibility", "ui", "ux"}),
    ("Documentation", {"documentation", "docs"}),
    ("Dependencies", {"dependencies"}),
    ("Other changes", set()),
)


def gh_api(path: str, payload: dict | None = None, *, paginate: bool = False):
    command = ["gh", "api", path]
    if payload is not None:
        command += ["--method", "POST", "--input", "-"]
    if paginate:
        command += ["--paginate", "--slurp"]
    result = subprocess.run(
        command, input=json.dumps(payload) if payload is not None else None,
        check=True, capture_output=True, text=True, encoding="utf-8",
    )
    data = json.loads(result.stdout)
    if paginate:
        if not isinstance(data, list) or not all(isinstance(page, list) for page in data):
            raise ValueError("GitHub returned an incomplete paginated response")
        return [item for page in data for item in page]
    return data


def resolve_tag_commit(repository: str, tag: str, api) -> str:
    """Peel lightweight and annotated release tags to their source commits."""
    reference = api(f"repos/{repository}/git/ref/tags/{tag}")
    value = reference["object"]
    for _ in range(8):
        sha = value.get("sha", "")
        if not SHA.fullmatch(sha):
            break
        if value.get("type") == "commit":
            return sha
        if value.get("type") != "tag":
            break
        value = api(f"repos/{repository}/git/tags/{sha}")["object"]
    raise ValueError(f"Release tag {tag} does not resolve to a Git commit")


def git(*args: str, root: Path = ROOT) -> str:
    return subprocess.run(
        ["git", *args], cwd=root, check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout.strip()


def validate(metadata: dict, repository: str, previous_tag: str, source_nightly: str) -> None:
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("GITHUB_REPOSITORY must be owner/repository")
    channel = metadata.get("channel")
    release_platforms(metadata)
    source_nightly_platforms(metadata)
    matcher = STABLE if channel == "stable" else NIGHTLY if channel == "nightly" else None
    if matcher is None or not matcher.fullmatch(metadata.get("tag", "")):
        raise ValueError("Release tag does not match its channel")
    if metadata["tag"] != "v" + metadata.get("version", ""):
        raise ValueError("Release tag and version disagree")
    if not SHA.fullmatch(metadata.get("commit", "")):
        raise ValueError("Notes require the exact source commit")
    if metadata.get("workflow_commit") and not SHA.fullmatch(metadata["workflow_commit"]):
        raise ValueError("Build workflow revision must be an exact commit")
    if type(metadata.get("build")) is not int or metadata["build"] < 1:
        raise ValueError("Notes require a positive build number")
    if previous_tag:
        accepted = STABLE.fullmatch(previous_tag) or (channel == "nightly" and NIGHTLY.fullmatch(previous_tag))
        if not accepted or previous_tag == metadata["tag"]:
            raise ValueError("Previous release must be an earlier tag in the correct channel")
    if channel == "stable":
        frozen = metadata.get("previous_commit", "")
        if (previous_tag != metadata.get("previous_tag", "")
                or (previous_tag and not SHA.fullmatch(frozen))
                or (not previous_tag and frozen != "")):
            raise ValueError("Stable notes require the selected baseline tag and commit")
    if source_nightly and (channel != "stable" or not NIGHTLY.fullmatch(source_nightly)):
        raise ValueError("Only stable releases can name a source nightly")


def notes_digest(body: str) -> str:
    """Bind the exact UTF-8 release body to the attested manifest."""
    if not isinstance(body, str) or not body.strip():
        raise ValueError("Release notes are missing or empty")
    if len(body) > BODY_LIMIT:
        raise ValueError(f"Release notes exceed GitHub's {BODY_LIMIT:,}-character limit")
    return hashlib.sha256(body.encode("utf-8")).hexdigest()


def verify_notes(manifest: dict, body: str) -> None:
    if manifest.get("release_notes_sha256") != notes_digest(body):
        raise ValueError("Release notes differ from the attested manifest")


def manifest_bytes(manifest: dict) -> bytes:
    return (json.dumps(manifest, indent=2) + "\n").encode("utf-8")


def indexed_notes(body: str, metadata: dict) -> str:
    """Include just the fields absent from GitHub's paginated asset listing."""
    if not isinstance(body, str) or not body.strip():
        raise ValueError("Release notes are missing or empty")
    encoded = base64.b64encode(json.dumps(metadata, separators=(",", ":")).encode()).decode("ascii")
    return f"{body}\n\n<!-- cinlum-history-v1 {encoded} -->"


def verified_companion(manifest: dict, assets: dict[str, dict]) -> dict[str, dict]:
    """Only the fixed notes filename may accompany the selected packages."""
    if "full_release_notes" not in manifest:
        if FULL_NOTES in assets:
            raise ValueError("Unexpected full release notes asset")
        return {}
    entry = manifest["full_release_notes"]
    asset = assets.get(FULL_NOTES)
    if (not isinstance(entry, dict) or entry.get("file") != FULL_NOTES
            or type(entry.get("bytes")) is not int or not 0 < entry["bytes"] < 2 * 1024**3
            or not isinstance(entry.get("sha256"), str) or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"])
            or not asset or asset["size"] != entry["bytes"] or asset["digest"] != "sha256:" + entry["sha256"]):
        raise ValueError("Full release notes asset differs from the manifest")
    return {FULL_NOTES: entry}


def listed_manifest(release: dict) -> dict | None:
    """Use a listing only if it reproduces the exact uploaded manifest digest.

    Notes are editable. Never trust a field from the footer by itself. Older
    releases, edited bodies and incomplete listings need a verified download.
    """
    body = release.get("body")
    if not isinstance(body, str):
        return None
    match = re.search(r"\n\n<!-- cinlum-history-v1 ([A-Za-z0-9+/=]+) -->\Z", body)
    if not match:
        return None
    assets = release["assets"]
    uploaded = {asset["name"]: asset for asset in assets if asset.get("state") == "uploaded"}
    if len(uploaded) != len(assets):
        return None
    try:
        metadata = json.loads(base64.b64decode(match[1], validate=True))
        if not isinstance(metadata, dict):
            return None
        verified_companion(metadata, uploaded)
        artifacts = []
        for kind in historical_kinds(metadata):
            filename = artifact_name(metadata, kind)
            asset = uploaded[filename]
            artifacts.append({"file": filename, "kind": kind, "bytes": asset["size"],
                              "sha256": asset["digest"].removeprefix("sha256:")})
        artifacts.sort(key=lambda entry: entry["file"])
        manifest = {**metadata, "artifacts": artifacts, "release_notes_sha256": notes_digest(body)}
        raw = manifest_bytes(manifest)
        record = uploaded["release-manifest.json"]
        if (type(record["id"]) is int and record["id"] > 0 and type(record["size"]) is int
                and len(raw) == record["size"] <= 2 * 1024**2
                and "sha256:" + hashlib.sha256(raw).hexdigest() == record["digest"]):
            return manifest
    except (ValueError, KeyError, TypeError, AttributeError):
        pass
    return None


def history_manifest(repository, release: dict) -> dict:
    listed = listed_manifest(release)
    return listed if listed is not None else repository.manifest(release)


def plain(text: str) -> str:
    """Keep remote titles/names on one Markdown line without introducing markup."""
    value = " ".join(str(text).split())
    value = value.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("@", "&#64;")
    return re.sub(r"([\\`*_~\[\]])", r"\\\1", value)


def is_dependabot(login: str | None) -> bool:
    return isinstance(login, str) and login.casefold() in {"dependabot", "dependabot[bot]"}


def filter_generated_notes(body: str, repository: str) -> str:
    # A promoted source can still contain an older .github/release.yml.
    # Match the attribution at the end of a GitHub entry, never a title keyword.
    bot = r"@dependabot(?:\[bot\])?"
    entry = re.compile(
        rf"[*-] (?:.+ by {bot}|{bot} made their first contribution) in "
        rf"https://github\.com/{re.escape(repository)}/(?:pull/\d+|commit/[a-f0-9]{{40}})\s*",
        re.IGNORECASE,
    )
    lines = body.splitlines()
    kept = [line for line in lines if not entry.fullmatch(line)]
    if len(kept) == len(lines):
        return body
    # Drop headings left empty by the removed entries.
    return re.sub(r"(?m)^(?:### [^\n]+|## New Contributors)\n+(?=#|\*\*Full Changelog|\Z)", "", "\n".join(kept) + "\n").strip()


def first_release_body(repository: str, sha: str, *, api=gh_api, run_git=git) -> str:
    if run_git("rev-parse", "--is-shallow-repository") != "false":
        raise ValueError("First-release notes require a complete checkout (fetch-depth: 0)")
    ancestry = set(run_git("rev-list", sha).splitlines())
    if sha not in ancestry:
        raise ValueError("Selected release commit is missing from local history")
    pulls = api(
        f"repos/{repository}/pulls?state=closed&base=main&sort=created&direction=asc&per_page=100",
        paginate=True,
    )
    if not isinstance(pulls, list):
        raise ValueError("GitHub returned invalid pull request history")
    merged = [pull for pull in pulls if pull.get("merged_at") and pull.get("merge_commit_sha") in ancestry]
    selected = {pull["number"]: pull for pull in merged
                if "skip-changelog" not in {label["name"] for label in pull.get("labels", [])}
                and not is_dependabot((pull.get("user") or {}).get("login"))}
    groups = {name: [] for name, _ in CATEGORIES}
    authors = {}
    for number, pull in sorted(selected.items()):
        user = pull.get("user")
        login = user.get("login") if isinstance(user, dict) else None
        labels = {label["name"] for label in pull.get("labels", [])}
        category = next(name for name, matches in CATEGORIES if not matches or labels & matches)
        url = f"https://github.com/{repository}/pull/{number}"
        title = plain(pull["title"])
        if not isinstance(login, str) or not re.fullmatch(LOGIN, login):
            groups[category].append(f"* {title} (author unavailable) in {url}")
            continue
        groups[category].append(f"* {title} by @{login} in {url}")
        # GitHub's UTC timestamps sort chronologically. PR numbers follow
        # creation order, which can differ from the actual contribution order.
        contribution = (pull["merged_at"], number, url)
        authors[login] = min(authors.get(login, contribution), contribution)
    lines = ["## What's Changed", ""]
    for name, entries in groups.items():
        if entries:
            lines += [f"### {name}", "", *entries, ""]
    if authors:
        lines += ["## New Contributors", ""]
        lines += [f"* @{login} made their first contribution in {entry[2]}" for login, entry in sorted(authors.items(), key=lambda item: item[0].lower())]
    elif merged and not selected:
        lines += ["All merged pull requests were excluded from this changelog."]
    elif not merged:
        # A repository can ship before its first merged PR. Keep a useful source
        # history instead of claiming there were no changes or omitting authors.
        commits = api(f"repos/{repository}/commits?sha={sha}&per_page=100", paginate=True)
        if not isinstance(commits, list) or not commits:
            raise ValueError("GitHub returned no source history for the first release")
        for commit in reversed(commits):
            commit_sha = commit.get("sha", "")
            if commit_sha not in ancestry:
                raise ValueError("GitHub returned a commit outside the selected source history")
            lines_of_message = commit["commit"]["message"].splitlines()
            title = plain(lines_of_message[0] if lines_of_message else "") or "Untitled commit"
            user = commit.get("author")
            login = user.get("login") if isinstance(user, dict) else None
            git_name = (commit["commit"].get("author") or {}).get("name")
            if is_dependabot(login) or (not login and is_dependabot(git_name)):
                continue
            if isinstance(login, str) and re.fullmatch(LOGIN, login):
                author = f"@{login}"
            else:
                author = plain(git_name or "") or "unknown author"
            lines.append(f"* {title} by {author} in https://github.com/{repository}/commit/{commit_sha}")
    lines += ["", f"**Full source history:** https://github.com/{repository}/commits/{sha}"]
    return "\n".join(lines).strip()


def changelog(metadata: dict, repository: str, previous_tag: str, *, api=gh_api, run_git=git) -> str:
    if not previous_tag:
        return first_release_body(repository, metadata["commit"], api=api, run_git=run_git)

    def check_baseline():
        # GitHub generates notes by tag name. Check the live ref on both sides
        # of that request, even if it moves back before publication.
        if (metadata["channel"] == "stable"
                and resolve_tag_commit(repository, previous_tag, api) != metadata.get("previous_commit")):
            raise ValueError("Stable release notes baseline changed. Prepare fresh notes.")

    check_baseline()
    response = api(f"repos/{repository}/releases/generate-notes", {
        "tag_name": metadata["tag"],
        "target_commitish": metadata["commit"],
        "previous_tag_name": previous_tag,
        "configuration_file_path": ".github/release.yml",
    })
    check_baseline()
    if not isinstance(response, dict) or not isinstance(response.get("body"), str):
        raise ValueError("GitHub returned invalid generated release notes")
    body = response["body"].strip()
    if not body:
        body = "## What's Changed\n\nNo merged pull requests in this snapshot."
    # GitHub normally includes this link. Keep it present for empty-PR releases.
    if "**Full Changelog**" not in body and "**Full Changelog:" not in body:
        body += f"\n\n**Full Changelog:** https://github.com/{repository}/compare/{previous_tag}...{metadata['tag']}"
    return body


def render(metadata: dict, repository: str, body: str, source_nightly: str = "", *, compact: bool = False) -> str:
    body = filter_generated_notes(body, repository)
    changes = []
    contributors = set()
    git_authors = set()
    seen = set()
    unavailable = False
    pattern = re.compile(
        rf"[*-] .+ (?:by @(?P<login>{LOGIN})|\(author unavailable\)|by (?P<author>.+)) in "
        rf"https://github\.com/{re.escape(repository)}/(?P<change>pull/\d+|commit/[0-9a-f]{{40}})\s*"
    )
    for line in body.splitlines():
        match = pattern.fullmatch(line)
        if match and match["change"] not in seen:
            seen.add(match["change"])
            changes.append(line)
            if match["login"]:
                contributors.add(match["login"])
            else:
                unavailable = True
                # Direct commits may only have an escaped Git author name.
                # In the expanded notes it is already visible on every entry.
                if (compact and match["change"].startswith("commit/") and match["author"]
                        and match["author"] != "unknown author"):
                    git_authors.add(match["author"])
    count = len(changes)
    title = f"**Cinlum {metadata['version']}**"
    if count:
        title += f" · {count} {'change' if count == 1 else 'changes'}"
        if not unavailable:
            title += f" from {len(contributors)} {'contributor' if len(contributors) == 1 else 'contributors'}"
    lines = [title, ""]
    platforms = release_platforms(metadata)
    if source_nightly:
        lines += [f"Promoted from tested nightly [{source_nightly}](https://github.com/{repository}/releases/tag/{source_nightly}), using the same source commit.", ""]
        tested_platforms = source_nightly_platforms({**metadata, "source_nightly": source_nightly})
        if tested_platforms != list(ALL_OS):
            lines += ["The selected nightly included only " + ", ".join(OS_NAMES[item] for item in tested_platforms)
                      + ". Stable passed the full platform gate and rebuilt all release packages.", ""]
    elif metadata["channel"] == "nightly":
        lines += ["Nightly build for testing. Stable releases remain available separately.", ""]
        if platforms != list(ALL_OS):
            lines += ["**Downloads in this release:** " + ", ".join(DOWNLOAD_NAMES[item] for item in platforms)
                      + ", plus the matching source archive. Unselected OS-specific build and test jobs were skipped.", ""]
    if compact:
        highlights = [line for line in changes[:6] if len(line) <= 500]
        if highlights:
            lines += ["## Highlights", "", *highlights, ""]
        base = f"https://github.com/{repository}"
        lines += [f"[Complete release notes]({base}/releases/download/{metadata['tag']}/{FULL_NOTES})", ""]
        if metadata.get("previous_tag"):
            lines.append(f"**Full Changelog:** {base}/compare/{metadata['previous_tag']}...{metadata['tag']}")
        else:
            lines.append(f"**Full source history:** {base}/commits/{metadata['commit']}")
    elif count > 8:
        lines += ["## Highlights", "", *changes[:6], "", "<details>", "<summary>All changes and new contributors</summary>", "", body, "", "</details>"]
    else:
        lines.append(body)
    credit_position = len(lines)
    sha = metadata["commit"]
    source = f"https://github.com/{repository}/blob/{sha}"
    lines += [
        "", "<details>", "<summary>Downloads and build details</summary>", "",
        f"- Source: [{sha[:12]}](https://github.com/{repository}/commit/{sha})",
    ]
    workflow_sha = metadata.get("workflow_commit")
    if workflow_sha:
        lines += [
            f"- Build workflow revision: [{workflow_sha[:12]}](https://github.com/{repository}/blob/{workflow_sha}/.github/workflows/release.yml)",
            "- Provenance: GitHub's build attestation identifies the workflow revision. The additional signed Cinlum release-manifest predicate records the application source commit, source nightly and its platform coverage, selected release platforms, and artifact digests.",
        ]
    lines += [
        f"- Channel: `{metadata['channel']}` · Build: `{metadata['build']}`",
        "- Downloads: " + ", ".join(DOWNLOAD_NAMES[item] for item in platforms) + ", and the matching source archive.",
        "- Verify the included `SHA256SUMS` and GitHub build attestation before installing.",
    ]
    if any(platform != "android" for platform in platforms):
        lines.append("- Use the desktop installer or AppImage for your platform. Cinlum downloads updates from Settings → General.")
    if "macos" in platforms:
        lines.append("- macOS downloads are ad-hoc signed, not notarized.")
    if "windows" in platforms:
        lines.append("- Windows downloads are not Authenticode signed.")
    lines += [
        "- iPhone, iPad and Apple TV remain source builds; " +
        ("CI runs simulator tests and unsigned device builds." if platforms == list(ALL_OS) else
         "their simulator and unsigned device-build checks were not run for this partial nightly."),
        f"- [Installation]({source}/docs/INSTALLING.md) · [Credits]({source}/CREDITS.md) · [Third-party notices]({source}/THIRD_PARTY_NOTICES.md)",
        "", "</details>", "",
    ]
    credits = ["@" + name for name in sorted(contributors, key=str.lower)] + sorted(git_authors, key=str.lower)
    if credits:
        prefix = "\n## Contributors\n\nThank you to "
        suffix = "."
        if compact:
            # Reserve all fixed text, the history footer and the newline added
            # by inserting the section. Keep only complete contributor names.
            fixed = indexed_notes("\n".join(lines).rstrip("\n"), metadata)
            room = BODY_LIMIT - len(fixed) - len(prefix) - 1
            length = sum(map(len, credits)) + 2 * (len(credits) - 1)
            if length + len(suffix) > room:
                suffix = " and others. See the complete release notes for all contributors."
                while credits and length + len(suffix) > room:
                    length -= len(credits.pop()) + 2
        if credits:
            lines.insert(credit_position, prefix + ", ".join(credits) + suffix)
    return "\n".join(lines)


def publication_notes(markdown: bytes, metadata: dict, repository: str) -> tuple[str, dict | None]:
    """Measure the exact indexed Markdown, including signer and promotion metadata."""
    full = markdown.decode("utf-8")
    body = indexed_notes(full, metadata)
    if len(body) <= BODY_LIMIT:
        return body, None
    if len(markdown) >= 2 * 1024**3:
        raise ValueError("Full release notes exceed GitHub's asset size limit")
    companion = {"file": FULL_NOTES, "bytes": len(markdown), "sha256": hashlib.sha256(markdown).hexdigest()}
    # The expanded notes can contain the same PR in highlights and the full
    # list. render deduplicates by PR/commit URL when collecting credits.
    indexed = {**metadata, "full_release_notes": companion}
    summary = render(indexed, repository, full, metadata.get("source_nightly", ""), compact=True)
    body = indexed_notes(summary.rstrip("\n"), indexed)
    notes_digest(body)
    return body, companion


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--metadata", type=Path, required=True)
    parser.add_argument("--previous-tag")
    parser.add_argument("--source-nightly")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    metadata = json.loads(args.metadata.read_text(encoding="utf-8"))
    repository = os.environ.get("GITHUB_REPOSITORY", "")
    previous = args.previous_tag if args.previous_tag is not None else metadata.get("previous_tag", "")
    nightly = args.source_nightly if args.source_nightly is not None else metadata.get("source_nightly", "")
    validate(metadata, repository, previous, nightly)
    body = changelog(metadata, repository, previous, run_git=lambda *command: git(*command, root=args.root))
    # Avoid a trailing line break that a release editor may strip.
    args.output.write_bytes(render(metadata, repository, body, nightly).rstrip("\n").encode("utf-8"))
    print(f"Release notes written for {metadata['tag']} at {metadata['commit']}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release notes error: {error}")
