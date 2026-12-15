#!/usr/bin/env python3
"""Maintain informational PR size and contributor-trust labels using trusted policy.

Independently implemented for Cinlum, inspired by pingdotgg/t3code's PR Size and
PR Vouch workflows at 4480110b5758633c2d736cccca4bec050bc4a3d3. VOUCHED.td and
status precedence interoperate with mitchellh/vouch v1.5.0. No third-party action
or contributor code is executed. These labels never authorize builds or merging.
"""
from __future__ import annotations

import argparse
import base64
from http.client import HTTPException
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
SIZE_LABELS = ("size:XS", "size:S", "size:M", "size:L", "size:XL", "size:XXL")
VOUCH_LABELS = ("vouch:trusted", "vouch:unvouched", "vouch:denounced")
LOGIN = r"[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?"
SHA = re.compile(r"[0-9a-f]{40}\Z")
# T3's test exclusions, then native Cinlum tests. No lockfile/generated exclusions.
TEST_PATHS = (
    "**/__tests__/**", "**/test/**", "**/tests/**", "apps/server/integration/**",
    "**/*.test.*", "**/*.spec.*", "**/*.browser.*", "**/*.integration.*",
    "**/src/androidTest/**", "**/Tests/**", "**/*Tests/**",
    "**/*Tests.swift", "**/*Test.swift", "**/*_tests.rs", "**/*_test.rs",
)


class ApiError(RuntimeError):
    def __init__(self, status: int, endpoint: str):
        self.status = status
        super().__init__(f"GitHub API returned HTTP {status} for {endpoint}")


class GitHub:
    """Only the GitHub.com API for the workflow's repository; no external URLs."""

    def __init__(self, repository: str, token: str):
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*", repository):
            raise ValueError("Invalid GITHUB_REPOSITORY")
        if not token:
            raise ValueError("GH_TOKEN is required")
        self.repository = repository
        self.token = token

    def request(self, method: str, endpoint: str, data=None):
        if endpoint.startswith(("/", "http:", "https:")):
            raise ValueError("API endpoints must be relative to the repository")
        url = f"https://api.github.com/repos/{self.repository}"
        if endpoint:
            url += "/" + endpoint
        body = None if data is None else json.dumps(data).encode("utf-8")
        request = Request(url, data=body, method=method, headers={
            "Authorization": "Bearer " + self.token,
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "cinlum-pr-metadata",
        })
        try:
            with urlopen(request, timeout=60) as response:
                raw = response.read()
        except HTTPError as error:
            # Do not log request headers, tokens, or arbitrary response bodies.
            raise ApiError(error.code, endpoint) from None
        return json.loads(raw) if raw else None

    def pages(self, endpoint: str):
        page = 1
        while True:
            separator = "&" if "?" in endpoint else "?"
            values = self.request("GET", f"{endpoint}{separator}per_page=100&page={page}")
            if not isinstance(values, list):
                raise ValueError("Expected a complete GitHub list response")
            yield from values
            if len(values) < 100:
                return
            page += 1


def positive_number(value) -> int:
    if isinstance(value, bool) or not re.fullmatch(r"[1-9][0-9]*", str(value)):
        raise ValueError("Expected a positive PR number")
    return int(value)


def commit_sha(value) -> str:
    if not isinstance(value, str) or not SHA.fullmatch(value):
        raise ValueError("Expected an exact GitHub commit SHA")
    return value


def validate_login(value: str) -> str:
    # GitHub bot logins have a suffix unavailable to human account names.
    plain = value[:-5] if isinstance(value, str) and value.endswith("[bot]") else value
    if not isinstance(plain, str) or not re.fullmatch(LOGIN, plain) or "--" in plain:
        raise ValueError("Invalid GitHub login in contributor policy or API response")
    return value.lower()


def load_labels(path: Path, family: tuple[str, ...]) -> dict[str, dict]:
    rows = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(rows, list):
        raise ValueError("The label catalog must be an array")
    labels = {}
    for row in rows:
        if not isinstance(row, dict) or set(row) != {"name", "color", "description"}:
            raise ValueError("Invalid label definition")
        name, color, description = row["name"], row["color"], row["description"]
        if (not isinstance(name, str) or not 1 <= len(name) <= 50
                or not isinstance(color, str) or not re.fullmatch(r"[0-9a-fA-F]{6}", color)
                or not isinstance(description, str) or len(description) > 100
                or any(ord(char) < 32 or ord(char) == 127 for char in name + description)):
            raise ValueError("Invalid label name, color, or description")
        if name in labels:
            raise ValueError("Duplicate label definition: " + name)
        labels[name] = row
    if not set(family).issubset(labels):
        raise ValueError("The label catalog is missing required PR labels")
    return {name: labels[name] for name in family}


def ensure_labels(api: GitHub, definitions: dict[str, dict]) -> None:
    # Bootstrap missing labels only. The serialized triage catalog sync owns
    # updates, since this checkout can predate a newer reviewed definition.
    for name, desired in definitions.items():
        endpoint = "labels/" + quote(name, safe="")
        try:
            api.request("GET", endpoint)
        except ApiError as error:
            if error.status != 404:
                raise
            try:
                api.request("POST", "labels", desired)
            except ApiError as create_error:
                if create_error.status != 422:
                    raise
                # Another label-sync job may have created this definition meanwhile.
                api.request("GET", endpoint)


def sync_family(api: GitHub, number: int, family: tuple[str, ...], chosen: str) -> None:
    if chosen not in family:
        raise ValueError("Refusing a label outside the managed family")
    endpoint = f"issues/{positive_number(number)}/labels"
    current = {row["name"] for row in api.pages(endpoint)}
    # Add first: a transient failure must not leave the PR with no family label.
    if chosen not in current:
        api.request("POST", endpoint, {"labels": [chosen]})
    for old in family:
        if old in current and old != chosen:
            try:
                api.request("DELETE", endpoint + "/" + quote(old, safe=""))
            except ApiError as error:
                if error.status != 404:
                    raise


class IncompleteDiscovery(RuntimeError):
    """Only live head matches from successfully read pages may proceed."""

    def __init__(self, matches: list[int]):
        super().__init__("Could not finish listing open PRs")
        self.matches = matches


def workflow_pulls(event: dict, open_pulls) -> list[int]:
    """Resolve the notification against live PR heads, including fork PRs.

    GitHub can omit workflow_run.pull_requests for forks. Never accept a PR
    number, label decision or checkout location from the notifying job.
    """
    run = event["workflow_run"]
    if (run["event"] != "pull_request"
            or run["path"] != ".github/workflows/pr-metadata-event.yml"
            or run["repository"]["id"] != event["repository"]["id"]):
        return []
    sha = commit_sha(run["head_sha"])
    repository = (run.get("head_repository") or {}).get("id")
    if not repository or not run.get("head_branch"):
        return []
    matches = []
    pulls = iter(open_pulls)
    while True:
        try:
            pr = next(pulls)
        except StopIteration:
            return matches
        except (OSError, RuntimeError, HTTPException, ValueError) as error:
            # A failed page says nothing about matches on previous pages.
            # Keep validation outside this handler so malformed targets still fail.
            raise IncompleteDiscovery(matches) from error
        if (pr["state"] == "open" and pr["head"]["sha"] == sha
                and pr["head"]["ref"] == run["head_branch"]
                and (pr["head"].get("repo") or {}).get("id") == repository):
            matches.append(positive_number(pr["number"]))


def targets(api: GitHub, event_name: str, event: dict, mode: str) -> list[int]:
    if event_name == "workflow_run":
        return workflow_pulls(event, api.pages("pulls?state=open"))
    if event_name == "issue_comment":
        issue = event.get("issue", {})
        body = event.get("comment", {}).get("body", "")
        if (mode != "vouch" or not issue.get("pull_request")
                or not re.search(r"(?m)^/recheck-vouch\s*$", body)):
            return []
        return [positive_number(issue["number"])]
    if event_name == "workflow_dispatch":
        number = event.get("inputs", {}).get("pr_number", "0")
        if str(number) != "0":
            return [positive_number(number)]
    elif event_name == "push":
        if mode == "size":
            ref = event["ref"]
            if event.get("deleted") or not ref.startswith("refs/heads/"):
                return []
            query = urlencode({"state": "open", "base": ref.removeprefix("refs/heads/")})
            return [positive_number(pr["number"]) for pr in api.pages("pulls?" + query)]
        default = event["repository"]["default_branch"]
        if event["ref"] != "refs/heads/" + default:
            return []
    elif event_name != "schedule":
        raise ValueError("Unsupported PR metadata event")
    return [positive_number(pr["number"]) for pr in api.pages("pulls?state=open")]


def parse_vouched(text: str) -> dict[str, str]:
    registry = {}
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        match = re.fullmatch(r"(-?)github:(\S+)(?:[ \t]+(.+))?", line)
        if not match or any(ord(char) < 32 and char != "\t" for char in line):
            raise ValueError(f"Invalid VOUCHED.td entry on line {number}")
        login = validate_login(match[2])
        if login in registry:
            raise ValueError(f"Duplicate VOUCHED.td login on line {number}")
        if match[1] and not match[3]:
            raise ValueError(f"Denouncements require a reason on line {number}")
        registry[login] = "denounced" if match[1] else "vouched"
    return registry


def default_revision(api: GitHub) -> str:
    repository = api.request("GET", "")
    branch = repository.get("default_branch")
    if not isinstance(branch, str) or not branch:
        raise ValueError("Could not resolve the trusted default branch")
    return commit_sha(api.request("GET", "commits/" + quote(branch, safe=""))["sha"])


def decode_file(content: dict, name: str) -> str:
    """Require a complete UTF-8 file from GitHub's repository contents API."""
    if not isinstance(content, dict) or content.get("type") != "file" or content.get("encoding") != "base64":
        raise ValueError(f"{name} must be a complete, ordinary UTF-8 file")
    encoded = content.get("content")
    if not isinstance(encoded, str):
        raise ValueError(f"Missing {name} content")
    raw = base64.b64decode("".join(encoded.split()), validate=True)
    if content.get("size") != len(raw):
        raise ValueError(f"{name} was truncated")
    return raw.decode("utf-8")


def read_policy(api: GitHub, revision: str) -> dict[str, str]:
    # The ref comes only from the repository's live default branch, never the PR.
    endpoint = "contents/.github/VOUCHED.td?" + urlencode({"ref": commit_sha(revision)})
    return parse_vouched(decode_file(api.request("GET", endpoint), "VOUCHED.td"))


def author_status(api: GitHub, login: str, registry: dict[str, str]) -> str:
    normalized = validate_login(login)
    if normalized.endswith("[bot]"):
        return "bot"
    try:
        permission = api.request("GET", "collaborators/" + quote(login, safe="") + "/permission")
    except ApiError as error:
        if error.status != 404:
            # Permission/rate-limit failures are not evidence of an untrusted author.
            raise
        permission = {"permission": "none"}
    role = permission.get("permission")
    if role not in {"admin", "write", "read", "none", "triage", "maintain"}:
        raise ValueError("Unrecognized collaborator permission response")
    if role in {"admin", "write"}:
        return "collaborator"
    return registry.get(normalized, "unknown")


def vouch_label(status: str) -> str:
    if status in {"bot", "collaborator", "vouched"}:
        return "vouch:trusted"
    if status == "denounced":
        return "vouch:denounced"
    if status == "unknown":
        return "vouch:unvouched"
    raise ValueError("Unknown contributor status")


def pull_author(pull: dict) -> str:
    user = pull.get("user")
    if not isinstance(user, dict) or not user.get("login"):
        raise ValueError("Missing pull request author")
    return user["login"]


def label_vouch(api: GitHub, number: int, definitions: dict[str, dict]) -> None:
    for _ in range(3):
        revision = default_revision(api)
        registry = read_policy(api, revision)
        pr = api.request("GET", f"pulls/{number}")
        if pr["state"] != "open":
            return
        login = pull_author(pr)
        status = author_status(api, login, registry)
        # Collaborator status can change without a policy commit or login change.
        def decision_changed(pull):
            return (default_revision(api) != revision or pull_author(pull) != login
                    or author_status(api, login, registry) != status)

        current = api.request("GET", f"pulls/{number}")
        if current["state"] != "open":
            return
        if decision_changed(current):
            continue
        ensure_labels(api, definitions)
        chosen = vouch_label(status)
        sync_family(api, number, VOUCH_LABELS, chosen)
        # Registry or collaborator edits can race the label API requests.
        after = api.request("GET", f"pulls/{number}")
        if after["state"] != "open":
            return
        if decision_changed(after):
            continue
        print(f"PR #{number}: {status} -> {chosen} (policy {revision[:12]})")
        return
    raise RuntimeError(f"PR #{number}: policy/author kept changing; retry the classification")


def size_label(lines: int) -> str:
    if not isinstance(lines, int) or isinstance(lines, bool) or lines < 0:
        raise ValueError("Changed lines must be a nonnegative integer")
    for threshold, label in zip((10, 30, 100, 500, 1000), SIZE_LABELS):
        if lines < threshold:
            return label
    return SIZE_LABELS[-1]


def git_environment(token: str = "") -> dict[str, str]:
    # Ignore ambient Git config/tracing/credential overrides. No token reaches argv.
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_ATTR_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0")
    if token:
        value = base64.b64encode(("x-access-token:" + token).encode()).decode("ascii")
        env.update(GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="http.https://github.com/.extraheader",
                   GIT_CONFIG_VALUE_0="AUTHORIZATION: basic " + value)
    return env


def git(directory: Path, *args: str, token: str = "") -> bytes:
    command = ["git", "--git-dir=" + str(directory),
               "-c", "core.hooksPath=" + os.devnull,
               "-c", "core.attributesFile=" + os.devnull,
               "-c", "credential.helper=", "-c", "http.followRedirects=false",
               "-c", "protocol.allow=never", "-c", "protocol.https.allow=always",
               "-c", "submodule.recurse=false", "-c", "safe.bareRepository=all", *args]
    try:
        result = subprocess.run(command, env=git_environment(token), stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, timeout=300, check=False)
    except subprocess.TimeoutExpired:
        raise RuntimeError("Passive Git operation timed out: " + args[0]) from None
    if result.returncode:
        raise RuntimeError("Passive Git operation failed: " + args[0])
    return result.stdout


def numstat_changes(raw: bytes):
    """Parse NUL-delimited numstat, including renames and unusual path characters."""
    fields = raw.split(b"\0")
    if fields.pop() != b"":
        raise ValueError("Truncated git numstat output")
    index = 0
    while index < len(fields):
        record = fields[index].split(b"\t", 2)
        index += 1
        if len(record) != 3:
            raise ValueError("Invalid git numstat record")
        additions, deletions, path = record
        old = new = path
        if not path:
            if index + 1 >= len(fields) or not fields[index] or not fields[index + 1]:
                raise ValueError("Incomplete git rename record")
            old, new = fields[index:index + 2]
            index += 2
        if additions == deletions == b"-":
            additions = deletions = b"0"
        if not additions.isdigit() or not deletions.isdigit():
            raise ValueError("Invalid git numstat line counts")
        yield old, int(deletions)
        yield new, int(additions)


def measure_diff(directory: Path, base: str, head: str) -> dict:
    diff = ("diff", "-z", "--no-ext-diff", "--no-textconv",
            "--ignore-all-space", "--ignore-blank-lines",
            "--submodule=short", f"{commit_sha(base)}...{commit_sha(head)}")
    # Use pathspecs only to classify names, including both ends of a move.
    # Pair renames once across the whole diff so only actual edits count.
    names = git(directory, *diff, "--name-only", "--no-renames", "--",
                *(":(glob)" + path for path in TEST_PATHS))
    test_paths = set(names.split(b"\0"))
    production = tests = 0
    has_production = False
    for path, lines in numstat_changes(git(directory, *diff, "--numstat", "--find-renames=50%")):
        if path in test_paths:
            tests += lines
        else:
            has_production = True
            production += lines
    total = production + tests
    effective = production if has_production else tests
    return {"total": total, "production": production, "tests": tests,
            "effective": effective, "label": size_label(effective)}


def inspect_pr_diff(api: GitHub, number: int, base: str, head: str) -> dict | None:
    with tempfile.TemporaryDirectory(prefix="cinlum-pr-size-") as temporary:
        database = Path(temporary) / "objects.git"
        git(database, "init", "--bare", str(database))
        # Fetch only from our repository's GitHub pull ref, not a contributor URL.
        git(database, "fetch", "--no-tags", "--no-recurse-submodules", "--no-write-fetch-head",
            "https://github.com/" + api.repository + ".git",
            commit_sha(base) + ":refs/cinlum/base",
            f"+refs/pull/{positive_number(number)}/head:refs/cinlum/head", token=api.token)
        fetched = git(database, "rev-parse", "refs/cinlum/head").decode("ascii").strip()
        if fetched != commit_sha(head):
            return None
        return measure_diff(database, base, head)


def label_size(api: GitHub, number: int, definitions: dict[str, dict], inspect=inspect_pr_diff) -> None:
    for _ in range(3):
        pr = api.request("GET", f"pulls/{number}")
        if pr["state"] != "open":
            return
        base, head = commit_sha(pr["base"]["sha"]), commit_sha(pr["head"]["sha"])
        result = inspect(api, number, base, head)
        if result is None:
            continue
        current = api.request("GET", f"pulls/{number}")
        if current["state"] != "open":
            return
        if (current["base"]["sha"], current["head"]["sha"]) != (base, head):
            continue
        ensure_labels(api, definitions)
        sync_family(api, number, SIZE_LABELS, result["label"])
        # A contributor or base push can race the label API requests.
        after = api.request("GET", f"pulls/{number}")
        if after["state"] != "open":
            return
        if (after["base"]["sha"], after["head"]["sha"]) != (base, head):
            continue
        print(f"PR #{number}: {result['production']} non-test + {result['tests']} test lines; "
              f"{result['effective']} effective -> {result['label']} (head {head[:12]})")
        return
    raise RuntimeError(f"PR #{number}: head/base kept changing; retry the size calculation")


def write_plan(numbers, *, incomplete=False) -> None:
    """Pass only unique, positive item numbers to the write-job matrix."""
    selected = sorted({positive_number(value) for value in numbers})
    if len(selected) > 256:
        raise ValueError("This refresh exceeds GitHub's 256-job matrix limit. Use targeted refreshes.")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        print("numbers=" + json.dumps(selected), file=output)
        if incomplete:
            print("incomplete=true", file=output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("size", "vouch"))
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--plan", action="store_true")
    action.add_argument("--number", type=positive_number)
    args = parser.parse_args()
    api = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ.get("GH_TOKEN", ""))
    if args.number is not None:
        # A writer must never expand its target set after acquiring the lock.
        selected = [args.number]
    else:
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
        try:
            selected = targets(api, os.environ["GITHUB_EVENT_NAME"], event, args.mode)
        except IncompleteDiscovery as error:
            if not args.plan:
                raise
            write_plan(error.matches, incomplete=True)
            return
        if args.plan:
            write_plan(selected)
            return
    family = SIZE_LABELS if args.mode == "size" else VOUCH_LABELS
    definitions = load_labels(ROOT / ".github/labels.json", family)
    label = label_size if args.mode == "size" else label_vouch
    failures = []
    for number in selected:
        try:
            label(api, number, definitions)
        except (ApiError, ValueError, RuntimeError, OSError, KeyError) as error:
            failures.append(number)
            print(f"PR #{number}: {error}", file=sys.stderr)
    if failures:
        raise RuntimeError("PR classification incomplete for: " + ", ".join(map(str, failures)))
    print(f"Completed {args.mode} classification for {len(selected)} open PR target(s).")


if __name__ == "__main__":
    try:
        main()
    except (ApiError, ValueError, RuntimeError, OSError, KeyError) as error:
        sys.exit(f"PR metadata error: {error}")
