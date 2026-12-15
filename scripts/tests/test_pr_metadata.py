"""Exercise trusted-policy labeling and passive Git diff sizing without a live token."""
import base64
from copy import deepcopy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import textwrap
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("pr_metadata", ROOT / "scripts/pr_metadata.py")
META = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(META)
BASE = "a" * 40
HEAD = "b" * 40
NEW_HEAD = "c" * 40


def definitions(family):
    return {name: {"name": name, "color": "123abc", "description": "Fixture"} for name in family}


class FakeGitHub:
    repository = "Dwayne1337/cinlum"
    token = "fixture-not-a-credential"

    def __init__(self):
        self.revision = BASE
        self.policy = "github:Dwayne1337\ngithub:TrustedUser\n-github:BlockedUser Maintainer decision\n"
        self.pull = {"number": 1, "state": "open", "base": {"sha": BASE},
                     "head": {"sha": HEAD}, "user": {"login": "TrustedUser"}}
        self.permission = "read"
        self.current_labels = {"needs-dwayne", "vouch:unvouched", "size:XXL"}
        self.catalog = {}
        self.calls = []

    def request(self, method, endpoint, data=None):
        self.calls.append((method, endpoint, deepcopy(data)))
        if method == "GET":
            if endpoint == "":
                return {"default_branch": "main"}
            if endpoint == "commits/main":
                return {"sha": self.revision}
            if endpoint.startswith("contents/.github/VOUCHED.td?"):
                if endpoint != "contents/.github/VOUCHED.td?ref=" + self.revision:
                    raise AssertionError("Policy was not read at the frozen default-branch SHA")
                raw = self.policy.encode()
                return {"type": "file", "encoding": "base64", "size": len(raw),
                        "content": base64.b64encode(raw).decode()}
            if endpoint == "pulls/1":
                return deepcopy(self.pull)
            if endpoint.startswith("collaborators/"):
                return {"permission": self.permission}
            if endpoint.startswith("labels/"):
                name = endpoint[7:].replace("%3A", ":")
                if name not in self.catalog:
                    raise META.ApiError(404, endpoint)
                return deepcopy(self.catalog[name])
        if method == "POST" and endpoint == "labels":
            self.catalog[data["name"]] = deepcopy(data)
            return data
        if method == "PATCH" and endpoint.startswith("labels/"):
            self.catalog[data["name"]] = deepcopy(data)
            return data
        if method == "POST" and endpoint == "issues/1/labels":
            self.current_labels.update(data["labels"])
            return []
        if method == "DELETE" and endpoint.startswith("issues/1/labels/"):
            self.current_labels.discard(endpoint.split("/")[-1].replace("%3A", ":"))
            return None
        raise AssertionError(f"Unexpected API operation: {method} {endpoint}")

    def pages(self, endpoint):
        if endpoint == "pulls?state=open&base=a-contributor-branch":
            return iter([])
        if endpoint in {"pulls?state=open", "pulls?state=open&base=main"}:
            return iter([deepcopy(self.pull)] if self.pull["state"] == "open" else [])
        if endpoint == "issues/1/labels":
            return iter({"name": name} for name in sorted(self.current_labels))
        raise AssertionError("Unexpected list endpoint: " + endpoint)

    def writes(self):
        return [call for call in self.calls if call[0] != "GET"]


class TrustPolicy(unittest.TestCase):
    def test_bulk_vouch_reports_missing_authors_and_classifies_later_prs(self):
        api = FakeGitHub()
        request = api.request

        def read_pull(method, endpoint, data=None):
            if endpoint in ("pulls/2", "pulls/3"):
                return {"state": "open", **({"user": None} if endpoint == "pulls/2" else {})}
            return request(method, endpoint, data)

        with tempfile.TemporaryDirectory() as folder:
            event = Path(folder) / "event.json"
            event.write_text("{}")
            env = {"GITHUB_EVENT_PATH": str(event), "GITHUB_EVENT_NAME": "workflow_dispatch",
                   "GITHUB_REPOSITORY": api.repository}
            with patch.dict(os.environ, env, clear=True), patch.object(META.sys, "argv", ["pr_metadata", "vouch"]), \
                    patch.object(META, "GitHub", return_value=api), patch.object(api, "request", side_effect=read_pull), \
                    patch.object(META, "targets", return_value=[2, 3, 1]), \
                    self.assertRaisesRegex(RuntimeError, "classification incomplete for: 2, 3$"):
                META.main()
        self.assertIn("vouch:trusted", api.current_labels)

    def test_interoperable_registry_and_case_insensitive_lookup(self):
        registry = META.parse_vouched("# policy\n\ngithub:Dwayne1337\ngithub:OtherUser reason\n"
                                      "-github:BlockedUser repeated spam\ngithub:dependabot[bot]\n")
        self.assertEqual(registry["dwayne1337"], "vouched")
        self.assertEqual(registry["blockeduser"], "denounced")
        self.assertEqual(registry["dependabot[bot]"], "vouched")

    def test_registry_rejects_malformed_duplicate_and_ambiguous_entries(self):
        invalid = ["user", "github:-bad", "github:two--hyphens", "github:has/slash",
                   "github:user\ngithub:USER", "github:user\n-github:user blocked",
                   "-github:user", "github:user\x00bad", "github:" + "x" * 40]
        for text in invalid:
            with self.subTest(text=text), self.assertRaises(ValueError):
                META.parse_vouched(text)

    def test_bot_and_write_access_precede_the_explicit_list(self):
        api = FakeGitHub()
        registry = {"dependabot[bot]": "denounced", "trusteduser": "denounced"}
        self.assertEqual(META.author_status(api, "dependabot[bot]", registry), "bot")
        self.assertEqual(api.calls, [])
        for permission in ("write", "admin"):
            api.permission = permission
            self.assertEqual(META.author_status(api, "TrustedUser", registry), "collaborator")
        api.permission = "read"
        self.assertEqual(META.author_status(api, "TrustedUser", registry), "denounced")
        self.assertEqual(META.author_status(api, "NewPerson", registry), "unknown")

    def test_permission_errors_are_not_silently_classified_as_unknown(self):
        api = FakeGitHub()
        for status in (401, 403, 429, 500):
            with self.subTest(status=status), patch.object(api, "request", side_effect=META.ApiError(status, "fixture")):
                with self.assertRaises(META.ApiError):
                    META.author_status(api, "TrustedUser", {})
        with patch.object(api, "request", side_effect=META.ApiError(404, "fixture")):
            self.assertEqual(META.author_status(api, "TrustedUser", {"trusteduser": "vouched"}), "vouched")
        api.permission = "unexpected-role"
        with self.assertRaises(ValueError):
            META.author_status(api, "TrustedUser", {})

    def test_policy_requires_complete_regular_file_and_valid_utf8(self):
        api = FakeGitHub()
        self.assertEqual(META.read_policy(api, BASE)["dwayne1337"], "vouched")
        for content in [{}, {"type": "symlink"},
                        {"type": "file", "encoding": "base64", "size": 1, "content": ""},
                        {"type": "file", "encoding": "base64", "size": 1, "content": "@@"},
                        {"type": "file", "encoding": "base64", "size": 1, "content": "/w=="}]:
            with self.subTest(content=content), patch.object(api, "request", return_value=content):
                with self.assertRaises(ValueError):
                    META.read_policy(api, BASE)
        with patch.object(api, "request", side_effect=META.ApiError(404, "fixture")):
            with self.assertRaises(META.ApiError):
                META.read_policy(api, BASE)

    def test_label_uses_default_policy_not_proposed_registry_or_event_author(self):
        api = FakeGitHub()
        api.revision = "d" * 40  # Distinct from both the PR base and head.
        META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
        reads = [endpoint for method, endpoint, _ in api.calls
                 if method == "GET" and endpoint.startswith("contents/.github/VOUCHED.td")]
        self.assertEqual(reads, ["contents/.github/VOUCHED.td?ref=" + api.revision])
        self.assertEqual(api.current_labels, {"needs-dwayne", "size:XXL", "vouch:trusted"})

    def test_invalid_policy_performs_no_label_mutations(self):
        api = FakeGitHub()
        api.policy = "github:user\n-github:user conflict"
        with self.assertRaises(ValueError):
            META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
        self.assertEqual(api.writes(), [])

    def test_changed_policy_recomputes_before_labeling(self):
        api = FakeGitHub()
        with patch.object(META, "default_revision", side_effect=[BASE, NEW_HEAD, NEW_HEAD, NEW_HEAD, NEW_HEAD]), \
             patch.object(META, "read_policy", side_effect=[{"trusteduser": "vouched"}, {"trusteduser": "denounced"}]):
            META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
        applied = [body for method, endpoint, body in api.writes() if endpoint == "issues/1/labels"]
        self.assertEqual(applied, [{"labels": ["vouch:denounced"]}])

    def test_persistent_policy_race_fails_without_changing_labels(self):
        api = FakeGitHub()
        with patch.object(META, "default_revision", side_effect=[BASE, NEW_HEAD] * 3):
            with self.assertRaisesRegex(RuntimeError, "kept changing"):
                META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
        self.assertEqual(api.writes(), [])

    def test_changed_collaborator_status_retries_before_and_after_label_write(self):
        for changed_at in (2, 3):
            with self.subTest(changed_at=changed_at):
                api = FakeGitHub()
                api.pull["user"]["login"] = "BlockedUser"
                api.permission = "write"
                request = api.request
                reads = 0

                def change_permission(method, endpoint, data=None):
                    nonlocal reads
                    if endpoint.startswith("collaborators/"):
                        self.assertEqual(method, "GET")
                        reads += 1
                        if reads == changed_at:
                            api.permission = "read"
                    return request(method, endpoint, data)

                with patch.object(api, "request", side_effect=change_permission):
                    META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
                writes = [body["labels"] for method, endpoint, body in api.writes()
                          if endpoint == "issues/1/labels"]
                expected = [["vouch:trusted"]] if changed_at == 3 else []
                self.assertEqual(writes, expected + [["vouch:denounced"]])
                self.assertEqual(api.current_labels, {"needs-dwayne", "size:XXL", "vouch:denounced"})

    def test_vouch_repairs_a_stale_write_after_a_newer_run_finished(self):
        for change in ("policy", "author"):
            with self.subTest(change=change):
                api = FakeGitHub()
                request = api.request
                raced = []
                def race(method, endpoint, data=None):
                    if method == "POST" and endpoint == "issues/1/labels" and not raced:
                        raced.append(True)
                        if change == "policy":
                            api.revision = NEW_HEAD
                            api.policy = "-github:TrustedUser Maintainer changed the decision\n"
                        else:
                            api.pull["user"]["login"] = "BlockedUser"
                        # The newer run has finished; the old request now arrives late.
                        api.current_labels.difference_update(META.VOUCH_LABELS)
                        api.current_labels.add("vouch:denounced")
                    return request(method, endpoint, data)
                with patch.object(api, "request", side_effect=race):
                    META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
                self.assertEqual(raced, [True])
                self.assertEqual(api.current_labels, {"needs-dwayne", "size:XXL", "vouch:denounced"})


class LabelOperations(unittest.TestCase):
    def test_sync_preserves_other_families_and_is_idempotent(self):
        api = FakeGitHub()
        META.sync_family(api, 1, META.SIZE_LABELS, "size:S")
        self.assertEqual(api.current_labels, {"needs-dwayne", "vouch:unvouched", "size:S"})
        self.assertEqual([call[0] for call in api.writes()], ["POST", "DELETE"])
        api.calls.clear()
        META.sync_family(api, 1, META.SIZE_LABELS, "size:S")
        self.assertEqual(api.writes(), [])
        with self.assertRaises(ValueError):
            META.sync_family(api, 1, META.SIZE_LABELS, "vouch:trusted")

    def test_only_required_family_definitions_are_ensured(self):
        api = FakeGitHub()
        META.ensure_labels(api, definitions(META.SIZE_LABELS))
        self.assertEqual(set(api.catalog), set(META.SIZE_LABELS))
        api.calls.clear()
        META.ensure_labels(api, definitions(META.SIZE_LABELS))
        self.assertEqual(api.writes(), [])

    def test_pr_refresh_does_not_overwrite_newer_catalog_definitions(self):
        api = FakeGitHub()
        api.catalog = definitions(META.SIZE_LABELS + META.VOUCH_LABELS)
        for row in api.catalog.values():
            row.update(description="Newly reviewed", color="112233")
        reviewed = deepcopy(api.catalog)
        META.label_size(api, 1, definitions(META.SIZE_LABELS),
                        inspect=lambda *_: {"production": 2, "tests": 0, "effective": 2, "label": "size:XS"})
        META.label_vouch(api, 1, definitions(META.VOUCH_LABELS))
        self.assertEqual(api.catalog, reviewed)
        self.assertEqual(api.current_labels, {"needs-dwayne", "size:XS", "vouch:trusted"})

    def test_catalog_requires_complete_unique_valid_definitions(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "labels.json"
            valid = list(definitions(META.SIZE_LABELS).values())
            path.write_text(json.dumps(valid))
            self.assertEqual(set(META.load_labels(path, META.SIZE_LABELS)), set(META.SIZE_LABELS))
            invalid = [valid[:-1], valid + [valid[0]], {},
                       [{**row, "color": "invalid"} for row in valid],
                       [{**row, "description": "x" * 101} for row in valid]]
            for value in invalid:
                path.write_text(json.dumps(value))
                with self.assertRaises(ValueError):
                    META.load_labels(path, META.SIZE_LABELS)

    def test_size_sweeps_only_the_pushed_base_without_path_filters(self):
        workflow = (META.ROOT / ".github/workflows/pr-size.yml").read_text(encoding="utf-8")
        self.assertIn("  push:\n    branches: ['**']\n  workflow_dispatch:", workflow)
        self.assertIn('echo "ref=refs/heads/$DEFAULT_BRANCH"', workflow)
        api = FakeGitHub()
        with patch.object(api, "pages", return_value=[{"number": 2}, {"number": 3}]) as pages:
            event = {"ref": "refs/heads/release/v1+fix"}
            self.assertEqual(META.targets(api, "push", event, "size"), [2, 3])
            self.assertEqual(META.targets(api, "push", dict(event, deleted=True), "size"), [])
            pages.assert_called_once_with("pulls?state=open&base=release%2Fv1%2Bfix")

    def test_size_pins_writers_to_trusted_selector_checkout_across_default_branch_changes(self):
        workflow = (ROOT / ".github/workflows/pr-size.yml").read_text()
        select, writer = workflow.split("\n  label:", 1)
        source = textwrap.dedent(select.split("        run: |\n", 1)[1].split("      - id: trusted", 1)[0])
        self.assertIn("WORKFLOW_SHA: ${{ github.workflow_sha }}", select)
        self.assertIn("ref: ${{ steps.source.outputs.ref }}", select)
        self.assertIn("revision: ${{ steps.trusted.outputs.commit }}", select)
        self.assertIn("needs.select.outputs.revision != ''", writer)
        self.assertIn("ref: ${{ needs.select.outputs.revision }}", writer)
        self.assertNotIn("github.workflow_sha", writer)
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "output"
            for event, branch, expected in [
                ("workflow_run", "main", BASE),
                ("workflow_dispatch", "main", BASE),
                ("schedule", "main", BASE),
                ("push", "main", BASE),
                ("push", "topic", "refs/heads/main"),
                ("push", "MAIN", "refs/heads/main"),
                ("workflow_dispatch", "MAIN", None),
                ("workflow_dispatch", "topic", None),
            ]:
                with self.subTest(event=event, branch=branch):
                    output.write_text("")
                    env = {"PATH": os.environ["PATH"], "DEFAULT_BRANCH": "main",
                           "GITHUB_EVENT_NAME": event, "GITHUB_REF": "refs/heads/" + branch,
                           "WORKFLOW_SHA": BASE if branch == "main" else HEAD,
                           "GITHUB_OUTPUT": str(output)}
                    result = subprocess.run(["bash", "-e", "-c", source], cwd=folder, env=env,
                                            capture_output=True, text=True)
                    self.assertEqual(result.returncode == 0, expected is not None, result.stderr)
                    self.assertEqual(output.read_text().strip(), f"ref={expected}" if expected else "")

    def test_size_workflow_bootstraps_only_before_default_branch_installation(self):
        workflow = (ROOT / ".github/workflows/pr-size.yml").read_text(encoding="utf-8")
        targets = workflow.split("      - id: targets\n", 1)[1]
        command = textwrap.dedent(targets.split("        run: |\n", 1)[1].split("\n  discovery:", 1)[0])
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)

            writer = textwrap.dedent(workflow.rsplit("        run: |\n", 1)[1])

            def run(event="push", branch="work", script=command):
                env = {"PATH": os.environ["PATH"], "DEFAULT_BRANCH": "main",
                       "GITHUB_EVENT_NAME": event, "GITHUB_REF": "refs/heads/" + branch,
                       "GITHUB_REPOSITORY": "example/project", "GH_TOKEN": "fixture", "PR_NUMBER": "7",
                       "GITHUB_EVENT_PATH": str(root / "event"), "GITHUB_OUTPUT": str(root / "output")}
                return subprocess.run(["bash", "-e", "-c", script], cwd=root, env=env,
                                      capture_output=True, text=True)

            initial = run()
            self.assertEqual(initial.returncode, 0)
            self.assertIn("::notice::", initial.stdout)
            self.assertNotEqual(run(branch="main").returncode, 0)
            self.assertNotEqual(run("workflow_run").returncode, 0)
            installed = root / ".github/workflows/pr-size.yml"
            installed.parent.mkdir(parents=True)
            installed.touch()
            self.assertNotEqual(run().returncode, 0)
            helper = root / "scripts/pr_metadata.py"
            helper.parent.mkdir()
            (root / "event").write_text("{}")
            helper.write_text("GitHub = lambda *args: None\ntargets = lambda *args: [7]\n")
            classified = run()
            self.assertEqual(classified.returncode, 0, classified.stderr)
            self.assertEqual((root / "output").read_text().strip(), "numbers=[7]")
            helper.write_text("from pathlib import Path\nROOT = Path('.')\nSIZE_LABELS = ()\n"
                              "GitHub = load_labels = lambda *args: None\npositive_number = int\n"
                              "def label_size(api, number, labels): print(number)\n")
            self.assertEqual(run(script=writer).stdout.strip(), "7")
            (installed.parent / "pr-metadata-event.yml").touch()
            helper.write_text("import sys\nassert sys.argv[1:] == ['size', '--plan']\nprint('planned')\n")
            self.assertEqual(run().stdout.strip(), "planned")
            helper.write_text("import sys\nassert sys.argv[1:] == ['size', '--number', '7']\nprint('applied')\n")
            self.assertEqual(run(script=writer).stdout.strip(), "applied")

    def test_pr_notification_is_unprivileged_and_writers_only_run_trusted_code(self):
        workflows = ROOT / ".github/workflows"
        signal = (workflows / "pr-metadata-event.yml").read_text()
        self.assertIn("name: PR metadata event", signal)
        self.assertIn("  pull_request:\n", signal)
        self.assertIn("permissions: {}", signal)
        self.assertIn("types: [opened, reopened, synchronize, edited, ready_for_review, "
                      "converted_to_draft, labeled, unlabeled]", signal)
        self.assertNotIn("uses:", signal)
        self.assertNotIn("${{", signal.split("jobs:", 1)[1])
        for name in ("pr-size", "pr-vouch", "triage"):
            workflow = (workflows / f"{name}.yml").read_text()
            if name == "triage":
                self.assertIn("uses: ./.github/workflows/triage-item.yml", workflow)
                workflow += (workflows / "triage-item.yml").read_text()
            self.assertIn("  workflow_run:\n    workflows: [PR metadata event]\n    types: [requested]", workflow)
            self.assertIn("  schedule:", workflow)
            self.assertNotIn("pull_request_target:", workflow)
            self.assertNotIn("ref: ${{ github.event.repository.default_branch }}", workflow)
            self.assertNotIn("github.event.workflow_run.head_sha", workflow)
            self.assertNotIn("ref: ${{ github.sha }}", workflow)
            if name != "pr-size":
                checkouts = 3 if name == "triage" else 2
                self.assertEqual(workflow.count("ref: ${{ github.workflow_sha }}"), checkouts)
                self.assertEqual(workflow.count('run: test "$GITHUB_REF" = "refs/heads/$DEFAULT_BRANCH"'),
                                 checkouts - 1)
            self.assertNotIn("download-artifact", workflow)
            selector = workflow.split("  select:\n", 1)[1].split("\n  label:", 1)[0].split("\n  triage:", 1)[0]
            self.assertNotIn(": write", selector)
            self.assertIn("--plan", selector)
            self.assertNotIn("github.event.workflow_run.id", workflow)
            self.assertNotIn("workflow_run.pull_requests[", workflow)
            self.assertIn("needs.select.outputs.numbers != '[]'", workflow)
            self.assertIn("number: ${{ fromJSON(needs.select.outputs.numbers) }}", workflow)
            group = name if name != "triage" else "cinlum-maintainer-triage"
            self.assertIn("group: " + group + "-${{ matrix.number }}\n      cancel-in-progress: false", workflow)
            self.assertIn("fail-fast: false", workflow)
            self.assertIn('--item "$ITEM_NUMBER"' if name == "triage" else '--number "$PR_NUMBER"', workflow)

    def test_only_triage_uses_the_notification_scheduling_hint(self):
        workflows = ROOT / ".github/workflows"
        signal = (workflows / "pr-metadata-event.yml").read_text()
        title = signal.split("run-name: >-", 1)[1].split("\non:", 1)[0]
        self.assertEqual(" ".join(title.split()), (
            "${{ (github.event.action == 'reopened' || github.event.label.name == 'takeover' || "
            "github.event.label.name == 'needs-dwayne' || startsWith(github.event.label.name, 'takeover:')) "
            "&& 'PR metadata and triage' || 'PR metadata only' }}"
        ))
        triage = (workflows / "triage.yml").read_text()
        selector = triage.split("\n  select:\n", 1)[1].split("    runs-on:", 1)[0]
        self.assertIn("(github.event_name != 'workflow_run' || "
                      "github.event.workflow_run.display_title != 'PR metadata only') &&", selector)
        self.assertEqual(triage.count("display_title"), 1)
        for name in ("pr-size", "pr-vouch", "triage-item"):
            self.assertNotIn("display_title", (workflows / f"{name}.yml").read_text())

    def test_notify_matches_live_fork_heads_without_relying_on_pr_associations(self):
        api = FakeGitHub()
        api.pull["head"].update(ref="topic", repo={"id": 2})
        event = {"repository": {"id": 1}, "workflow_run": {
            "event": "pull_request", "repository": {"id": 1},
            "path": ".github/workflows/pr-metadata-event.yml", "head_sha": HEAD,
            "head_branch": "topic", "head_repository": {"id": 2}, "pull_requests": []}}
        others = [dict(api.pull, number=9, head=dict(api.pull["head"], **change))
                  for change in ({"sha": BASE}, {"ref": "different"}, {"repo": {"id": 1}}, {"repo": None})]
        with patch.object(api, "pages", return_value=[*others, api.pull]):
            for mode in ("size", "vouch"):
                self.assertEqual(META.targets(api, "workflow_run", event, mode), [1])
            event["workflow_run"]["pull_requests"] = [{"number": 9}]
            self.assertEqual(META.targets(api, "workflow_run", event, "size"), [1])
        for change in ({"event": "push"}, {"path": "other.yml"}, {"repository": {"id": 3}},
                       {"head_repository": None}, {"head_sha": NEW_HEAD}):
            other = dict(event, workflow_run=dict(event["workflow_run"], **change))
            self.assertEqual(META.targets(api, "workflow_run", other, "vouch"), [])
        event["workflow_run"]["head_sha"] = "topic"
        with self.assertRaises(ValueError):
            META.targets(api, "workflow_run", event, "size")

    def test_notification_page_failures_keep_only_verified_matches_and_report_incomplete(self):
        head = {"sha": HEAD, "ref": "topic", "repo": {"id": 2}}
        event = {"repository": {"id": 1}, "workflow_run": {
            "event": "pull_request", "repository": {"id": 1},
            "path": ".github/workflows/pr-metadata-event.yml", "head_sha": HEAD,
            "head_branch": "topic", "head_repository": head["repo"], "pull_requests": [{"number": 99}]}}
        first = [{"number": n, "state": "open", "head": head if n in (1, 5) else dict(head, sha=BASE)}
                 for n in range(1, 101)]
        with tempfile.TemporaryDirectory() as folder:
            payload = Path(folder) / "event"
            payload.write_text(json.dumps(event))
            output = Path(folder) / "output"
            env = {"GITHUB_EVENT_PATH": str(payload), "GITHUB_EVENT_NAME": "workflow_run",
                   "GITHUB_OUTPUT": str(output), "GITHUB_REPOSITORY": "example/project", "GH_TOKEN": "fixture"}
            for mode in ("size", "vouch"):
                for pages, expected in (([], []), ([first], [1, 5])):
                    output.write_text("")
                    failure = META.ApiError(503, "pulls")
                    with self.subTest(mode=mode, matches=expected), patch.dict(os.environ, env, clear=True), \
                            patch.object(META.sys, "argv", ["pr_metadata", mode, "--plan"]), \
                            patch.object(META.GitHub, "request", side_effect=[*pages, failure]) as request:
                        META.main()
                        self.assertEqual(output.read_text().splitlines(),
                                         [f"numbers={expected}", "incomplete=true"])
                        self.assertEqual([call.args for call in request.call_args_list],
                                         [("GET", f"pulls?state=open&per_page=100&page={n}")
                                          for n in range(1, len(pages) + 2)])
        with self.assertRaises(ValueError):
            META.workflow_pulls(event, [first[0], dict(first[0], number=-1)])

    def test_discovery_failure_reporting_is_independent_of_all_writers(self):
        for name in ("pr-size", "pr-vouch", "triage"):
            workflow = (ROOT / f".github/workflows/{name}.yml").read_text()
            selector, rest = workflow.split("\n  discovery:\n")
            self.assertIn("incomplete: ${{ steps.targets.outputs.incomplete }}", selector)
            report, writer = rest.split("\n  triage:" if name == "triage" else "\n  label:")
            self.assertIn("if: needs.select.outputs.incomplete == 'true'", report)
            self.assertIn("permissions: {}", report)
            self.assertIn("exit 1", report)
            self.assertIn("needs: [catalog, select]" if name == "triage" else "needs: select", writer)
            self.assertNotIn("discovery", writer)

    def test_plan_selects_all_matching_pr_numbers_once_and_writer_cannot_fan_out(self):
        api = FakeGitHub()
        api.pull["head"].update(ref="topic", repo={"id": 2})
        event = {"repository": {"id": 1}, "workflow_run": {
            "event": "pull_request", "repository": {"id": 1},
            "path": ".github/workflows/pr-metadata-event.yml", "head_sha": HEAD,
            "head_branch": "topic", "head_repository": {"id": 2}, "pull_requests": []}}
        with tempfile.TemporaryDirectory() as folder:
            payload = Path(folder) / "event"
            payload.write_text(json.dumps(event))
            output = Path(folder) / "output"
            env = {"GITHUB_EVENT_PATH": str(payload), "GITHUB_EVENT_NAME": "workflow_run",
                   "GITHUB_OUTPUT": str(output), "GITHUB_REPOSITORY": api.repository}
            with patch.dict(os.environ, env, clear=True), patch.object(META, "GitHub", return_value=api):
                for mode in ("size", "vouch"):
                    with patch.object(api, "pages", return_value=[dict(api.pull, number=9), api.pull, api.pull]), \
                            patch.object(META.sys, "argv", ["pr_metadata", mode, "--plan"]):
                        META.main()
                    self.assertEqual(api.writes(), [])
                    with patch.object(META.sys, "argv", ["pr_metadata", mode, "--number", "9"]), \
                            patch.object(META, "targets", side_effect=AssertionError("writer expanded targets")), \
                            patch.object(META, "label_" + mode) as writer:
                        META.main()
                        writer.assert_called_once()
                        self.assertEqual(writer.call_args.args[1], 9)
                self.assertEqual(output.read_text().splitlines(), ["numbers=[1, 9]"] * 2)
                with self.assertRaises(ValueError):
                    META.write_plan(["1\nnumbers=[3]"])
                with self.assertRaisesRegex(ValueError, "matrix limit"):
                    META.write_plan(range(1, 258))
                self.assertEqual(output.read_text().splitlines(), ["numbers=[1, 9]"] * 2)

    def test_event_selection_and_refresh_commands(self):
        api = FakeGitHub()
        for mode in ("size", "vouch"):
            self.assertEqual(META.targets(api, "schedule", {}, mode), [1])
            event = {"ref": "refs/heads/main", "repository": {"default_branch": "main"}}
            self.assertEqual(META.targets(api, "push", event, mode), [1])
            event["ref"] = "refs/heads/a-contributor-branch"
            self.assertEqual(META.targets(api, "push", event, mode), [])
            self.assertEqual(META.targets(api, "workflow_dispatch", {"inputs": {"pr_number": "0"}}, mode), [1])
            self.assertEqual(META.targets(api, "workflow_dispatch", {"inputs": {"pr_number": "42"}}, mode), [42])
        event = {"issue": {"number": 1, "pull_request": {"url": "fixture"}},
                 "comment": {"body": "/recheck-vouch"}}
        self.assertEqual(META.targets(api, "issue_comment", event, "vouch"), [1])
        event["comment"]["body"] = "please /recheck-vouch someday"
        self.assertEqual(META.targets(api, "issue_comment", event, "vouch"), [])
        event["comment"]["body"] = "/recheck-vouch\n"
        del event["issue"]["pull_request"]
        self.assertEqual(META.targets(api, "issue_comment", event, "vouch"), [])
        for invalid in ("-1", "abc", "1; command", True):
            with self.assertRaises(ValueError):
                META.targets(api, "workflow_dispatch", {"inputs": {"pr_number": invalid}}, "size")

    def test_api_pagination_consumes_every_page(self):
        api = META.GitHub("Dwayne1337/cinlum", "fixture")
        with patch.object(api, "request", side_effect=[list(range(100)), [100]]) as request:
            self.assertEqual(list(api.pages("pulls?state=open")), list(range(101)))
        self.assertEqual(request.call_args_list[-1].args[1], "pulls?state=open&per_page=100&page=2")

    def test_size_rechecks_changed_head_before_applying_a_label(self):
        api = FakeGitHub()
        seen = []
        def inspect(_, number, base, head):
            seen.append(head)
            if len(seen) == 1:
                api.pull["head"]["sha"] = NEW_HEAD
                return {"production": 1, "tests": 0, "effective": 1, "label": "size:XS"}
            return {"production": 20, "tests": 100, "effective": 20, "label": "size:S"}
        META.label_size(api, 1, definitions(META.SIZE_LABELS), inspect=inspect)
        self.assertEqual(seen, [HEAD, NEW_HEAD])
        self.assertIn("size:S", api.current_labels)
        self.assertNotIn("size:XS", api.current_labels)

    def test_size_repairs_a_stale_write_after_a_newer_run_finished(self):
        for changed_ref in ("head", "base"):
            with self.subTest(changed_ref=changed_ref):
                api = FakeGitHub()
                request = api.request
                seen = []
                raced = []
                def inspect(_, number, base, head):
                    seen.append((base, head))
                    effective = 1 if len(seen) == 1 else 20
                    return {"production": effective, "tests": 0, "effective": effective,
                            "label": META.size_label(effective)}
                def race(method, endpoint, data=None):
                    if method == "POST" and endpoint == "issues/1/labels" and not raced:
                        raced.append(True)
                        api.pull[changed_ref]["sha"] = NEW_HEAD
                        # A newer classifier finished before this old API write landed.
                        api.current_labels.difference_update(META.SIZE_LABELS)
                        api.current_labels.add("size:S")
                    return request(method, endpoint, data)
                with patch.object(api, "request", side_effect=race):
                    META.label_size(api, 1, definitions(META.SIZE_LABELS), inspect=inspect)
                expected = (BASE, NEW_HEAD) if changed_ref == "head" else (NEW_HEAD, HEAD)
                self.assertEqual(seen, [(BASE, HEAD), expected])
                self.assertEqual(api.current_labels, {"needs-dwayne", "vouch:unvouched", "size:S"})

    def test_closed_pr_and_unstable_fetch_do_not_mutate_labels(self):
        api = FakeGitHub()
        api.pull["state"] = "closed"
        META.label_size(api, 1, definitions(META.SIZE_LABELS), inspect=lambda *_: self.fail("No diff for a closed PR"))
        self.assertEqual(api.writes(), [])
        api.pull["state"] = "open"
        with self.assertRaisesRegex(RuntimeError, "kept changing"):
            META.label_size(api, 1, definitions(META.SIZE_LABELS), inspect=lambda *_: None)
        self.assertEqual(api.writes(), [])


class PassiveDiff(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.run_git("init", "--quiet")
        self.run_git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                     "commit", "--allow-empty", "--quiet", "-m", "base")
        self.base = self.run_git("rev-parse", "HEAD").strip()

    def run_git(self, *args):
        result = subprocess.run(["git", "-C", str(self.root), *args], env=META.git_environment(),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, check=True)
        return result.stdout

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def commit(self):
        self.run_git("add", ".")
        self.run_git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                     "commit", "--quiet", "-m", "fixture", "--allow-empty")
        return self.run_git("rev-parse", "HEAD").strip()

    def measure(self):
        return META.measure_diff(self.root / ".git", self.base, self.commit())

    def test_threshold_boundaries(self):
        for lines, label in ((0, "XS"), (9, "XS"), (10, "S"), (29, "S"), (30, "M"),
                             (99, "M"), (100, "L"), (499, "L"), (500, "XL"),
                             (999, "XL"), (1000, "XXL")):
            self.assertEqual(META.size_label(lines), "size:" + label)
        for value in (-1, True, 1.5):
            with self.assertRaises(ValueError):
                META.size_label(value)

    def test_mixed_pr_ignores_test_lines(self):
        self.write("crates/core/src/lib.rs", "production\n" * 20)
        self.write("scripts/tests/test_feature.py", "test\n" * 1000)
        result = self.measure()
        self.assertEqual(result, {"total": 1020, "production": 20, "tests": 1000,
                                  "effective": 20, "label": "size:S"})

    def test_non_test_binary_makes_a_test_diff_mixed_even_without_line_counts(self):
        self.write("tests/example.rs", "test\n" * 30)
        self.assertEqual(self.measure()["label"], "size:M")
        (self.root / "image.bin").write_bytes(b"\0binary")
        self.assertEqual(self.measure(), {"production": 0, "tests": 30, "total": 30,
                                          "effective": 0, "label": "size:XS"})

    def test_test_only_pr_counts_its_tests(self):
        self.write("apps/apple/iOSUITests/FeatureTests.swift", "test\n" * 1000)
        result = self.measure()
        self.assertEqual((result["production"], result["effective"], result["label"]), (0, 1000, "size:XXL"))

    def test_native_and_upstream_test_paths_are_excluded(self):
        paths = ["__tests__/one.ts", "test/two.py", "tests/three.rs", "apps/server/integration/four.ts",
                 "app/five.test.ts", "app/six.spec.ts", "app/seven.browser.ts", "app/eight.integration.ts",
                 "apps/android/app/src/test/kotlin/FeatureTest.kt",
                 "apps/android/app/src/androidTest/kotlin/FeatureTest.kt",
                 "apps/apple/Tests/Helper.swift", "apps/apple/tvOSUITests/Fixture.swift",
                 "apps/apple/Elsewhere/FeatureTests.swift", "crates/core/src/profile_tests.rs"]
        self.write("production.rs", "one\n")
        for path in paths:
            self.write(path, "test\n" * 10)
        result = self.measure()
        self.assertEqual(result["production"], 1)
        self.assertEqual(result["tests"], 10 * len(paths))

    def test_whitespace_and_blank_lines_are_ignored(self):
        self.write("source.rs", "fn value() {\n  println!(\"value\");\n}\n")
        self.base = self.commit()
        self.write("source.rs", "\nfn value(){\n\n    println!(\"value\");\n}\n\n")
        self.assertEqual(self.measure()["effective"], 0)

    def test_mixed_hunk_counts_blank_lines_at_size_threshold(self):
        self.write("source.rs", "first\n\n" + "more\n" * 8)
        result = self.measure()
        self.assertEqual((result["effective"], result["label"]), (10, "size:S"))

    def test_lockfiles_and_generated_files_still_count(self):
        self.write("Cargo.lock", "dependency\n" * 300)
        self.write("generated/bindings.rs", "generated\n" * 200)
        self.assertEqual(self.measure()["label"], "size:XL")

    def test_production_and_cross_boundary_moves_ignore_unrelated_test_additions(self):
        self.write("old.rs", "existing production\n" * 500)
        self.write("tests/helper.rs", "helper\n" * 80)
        self.write("example.rs", "example\n" * 40)
        self.base = self.commit()
        (self.root / "old.rs").rename(self.root / "new.rs")
        (self.root / "tests/helper.rs").rename(self.root / "helper.rs")
        (self.root / "example.rs").rename(self.root / "tests/example.rs")
        self.write("helper.rs", "helper\n" * 80 + "added to production\n")
        self.write("tests/example.rs", "example\n" * 39)
        for extra in (0, 1000):
            with self.subTest(extra=extra):
                if extra:
                    self.write("tests/unrelated.rs", "other\n" * extra)
                self.assertEqual(self.measure(), {"production": 2, "tests": extra, "total": 2 + extra,
                                                  "effective": 2, "label": "size:XS"})

    def test_binary_and_renamed_paths_parse_without_text_execution(self):
        binary = self.root / "image.bin"
        binary.write_bytes(b"\0binary\xff")
        self.write("old name.rs", "existing\n")
        self.base = self.commit()
        (self.root / "old name.rs").rename(self.root / "new name.rs")
        binary.write_bytes(b"\0other\xff")
        self.assertEqual(self.measure()["effective"], 0)
        self.assertEqual(list(META.numstat_changes(b"2\t3\t\0old\tname\0new\nname\0")),
                         [(b"old\tname", 3), (b"new\nname", 2)])
        for invalid in (b"1\t1\tmissing-nul", b"1\t1\t\0old\0", b"-\t1\tx\0"):
            with self.assertRaises(ValueError):
                list(META.numstat_changes(invalid))

    def test_git_ignores_ambient_configuration_and_keeps_credentials_out_of_argv(self):
        with patch.dict(os.environ, {"GIT_TRACE": "1", "GIT_EXTERNAL_DIFF": "untrusted-command",
                                    "GIT_CONFIG_COUNT": "50"}):
            env = META.git_environment("fixture-secret")
        self.assertNotIn("GIT_TRACE", env)
        self.assertNotIn("GIT_EXTERNAL_DIFF", env)
        self.assertEqual(env["GIT_CONFIG_COUNT"], "1")
        with patch.object(META.subprocess, "run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = b""
            META.git(self.root / ".git", "fetch", "fixture", token="fixture-secret")
        arguments = run.call_args.args[0]
        self.assertNotIn("fixture-secret", " ".join(arguments))
        self.assertIn("core.hooksPath=" + os.devnull, arguments)
        self.assertIn("submodule.recurse=false", arguments)
        self.assertIn("protocol.allow=never", arguments)


if __name__ == "__main__":
    unittest.main()
