#!/usr/bin/env python3
"""Synchronize reviewed labels and reconcile T3-style maintainer takeover states.

Only GitHub metadata is read or changed. No pull-request source is checked out,
executed, approved, closed, or merged. See docs/TRIAGE.md for the state meanings.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
STATES = frozenset({
    "takeover:in-progress", "takeover:blocked", "takeover:needs-dwayne",
    "takeover:ready",
})
ROUTES = frozenset({"needs-dwayne", "takeover:needs-dwayne"})
MAINTAINER = "Dwayne1337"


def number(value):
    if isinstance(value, bool) or not re.fullmatch(r"[1-9][0-9]*", str(value)):
        raise ValueError("An issue or pull-request number must be a positive integer")
    return int(value)


def read_catalog(path=ROOT / ".github/labels.json"):
    entries = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(entries, list) or not entries:
        raise ValueError("Label catalog must be a nonempty array")
    names = set()
    for entry in entries:
        if not isinstance(entry, dict) or set(entry) != {"name", "color", "description"}:
            raise ValueError("Invalid label definition")
        name, color, description = (entry[key] for key in ("name", "color", "description"))
        if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_:-]{1,50}", name):
            raise ValueError("Invalid managed label name")
        if name.casefold() in names:
            raise ValueError("Duplicate managed label")
        names.add(name.casefold())
        if not isinstance(color, str) or not re.fullmatch(r"[a-fA-F0-9]{6}", color):
            raise ValueError("Invalid label color")
        if not isinstance(description, str) or len(description) > 100 or any(ord(c) < 32 for c in description):
            raise ValueError("Invalid label description")
    if not (STATES | ROUTES | {"takeover"}).issubset({entry["name"] for entry in entries}):
        raise ValueError("Missing takeover/routing labels")
    return entries


class GitHub:
    def __init__(self, repository):
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*/[A-Za-z0-9][A-Za-z0-9_.-]*", repository):
            raise ValueError("Invalid GitHub repository")
        self.prefix = "repos/" + repository

    def request(self, method, path, payload=None):
        command = ["gh", "api", "--hostname", "github.com", "--method", method,
                   self.prefix + path, "-H", "Accept: application/vnd.github+json"]
        if payload is not None:
            command.extend(["--input", "-"])
        result = subprocess.run(
            command, input=json.dumps(payload) if payload is not None else None,
            capture_output=True, text=True, check=False,
        )
        if result.returncode:
            # Do not echo arbitrary API bodies, event text, or authorization data.
            raise RuntimeError(f"GitHub {method} {path.split('?')[0]} failed (exit {result.returncode})")
        return json.loads(result.stdout) if result.stdout.strip() else None

    def pages(self, path):
        separator = "&" if "?" in path else "?"
        for page in range(1, 1001):
            values = self.request("GET", f"{path}{separator}per_page=100&page={page}")
            if not isinstance(values, list):
                raise ValueError("Expected a GitHub list response")
            yield from values
            if len(values) < 100:
                return
        raise ValueError("GitHub pagination limit exceeded; refusing an incomplete reconciliation")


def sync_catalog(api, entries):
    existing = {item["name"].casefold(): item for item in api.pages("/labels")}
    changed = 0
    for entry in entries:
        current = existing.get(entry["name"].casefold())
        if current is None:
            api.request("POST", "/labels", entry)
            changed += 1
        elif any(current.get(key, "") != entry[key] for key in ("name", "color", "description")):
            api.request("PATCH", "/labels/" + quote(current["name"], safe=""),
                        {"new_name": entry["name"], "color": entry["color"], "description": entry["description"]})
            changed += 1
    return changed


def latest_state(labels, events):
    active = STATES.intersection(labels)
    ranks = {}
    cleared = {}
    removed = -1
    for event in events:
        action = event.get("event")
        name = event.get("label", {}).get("name")
        event_id = event.get("id")
        if not isinstance(event_id, int) or isinstance(event_id, bool):
            continue
        if action == "labeled" and name in STATES:
            ranks[name] = max(event_id, ranks.get(name, -1))
        if action == "unlabeled" and name in STATES:
            cleared[name] = max(event_id, cleared.get(name, -1))
        if action == "unlabeled" and name == "takeover":
            removed = max(removed, event_id)
    if not active:
        return None
    if len(active) > 1 and not active.issubset(ranks):
        raise ValueError("Cannot order takeover states without their label history")
    winner = max(active, key=lambda name: ranks.get(name, -1))
    # Clearing the newest assignment returns to the queue. Removing an
    # obsolete status during reconciliation leaves a newer assignment intact.
    if ranks:
        latest = max(ranks, key=ranks.get)
        if cleared.get(latest, -1) > ranks[latest]:
            return None
    # Removing the umbrella label explicitly cancels a takeover, unless a newer
    # state was subsequently added. Use live history, not delivery order.
    # Re-adding just the umbrella queues fresh work without reviving an old state.
    if removed > ranks.get(winner, -1):
        return None
    return winner


def plan(item, events):
    labels = {label["name"] for label in item.get("labels", [])}
    if item.get("state") != "open":
        return {"add": [], "remove": [], "assign": False}
    is_pr = "pull_request" in item
    state = latest_state(labels, events) if is_pr else None
    additions = {"takeover"} - labels if state else set()
    removals = STATES.intersection(labels) - ({state} if state else set())
    # Takeovers apply to PRs. Issues can still route directly to Dwayne.
    if not is_pr:
        removals |= {"takeover"}.intersection(labels)
    effective = (labels | additions) - removals
    assignees = {user["login"].casefold() for user in item.get("assignees", [])}
    return {
        "add": sorted(additions),
        "remove": sorted(removals),
        "assign": bool(ROUTES.intersection(effective)) and MAINTAINER.casefold() not in assignees,
    }


def reconcile(api, item_number):
    item_number = number(item_number)
    path = f"/issues/{item_number}"
    item = api.request("GET", path)
    events = list(api.pages(path + "/events")) if "pull_request" in item else []
    result = plan(item, events)
    # A queued old event must not undo newer human edits.
    fresh = api.request("GET", path)
    signature = lambda value: (
        value.get("state"), sorted(label["name"] for label in value.get("labels", [])),
        sorted(user["login"] for user in value.get("assignees", [])),
    )
    # A status can disappear and be re-added between reads with the same
    # final label set but a different winner. Recheck history before writing.
    if (signature(item) != signature(fresh)
            or ("pull_request" in item and any(result.values())
                and result != plan(fresh, api.pages(path + "/events")))):
        raise RuntimeError(f"#{item_number} changed during reconciliation; rerun the workflow")
    if result["add"]:
        api.request("POST", path + "/labels", {"labels": result["add"]})
    for label in result["remove"]:
        api.request("DELETE", path + "/labels/" + quote(label, safe=""))
    if result["assign"]:
        updated = api.request("POST", path + "/assignees", {"assignees": [MAINTAINER]})
        if MAINTAINER.casefold() not in {user["login"].casefold() for user in updated.get("assignees", [])}:
            raise RuntimeError(f"Could not assign #{item_number} to {MAINTAINER}")
    return result


def event_targets(event_name, event, selected=""):
    if event_name in {"issues", "pull_request_target"}:
        if event.get("action") not in {"labeled", "unlabeled"}:
            return []
        label = event.get("label", {}).get("name")
        if label not in STATES | ROUTES | {"takeover"}:
            return []
        item = event.get("issue") or event.get("pull_request") or {}
        return [number(item.get("number"))]
    if event_name == "workflow_dispatch":
        return [number(selected)] if selected else None
    if event_name == "push":
        return None
    raise ValueError("Unsupported triage event")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY", ""))
    parser.add_argument("--sync-labels", action="store_true")
    parser.add_argument("--number", default="")
    args = parser.parse_args()
    api = GitHub(args.repository)
    if args.sync_labels:
        print(f"Synchronized {sync_catalog(api, read_catalog())} label definitions.")
        return
    event_path = os.environ.get("GITHUB_EVENT_PATH")
    if event_path:
        event = json.loads(Path(event_path).read_text(encoding="utf-8"))
        targets = event_targets(os.environ.get("GITHUB_EVENT_NAME", ""), event, args.number)
    else:
        targets = [number(args.number)] if args.number else None
    if targets is None:
        targets = [number(item["number"]) for item in api.pages("/issues?state=open")
                   if {label["name"] for label in item.get("labels", [])}.intersection(STATES | ROUTES | {"takeover"})]
    for target in targets:
        result = reconcile(api, target)
        print(f"#{target}: {json.dumps(result, sort_keys=True)}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, RuntimeError) as error:
        sys.exit(str(error))
