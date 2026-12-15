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

from pr_metadata import IncompleteDiscovery, decode_file, workflow_pulls, write_plan

ROOT = Path(__file__).resolve().parents[1]
STATES = frozenset({
    "takeover:in-progress", "takeover:blocked", "takeover:needs-dwayne",
    "takeover:ready",
})
ROUTES = frozenset({"needs-dwayne", "takeover:needs-dwayne"})
MAINTAINER = "Dwayne1337"
ITEM_ERRORS = (ValueError, KeyError, OSError, RuntimeError, TypeError, AttributeError)


def number(value):
    if isinstance(value, bool) or not re.fullmatch(r"[1-9][0-9]*", str(value)):
        raise ValueError("An issue or pull-request number must be a positive integer")
    return int(value)


def parse_catalog(text):
    entries = json.loads(text)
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


def takeover_labels(labels, events):
    active = STATES.intersection(labels)
    ranks = {}
    cleared = {}
    workflow_deletes = {}
    added = bot_added = -1
    for event in events:
        action = event.get("event")
        name = event.get("label", {}).get("name")
        event_id = event.get("id")
        if not isinstance(event_id, int) or isinstance(event_id, bool):
            continue
        actor = (event.get("actor") or {}).get("login")
        # A recovery POST restores the original decision. Its later event ID
        # must not supersede a human edit made while the POST was in flight.
        if action == "labeled" and name in STATES and actor != "github-actions[bot]":
            ranks[name] = max(event_id, ranks.get(name, -1))
        if action == "unlabeled" and (name in STATES or name == "takeover"):
            # A DELETE has no compare-and-swap. An Actions cleanup that races
            # a reapplication must not count as a maintainer clearing the state.
            removals = workflow_deletes if actor == "github-actions[bot]" else cleared
            removals[name] = max(event_id, removals.get(name, -1))
        if action == "labeled" and name == "takeover":
            if actor == "github-actions[bot]":
                bot_added = max(bot_added, event_id)
            else:
                added = max(added, event_id)
    removed = cleared.get("takeover", -1)
    queue = {"takeover"}.intersection(labels)
    # A bot POST may have landed on either side of a cancellation. Only
    # another human queue or status decision can restart the takeover.
    if bot_added > added and removed > max(added, max(ranks.values(), default=-1)):
        queue.clear()
    elif workflow_deletes.get("takeover", -1) > added > removed:
        # A cleanup DELETE raced a deliberate requeue.
        queue.add("takeover")
    if len(active) > 1 and not active.issubset(ranks):
        raise ValueError("Cannot order takeover states without their label history")
    if ranks:
        latest = max(ranks, key=ranks.get)
        if cleared.get(latest, -1) > ranks[latest]:
            # A status queues the PR even if it was cleared before the bot
            # added the umbrella. Clearing a status cannot undo cancellation.
            if ranks[latest] > removed:
                queue.add("takeover")
            return queue
        # Recover only the newest decision, even on a later pass if GitHub
        # delivered the workflow's removal event after our post-delete read.
        if workflow_deletes.get(latest, -1) > ranks[latest]:
            active = active | {latest}
    if not active:
        return queue
    winner = max(active, key=lambda name: ranks.get(name, -1))
    # Removing the umbrella label explicitly cancels a takeover, unless a newer
    # state was subsequently added. Use live history, not delivery order.
    # Re-adding just the umbrella queues fresh work without reviving an old state.
    if removed > ranks.get(winner, -1):
        return queue
    return {"takeover", winner}


def plan(item, events):
    labels = {label["name"] for label in item.get("labels", [])}
    if item.get("state") != "open":
        return {"add": [], "remove": [], "assign": False}
    is_pr = "pull_request" in item
    # Takeovers apply to PRs. Issues can still route directly to Dwayne.
    desired = takeover_labels(labels, events) if is_pr else set()
    additions = desired - labels
    removals = (STATES | {"takeover"}).intersection(labels) - desired
    effective = (labels | additions) - removals
    assignees = {user["login"].casefold() for user in item.get("assignees", [])}
    return {
        "add": sorted(additions),
        "remove": sorted(removals),
        "assign": bool(ROUTES.intersection(effective)) and MAINTAINER.casefold() not in assignees,
    }


def fresh_plan(api, item_number, path, *, verify_assignment=False):
    def decision(value):
        events = api.pages(path + "/events") if "pull_request" in value else []
        if verify_assignment:
            if MAINTAINER.casefold() not in {user["login"].casefold() for user in value.get("assignees", [])}:
                raise RuntimeError(f"Could not assign #{item_number} to {MAINTAINER}")
            # Ask whether the live labels and history still request assignment.
            value = dict(value, assignees=[])
        return plan(value, events)

    item = api.request("GET", path)
    result = decision(item)
    # A queued old event must not undo newer human edits.
    fresh = api.request("GET", path)
    # Size and Vouch can label the PR concurrently without changing this decision.
    relevant = STATES | ROUTES | {"takeover"}
    signature = lambda value: (
        value.get("state"), relevant.intersection(label["name"] for label in value.get("labels", [])),
        sorted(user["login"] for user in value.get("assignees", [])),
    )
    # A status can disappear and be re-added between reads with the same
    # final label set but a different winner. Recheck history before writing.
    if (signature(item) != signature(fresh)
            or ("pull_request" in item and any(result.values())
                and result != decision(fresh))):
        raise RuntimeError(f"#{item_number} changed during reconciliation; rerun the workflow")
    return result


def reconcile(api, item_number):
    item_number = number(item_number)
    path = f"/issues/{item_number}"
    changes = {"add": [], "remove": [], "assign": False}
    # Replan after each label mutation, including the final DELETE. Never
    # continue deleting or assigning from the previous decision after a race.
    for _ in range(2 * len(STATES) + 4):
        result = fresh_plan(api, item_number, path)
        if result["add"]:
            api.request("POST", path + "/labels", {"labels": result["add"]})
            changes["add"].extend(result["add"])
            continue
        if result["remove"]:
            label = result["remove"][0]
            api.request("DELETE", path + "/labels/" + quote(label, safe=""))
            changes["remove"].append(label)
            continue
        if result["assign"]:
            updated = api.request("POST", path + "/assignees", {"assignees": [MAINTAINER]})
            if MAINTAINER.casefold() not in {user["login"].casefold() for user in updated.get("assignees", [])}:
                raise RuntimeError(f"Could not assign #{item_number} to {MAINTAINER}")
            if not fresh_plan(api, item_number, path, verify_assignment=True)["assign"]:
                # GitHub has no conditional unassign. A maintainer may have
                # assigned independently while the POST was in flight.
                raise RuntimeError(f"Routing withdrawn during assignment of #{item_number}. "
                                   "Review the assignees manually.")
            changes["assign"] = True
        return changes
    raise RuntimeError(f"#{item_number} kept changing during reconciliation; rerun the workflow")


def event_targets(event_name, event, selected="", *, api=None):
    if event_name == "workflow_run":
        return workflow_pulls(event, api.pages("/pulls?state=open"))
    if event_name == "issues":
        if event.get("action") not in {"labeled", "unlabeled", "reopened"}:
            return []
        label = (event.get("label") or {}).get("name")
        if event["action"] != "reopened" and label not in STATES | ROUTES | {"takeover"}:
            return []
        item = event.get("issue") or {}
        return [number(item.get("number"))]
    if event_name == "workflow_dispatch":
        return [number(selected)] if selected else None
    if event_name in {"push", "schedule"}:
        return None
    raise ValueError("Unsupported triage event")


def notification_plan(api, targets):
    """Keep independent PRs eligible even if another head match cannot be read."""
    actionable, failed = [], []
    for target in sorted({number(n) for n in targets}):
        path = f"/issues/{target}"
        try:
            # A racing cleanup can leave a PR actionable with no visible label.
            decision = plan(api.request("GET", path), api.pages(path + "/events"))
        except ITEM_ERRORS as error:
            failed.append(target)
            print(f"::warning::Could not evaluate triage for PR #{target} ({type(error).__name__})",
                  file=sys.stderr)
            continue
        if any(decision.values()):
            actionable.append(target)
    return actionable, failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY", ""))
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--sync-labels", action="store_true")
    action.add_argument("--plan", action="store_true")
    action.add_argument("--item", type=number)
    parser.add_argument("--number", default="")
    args = parser.parse_args()
    api = GitHub(args.repository)
    if args.sync_labels:
        # The catalog job holds the writer lock. Omit ref so GitHub serves the
        # current default branch even when an older workflow is rerun.
        content = api.request("GET", "/contents/.github/labels.json")
        entries = parse_catalog(decode_file(content, "labels.json"))
        print(f"Synchronized {sync_catalog(api, entries)} label definitions.")
        return
    event_path = os.environ.get("GITHUB_EVENT_PATH")
    incomplete = False
    if args.item is not None:
        targets = [args.item]
    elif event_path:
        event = json.loads(Path(event_path).read_text(encoding="utf-8"))
        try:
            targets = event_targets(os.environ.get("GITHUB_EVENT_NAME", ""), event, args.number, api=api)
        except IncompleteDiscovery as error:
            if not args.plan:
                raise
            targets = error.matches
            incomplete = True
    else:
        targets = [number(args.number)] if args.number else None
    if targets is None:
        targets = [number(item["number"]) for item in api.pages("/issues?state=open")
                   if "pull_request" in item or any(label["name"] in STATES | ROUTES | {"takeover"}
                                                    for label in item.get("labels", []))]
    if args.plan:
        failed = []
        if os.environ.get("GITHUB_EVENT_NAME") == "workflow_run":
            targets, failed = notification_plan(api, targets)
        write_plan(targets, incomplete=incomplete)
        if failed:
            # Report independently so a partial read never blocks healthy writers.
            with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
                print("failed=" + json.dumps(failed), file=output)
        return
    failures = []
    for target in targets:
        try:
            result = reconcile(api, target)
        except ITEM_ERRORS as error:
            failures.append(f"#{target}")
            print(f"#{target}: {error}", file=sys.stderr)
            continue
        print(f"#{target}: {json.dumps(result, sort_keys=True)}")
    if failures:
        raise RuntimeError("Triage incomplete for " + ", ".join(failures))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, RuntimeError) as error:
        sys.exit(str(error))
