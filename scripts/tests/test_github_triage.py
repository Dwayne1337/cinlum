import base64
import contextlib
import copy
import io
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
SPEC = importlib.util.spec_from_file_location("github_triage", Path(__file__).resolve().parents[1] / "github_triage.py")
triage = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(triage)


def item(labels, *, pr=True, assignees=(), state="open"):
    result = {
        "number": 7, "state": state,
        "labels": [{"name": value} for value in labels],
        "assignees": [{"login": value} for value in assignees],
    }
    if pr:
        result["pull_request"] = {}
    return result


def event(ident, action, label):
    return {"id": ident, "event": action, "label": {"name": label}}


class MemoryAPI:
    def __init__(self, value, events=()):
        self.item = copy.deepcopy(value)
        self.events = list(events)
        self.calls = []
        self.reads = 0
        self.race = False

    def pages(self, path):
        if path.endswith("/events"):
            return iter(self.events)
        raise AssertionError(path)

    def request(self, method, path, payload=None):
        self.calls.append((method, path, payload))
        if method == "GET":
            self.reads += 1
            if self.race and self.reads == 2:
                self.item["labels"].append({"name": "takeover:blocked"})
            return copy.deepcopy(self.item)
        if method == "POST" and path.endswith("/labels"):
            self.item["labels"].extend({"name": value} for value in payload["labels"])
        elif method == "DELETE":
            from urllib.parse import unquote
            label = unquote(path.rsplit("/", 1)[-1])
            self.item["labels"] = [value for value in self.item["labels"] if value["name"] != label]
        elif method == "POST" and path.endswith("/assignees"):
            self.item["assignees"].extend({"login": value} for value in payload["assignees"])
        else:
            raise AssertionError((method, path, payload))
        return copy.deepcopy(self.item)


class TriageTests(unittest.TestCase):
    def test_sweep_admission_precedes_catalog_and_item_writes(self):
        api = mock.Mock(spec=triage.GitHub)
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "output"
            for count in (257, 256):
                api.pages.return_value = [dict(item([]), number=n) for n in range(1, count + 1)]
                with mock.patch.dict(triage.os.environ, {"GITHUB_OUTPUT": str(output)}, clear=True), \
                        mock.patch.object(triage, "GitHub", return_value=api), \
                        mock.patch.object(triage.sys, "argv", ["triage", "--plan"]):
                    if count == 257:
                        with self.assertRaisesRegex(ValueError, "matrix limit"):
                            triage.main()
                        self.assertFalse(output.exists())
                    else:
                        triage.main()
                        self.assertEqual(json.loads(output.read_text().removeprefix("numbers=")),
                                         list(range(1, 257)))
                api.request.assert_not_called()

    def test_bulk_retry_recovers_pr_with_no_remaining_triage_labels(self):
        status = "takeover:blocked"
        api = MemoryAPI(item(["bug"]), [event(1, "labeled", status),
                        dict(event(2, "unlabeled", status), actor={"login": "github-actions[bot]"})])
        pages = api.pages
        api.pages = lambda path: [api.item, dict(item([], pr=False), number=8)] if path == "/issues?state=open" else pages(path)
        with mock.patch.object(triage, "GitHub", return_value=api), \
                mock.patch.object(triage.sys, "argv", ["github_triage.py"]), \
                mock.patch.dict(triage.os.environ, {}, clear=True), contextlib.redirect_stdout(io.StringIO()):
            triage.main()
        self.assertEqual({label["name"] for label in api.item["labels"]}, {"bug", "takeover", status})
        self.assertTrue(all(path.startswith("/issues/7") for _, path, _ in api.calls))

    def test_withdrawn_route_during_assignment_reports_conflict_without_unassigning(self):
        class DuringAssignment(MemoryAPI):
            def request(self, method, path, payload=None):
                response = super().request(method, path, payload)
                if path.endswith("/assignees"):
                    if "pull_request" in self.item:
                        self.events.append(event(2, "unlabeled", "takeover"))
                    else:
                        self.item["labels"].clear()
                return response

        for pr in (True, False):
            labels = ["takeover", "takeover:needs-dwayne"] if pr else ["needs-dwayne"]
            api = DuringAssignment(item(labels, pr=pr, assignees=["Contributor"]),
                                   [event(1, "labeled", labels[-1])])
            with self.subTest(pr=pr), self.assertRaisesRegex(RuntimeError, "Routing withdrawn"):
                triage.reconcile(api, 7)
            self.assertEqual([user["login"] for user in api.item["assignees"]], ["Contributor", triage.MAINTAINER])
            self.assertFalse(any(method == "DELETE" for method, _, _ in api.calls))

    def test_bulk_reconciliation_reports_all_failures_after_attempting_later_items(self):
        api = mock.Mock()
        api.pages.return_value = [dict(item(["needs-dwayne"]), number=n) for n in range(7, 11)]
        output, errors = io.StringIO(), io.StringIO()
        results = [RuntimeError("changed during reconciliation"), {"assign": True},
                   OSError("read failed"), {"assign": False}]
        with mock.patch.object(triage, "GitHub", return_value=api), \
                mock.patch.object(triage, "reconcile", side_effect=results) as reconcile, \
                mock.patch.object(triage.sys, "argv", ["github_triage.py"]), \
                mock.patch.dict(triage.os.environ, {}, clear=True), \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors), \
                self.assertRaisesRegex(RuntimeError, "Triage incomplete for #7, #9"):
            triage.main()
        self.assertEqual(reconcile.call_args_list, [mock.call(api, n) for n in range(7, 11)])
        self.assertIn("#8:", output.getvalue())
        self.assertIn("#10:", output.getvalue())
        self.assertIn("#7: changed during reconciliation", errors.getvalue())
        self.assertIn("#9: read failed", errors.getvalue())

    def test_latest_state_wins_independent_of_event_delivery_order(self):
        value = item(["bug", "takeover", "takeover:in-progress", "takeover:ready"])
        history = [event(12, "labeled", "takeover:ready"), event(3, "labeled", "takeover:in-progress")]
        self.assertEqual(triage.plan(value, history),
                         {"add": [], "remove": ["takeover:in-progress"], "assign": False})

    def test_removing_latest_status_does_not_restore_an_older_assignment(self):
        history = [event(1, "labeled", "takeover:ready"), event(2, "labeled", "takeover:blocked"),
                   event(3, "unlabeled", "takeover:blocked")]
        self.assertEqual(triage.plan(item(["takeover", "takeover:ready"]), reversed(history)),
                         {"add": [], "remove": ["takeover:ready"], "assign": False})
        history.append(event(4, "labeled", "takeover:ready"))
        self.assertEqual(triage.plan(item(["takeover", "takeover:ready"]), history)["remove"], [])

    def test_removing_superseded_status_preserves_current_assignment(self):
        history = [event(1, "labeled", "takeover:ready"), event(2, "labeled", "takeover:blocked"),
                   event(3, "unlabeled", "takeover:ready")]
        self.assertEqual(triage.plan(item(["takeover", "takeover:blocked"]), history),
                         {"add": [], "remove": [], "assign": False})

    def test_status_cleared_before_bot_queues_pr_retains_only_the_queue(self):
        status = "takeover:needs-dwayne"
        history = [event(1, "unlabeled", "takeover"), event(2, "labeled", status),
                   event(4, "unlabeled", status)]
        api = MemoryAPI(item(["bug"]), reversed(history))
        self.assertEqual(triage.reconcile(api, 7), {"add": ["takeover"], "remove": [], "assign": False})
        self.assertEqual(triage.reconcile(api, 7), {"add": [], "remove": [], "assign": False})
        for cancellation in (3, 5):
            with self.subTest(cancellation=cancellation):
                cancelled = history + [event(cancellation, "unlabeled", "takeover")]
                self.assertEqual(triage.plan(item(["bug"]), reversed(cancelled)),
                                 {"add": [], "remove": [], "assign": False})

    def test_a_state_joins_the_takeover_queue(self):
        result = triage.plan(item(["takeover:blocked"]), [event(4, "labeled", "takeover:blocked")])
        self.assertEqual(result["add"], ["takeover"])
        self.assertEqual(result["remove"], [])

    def test_removing_umbrella_clears_all_states(self):
        history = [event(1, "labeled", "takeover:ready"), event(8, "unlabeled", "takeover")]
        result = triage.plan(item(["bug", "takeover:ready"]), history)
        self.assertEqual(result, {"add": [], "remove": ["takeover:ready"], "assign": False})

    def test_bot_umbrella_does_not_override_cancellation_or_later_human_requeue(self):
        for bot_id in (2, 4):
            with self.subTest(bot_id=bot_id):
                status = "takeover:needs-dwayne"
                history = [event(1, "labeled", status),
                           dict(event(bot_id, "labeled", "takeover"), actor={"login": "github-actions[bot]"}),
                           event(3, "unlabeled", "takeover")]
                value = item(["bug", "takeover", status])
                api = MemoryAPI(value, reversed(history))
                triage.reconcile(api, 7)
                self.assertEqual(api.item["labels"], [{"name": "bug"}])
                self.assertFalse(api.item["assignees"])
                history.append(event(5, "labeled", "takeover"))
                self.assertEqual(triage.plan(value, reversed(history)),
                                 {"add": [], "remove": [status], "assign": False})
                history.append(event(6, "labeled", status))
                self.assertEqual(triage.plan(value, history),
                                 {"add": [], "remove": [], "assign": True})

    def test_umbrella_cleanup_racing_a_maintainer_requeue_restores_only_the_queue(self):
        bot = {"login": "github-actions[bot]"}

        class DuringDeleteAPI(MemoryAPI):
            def request(self, method, path, payload=None):
                if method == "DELETE" and path.endswith("/takeover"):
                    self.events.extend([event(4, "labeled", "takeover"),
                                        dict(event(5, "unlabeled", "takeover"), actor=bot)])
                return super().request(method, path, payload)

        api = DuringDeleteAPI(item(["takeover", "takeover:ready"]),
                              [event(1, "labeled", "takeover:ready"),
                               dict(event(2, "labeled", "takeover"), actor=bot),
                               event(3, "unlabeled", "takeover")])
        triage.reconcile(api, 7)
        self.assertEqual(api.item["labels"], [{"name": "takeover"}])

    def test_requeued_takeover_forgets_previous_status_until_a_new_status_arrives(self):
        value = item(["takeover", "takeover:ready"])
        history = [event(1, "labeled", "takeover:ready"), event(2, "unlabeled", "takeover"),
                   event(3, "labeled", "takeover")]
        self.assertEqual(triage.plan(value, history),
                         {"add": [], "remove": ["takeover:ready"], "assign": False})
        history.append(event(4, "labeled", "takeover:ready"))
        self.assertEqual(triage.plan(value, reversed(history)),
                         {"add": [], "remove": [], "assign": False})

    def test_newer_state_restarts_after_cancellation(self):
        history = [event(8, "unlabeled", "takeover"), event(9, "labeled", "takeover:in-progress")]
        result = triage.plan(item(["takeover:in-progress"]), history)
        self.assertEqual(result["add"], ["takeover"])
        self.assertEqual(result["remove"], [])

    def test_queue_does_not_claim_work_started(self):
        self.assertEqual(triage.plan(item(["takeover"]), []),
                         {"add": [], "remove": [], "assign": False})

    def test_takeover_ready_does_not_approve_or_merge(self):
        api = MemoryAPI(item(["takeover", "takeover:ready"]), [event(1, "labeled", "takeover:ready")])
        triage.reconcile(api, 7)
        self.assertTrue(all(method == "GET" for method, _, _ in api.calls))

    def test_needs_dwayne_routes_issues_and_prs(self):
        for pr in (False, True):
            with self.subTest(pr=pr):
                api = MemoryAPI(item(["needs-dwayne", "help wanted"], pr=pr, assignees=["Contributor"]))
                triage.reconcile(api, 7)
                self.assertEqual({value["login"] for value in api.item["assignees"]},
                                 {"Contributor", "Dwayne1337"})

    def test_takeover_decision_routes_without_general_label(self):
        value = item(["takeover", "takeover:needs-dwayne"])
        result = triage.plan(value, [event(1, "labeled", "takeover:needs-dwayne")])
        self.assertTrue(result["assign"])
        self.assertEqual(result["add"], [])

    def test_existing_dwayne_assignment_is_idempotent(self):
        result = triage.plan(item(["needs-dwayne"], assignees=["dwayne1337"]), [])
        self.assertFalse(result["assign"])

    def test_unrelated_labels_and_assignees_survive_transition(self):
        api = MemoryAPI(item(["documentation", "takeover", "takeover:blocked", "takeover:needs-dwayne"],
                             assignees=["OriginalAuthor"]),
                        [event(4, "labeled", "takeover:blocked"),
                         event(5, "labeled", "takeover:needs-dwayne")])
        triage.reconcile(api, 7)
        self.assertEqual({value["name"] for value in api.item["labels"]},
                         {"documentation", "takeover", "takeover:needs-dwayne"})
        self.assertEqual({value["login"] for value in api.item["assignees"]},
                         {"OriginalAuthor", "Dwayne1337"})

    def test_state_on_issue_is_removed_without_claiming_takeover(self):
        result = triage.plan(item(["takeover", "takeover:needs-dwayne", "needs-dwayne"], pr=False), [])
        self.assertEqual(result["remove"], ["takeover", "takeover:needs-dwayne"])
        self.assertTrue(result["assign"])

    def test_closed_items_are_untouched(self):
        result = triage.plan(item(["takeover:blocked", "needs-dwayne"], state="closed"), [])
        self.assertEqual(result, {"add": [], "remove": [], "assign": False})

    def test_missing_history_does_not_guess_between_conflicting_states(self):
        with self.assertRaises(ValueError):
            triage.plan(item(["takeover:ready", "takeover:blocked"]), [])

    def test_concurrent_size_and_vouch_labels_do_not_disrupt_triage(self):
        class ConcurrentLabels(MemoryAPI):
            def request(self, method, path, payload=None):
                if method == "GET" and self.reads == 1:
                    self.item["labels"].extend([{"name": "size:S"}, {"name": "vouch:trusted"}])
                return super().request(method, path, payload)

        api = ConcurrentLabels(item(["needs-dwayne"]))
        self.assertTrue(triage.reconcile(api, 7)["assign"])
        self.assertEqual(api.item["labels"], item(["needs-dwayne", "size:S", "vouch:trusted"])["labels"])

    def test_concurrent_human_edit_prevents_writes(self):
        api = MemoryAPI(item(["needs-dwayne"]))
        api.race = True
        with self.assertRaisesRegex(RuntimeError, "changed"):
            triage.reconcile(api, 7)
        self.assertTrue(all(method == "GET" for method, _, _ in api.calls))

    def test_readded_status_with_unchanged_labels_prevents_stale_delete(self):
        class ReaddedStatusAPI(MemoryAPI):
            def request(self, method, path, payload=None):
                if method == "GET" and self.reads == 1:
                    self.events.extend([event(3, "unlabeled", "takeover:blocked"),
                                        event(4, "labeled", "takeover:blocked")])
                return super().request(method, path, payload)

        api = ReaddedStatusAPI(item(["takeover", "takeover:blocked", "takeover:ready"]),
                               [event(1, "labeled", "takeover:blocked"), event(2, "labeled", "takeover:ready")])
        with self.assertRaisesRegex(RuntimeError, "changed"):
            triage.reconcile(api, 7)
        self.assertTrue(all(method == "GET" for method, _, _ in api.calls))
        self.assertEqual(triage.plan(api.item, api.events)["remove"], ["takeover:ready"])

    def test_no_route_label_means_no_assignment(self):
        self.assertFalse(triage.plan(item(["bug"], assignees=["Contributor"]), [])["assign"])

    def test_reapplied_status_between_final_read_and_delete_is_restored(self):
        class DuringDeleteAPI(MemoryAPI):
            def request(self, method, path, payload=None):
                if method == "DELETE" and path.endswith("blocked"):
                    self.events.extend([event(3, "unlabeled", "takeover:blocked"),
                                        event(4, "labeled", "takeover:blocked"),
                                        dict(event(5, "unlabeled", "takeover:blocked"),
                                             actor={"login": "github-actions[bot]"})])
                return super().request(method, path, payload)

        api = DuringDeleteAPI(item(["bug", "takeover", "takeover:blocked", "takeover:needs-dwayne"]),
                              [event(1, "labeled", "takeover:blocked"), event(2, "labeled", "takeover:needs-dwayne")])
        triage.reconcile(api, 7)
        self.assertEqual({label["name"] for label in api.item["labels"]}, {"bug", "takeover", "takeover:blocked"})
        self.assertEqual(api.item["assignees"], [])

    def test_delayed_bot_removal_can_recover_but_never_overrides_newer_decisions(self):
        history = [event(1, "labeled", "takeover:ready"), event(2, "labeled", "takeover:blocked"),
                   dict(event(3, "unlabeled", "takeover:blocked"), actor={"login": "github-actions[bot]"})]
        api = MemoryAPI(item(["takeover"]), history)
        triage.reconcile(api, 7)
        self.assertEqual({label["name"] for label in api.item["labels"]}, {"takeover", "takeover:blocked"})
        for later in (event(4, "unlabeled", "takeover"), event(4, "unlabeled", "takeover:blocked"),
                      event(4, "labeled", "takeover:ready")):
            with self.subTest(later=later):
                remove = [] if later["event"] == "labeled" else ["takeover:ready"]
                self.assertEqual(triage.plan(item(["takeover", "takeover:ready"]), history + [later]),
                                 {"add": [], "remove": remove, "assign": False})

    def test_human_status_during_recovery_post_outranks_restored_label(self):
        bot = {"login": "github-actions[bot]"}

        class DuringRecoveryAPI(MemoryAPI):
            def request(self, method, path, payload=None):
                if method == "POST" and path.endswith("/labels"):
                    self.item["labels"].append({"name": "takeover:ready"})
                    self.events.extend([event(3, "labeled", "takeover:ready"),
                                        dict(event(4, "labeled", "takeover:blocked"), actor=bot)])
                return super().request(method, path, payload)

        api = DuringRecoveryAPI(item(["takeover"]), [event(1, "labeled", "takeover:blocked"),
                                dict(event(2, "unlabeled", "takeover:blocked"), actor=bot)])
        self.assertEqual(triage.reconcile(api, 7),
                         {"add": ["takeover:blocked"], "remove": ["takeover:blocked"], "assign": False})
        self.assertEqual(api.item["labels"], [{"name": "takeover"}, {"name": "takeover:ready"}])

    def test_reopen_routes_using_live_labels_without_an_event_label(self):
        workflow = (triage.ROOT / ".github/workflows/triage.yml").read_text(encoding="utf-8")
        self.assertIn("types: [labeled, unlabeled, reopened]", workflow)
        self.assertIn("github.event.action == 'reopened'", workflow)
        self.assertIsNone(triage.event_targets("schedule", {}))
        for trigger in ("issues", "workflow_run"):
            pr = trigger == "workflow_run"
            payload = {"action": "reopened", "issue": {"number": 7, "labels": []}}
            label = "takeover:needs-dwayne" if pr else "needs-dwayne"
            api = MemoryAPI(item([label], pr=pr), [event(1, "labeled", label)])
            if pr:
                payload = {"repository": {"id": 1}, "workflow_run": {
                    "path": ".github/workflows/pr-metadata-event.yml", "event": "pull_request",
                    "repository": {"id": 1}, "head_repository": {"id": 2}, "head_branch": "fix",
                    "head_sha": "a" * 40, "pull_requests": []}}
                pages = api.pages
                pull = dict(api.item, head={"ref": "fix", "sha": "a" * 40, "repo": {"id": 2}})
                api.pages = lambda path: [pull] if path == "/pulls?state=open" else pages(path)
            for target in triage.event_targets(trigger, payload, api=api):
                triage.reconcile(api, target)
            self.assertEqual(api.item["assignees"], [{"login": "Dwayne1337"}])
            self.assertEqual("takeover" in {entry["name"] for entry in api.item["labels"]}, pr)

    def test_notification_waits_for_interrupted_cleanup_before_deciding_on_requeue(self):
        bot = {"login": "github-actions[bot]"}
        api = MemoryAPI(item(["bug", "takeover"]), [
            dict(event(1, "labeled", "takeover"), actor=bot),
            event(2, "unlabeled", "takeover"), event(3, "labeled", "takeover"),
        ])
        # The requeue already looks correct, but an older DELETE is in flight.
        self.assertFalse(any(triage.plan(api.item, api.events).values()))
        with tempfile.TemporaryDirectory() as folder:
            payload = Path(folder) / "event"
            payload.write_text("{}")
            output = Path(folder) / "output"
            env = {"GITHUB_EVENT_PATH": str(payload), "GITHUB_EVENT_NAME": "workflow_run",
                   "GITHUB_OUTPUT": str(output)}
            with mock.patch.dict(triage.os.environ, env, clear=True), \
                    mock.patch.object(triage, "GitHub", return_value=api), \
                    mock.patch.object(triage, "event_targets", side_effect=[[], [7]]) as select:
                with mock.patch.object(triage.sys, "argv", ["triage", "--plan"]):
                    triage.main()  # superseded notification
                    triage.main()  # live requeue
                self.assertEqual(output.read_text().splitlines(), ["numbers=[]", "numbers=[7]"])
                self.assertFalse(api.calls)
                # The older job stops immediately after its DELETE. Only the
                # pending writer gets a chance to see the removal and repair it.
                api.request("DELETE", "/issues/7/labels/takeover")
                api.events.append(dict(event(4, "unlabeled", "takeover"), actor=bot))
                with mock.patch.object(triage.sys, "argv", ["triage", "--item", "7"]), \
                        contextlib.redirect_stdout(io.StringIO()):
                    triage.main()
                    self.assertEqual(select.call_count, 2)
                self.assertEqual(api.item["labels"], [{"name": "bug"}, {"name": "takeover"}])

    def test_shared_head_read_and_history_failures_do_not_block_other_prs(self):
        head = {"ref": "topic", "sha": "a" * 40, "repo": {"id": 2}}
        run = {"path": ".github/workflows/pr-metadata-event.yml", "event": "pull_request",
               "repository": {"id": 1}, "head_repository": head["repo"],
               "head_branch": head["ref"], "head_sha": head["sha"]}
        pulls = [dict(item([]), number=n, head=head) for n in range(7, 12)]
        api = mock.Mock(spec=triage.GitHub)
        healthy = MemoryAPI(dict(item(["takeover:ready"]), number=8), [event(1, "labeled", "takeover:ready")])

        def request(method, path, payload=None):
            if path.startswith("/issues/8"):
                return healthy.request(method, path, payload)
            self.assertEqual(method, "GET")
            if path == "/issues/7":
                raise RuntimeError("item read failed")
            if path == "/issues/9":
                return item(["takeover:ready", "takeover:blocked"])
            return item(["bug"])

        def pages(path):
            if path == "/pulls?state=open":
                yield from pulls
                raise RuntimeError("private API response from next page")
            if path == "/issues/8/events":
                yield from healthy.pages(path)
            if path == "/issues/10/events":
                raise OSError("history read failed")

        api.request.side_effect = request
        api.pages.side_effect = pages
        with tempfile.TemporaryDirectory() as folder:
            payload = Path(folder) / "event"
            payload.write_text(json.dumps({"repository": {"id": 1}, "workflow_run": run}))
            output = Path(folder) / "output"
            env = {"GITHUB_EVENT_PATH": str(payload), "GITHUB_EVENT_NAME": "workflow_run",
                   "GITHUB_OUTPUT": str(output)}
            with mock.patch.dict(triage.os.environ, env, clear=True), \
                    mock.patch.object(triage, "GitHub", return_value=api), \
                    mock.patch.object(triage.sys, "argv", ["triage", "--plan"]), \
                    contextlib.redirect_stderr(io.StringIO()) as errors:
                triage.main()
            self.assertEqual(output.read_text().splitlines(),
                             ["numbers=[7, 8, 9, 10, 11]", "incomplete=true"])
            self.assertNotIn("private API response", errors.getvalue())
            api.request.assert_not_called()
        for target, error in ((7, RuntimeError), (9, ValueError), (10, OSError)):
            with self.subTest(target=target), self.assertRaises(error):
                triage.reconcile(api, target)
        self.assertFalse(any(triage.reconcile(api, 11).values()))
        self.assertEqual(triage.reconcile(api, 8)["add"], ["takeover"])
        self.assertIn(("POST", "/issues/8/labels", {"labels": ["takeover"]}), healthy.calls)
        workflow = (triage.ROOT / ".github/workflows/triage.yml").read_text()
        writer = workflow.split("\n  triage:\n")[1]
        self.assertIn("fail-fast: false", writer)
        self.assertIn("needs: [catalog, select]", writer)
        self.assertIn("uses: ./.github/workflows/triage-item.yml", writer)
        self.assertIn("number: ${{ matrix.number }}", writer)

    def test_only_the_shared_writer_can_reconcile_a_selected_item(self):
        workflows = triage.ROOT / ".github/workflows"
        caller = (workflows / "triage.yml").read_text()
        called = (workflows / "triage-item.yml").read_text()
        self.assertIn("      - .github/workflows/triage-item.yml\n", caller)
        self.assertNotIn("github_triage.py --item", caller)
        self.assertIn("  workflow_call:\n    inputs:\n      number:\n        required: true\n"
                      "        type: number\n", called)
        job = called.split("\n  reconcile:\n", 1)[1]
        self.assertIn("    concurrency:\n      group: cinlum-maintainer-triage\n"
                      "      cancel-in-progress: false\n      queue: max\n", job.split("    steps:")[0])
        self.assertIn("ref: ${{ github.workflow_sha }}", job)
        self.assertIn('ITEM_NUMBER: ${{ inputs.number }}\n'
                      '        run: python3 scripts/github_triage.py --item "$ITEM_NUMBER"', job)

    def test_irrelevant_and_unsupported_events_cannot_select_a_target(self):
        payload = {"action": "labeled", "label": {"name": "bug"}, "issue": {"number": 7}}
        self.assertEqual(triage.event_targets("issues", payload), [])
        with self.assertRaises(ValueError):
            triage.event_targets("issue_comment", {"comment": {"body": "/merge"}})

    def test_events_accept_only_positive_numbers(self):
        for invalid in ("--help", "../7", "1; touch /tmp/unwanted", "0", -1, True, None):
            with self.subTest(value=invalid), self.assertRaises(ValueError):
                triage.number(invalid)
        self.assertEqual(triage.number("17"), 17)

    def test_target_comes_from_item_not_untrusted_title(self):
        payload = {"action": "labeled", "label": {"name": "needs-dwayne"},
                   "issue": {"number": 7, "title": "$(ignored)"}}
        self.assertEqual(triage.event_targets("issues", payload), [7])

    def test_catalog_is_complete_and_valid(self):
        labels = triage.parse_catalog((triage.ROOT / ".github/labels.json").read_text())
        self.assertTrue(triage.STATES.issubset({entry["name"] for entry in labels}))
        self.assertEqual(len(labels), len({entry["name"].casefold() for entry in labels}))

    @staticmethod
    def catalog_response(entries):
        raw = json.dumps(entries).encode()
        return {"type": "file", "encoding": "base64", "size": len(raw),
                "content": base64.encodebytes(raw).decode()}

    def test_catalog_rerun_uses_current_default_branch_data_with_pinned_helper(self):
        labels = triage.parse_catalog((triage.ROOT / ".github/labels.json").read_text())
        updated = dict(labels[0], color="abcdef", description="Updated on main")
        current = [updated, *labels[1:]]
        api = mock.Mock(spec=triage.GitHub)
        api.request.return_value = self.catalog_response(current)
        api.pages.side_effect = [labels, current]
        with mock.patch.object(triage, "GitHub", return_value=api), \
                mock.patch.object(triage.sys, "argv", ["github_triage.py", "--sync-labels"]), \
                contextlib.redirect_stdout(io.StringIO()):
            triage.main()
            triage.main()  # A delayed rerun must leave the newer definitions alone.
        read = mock.call("GET", "/contents/.github/labels.json")
        update = mock.call("PATCH", "/labels/" + triage.quote(updated["name"], safe=""),
                           {"new_name": updated["name"], "color": "abcdef", "description": "Updated on main"})
        self.assertEqual(api.request.call_args_list, [read, update, read])

    def test_sync_validates_the_entire_catalog_before_any_api_write(self):
        labels = triage.parse_catalog((triage.ROOT / ".github/labels.json").read_text())
        api = mock.Mock(spec=triage.GitHub)
        api.pages.return_value = []
        with mock.patch.object(triage, "GitHub", return_value=api), \
                mock.patch.object(triage.sys, "argv", ["github_triage.py", "--sync-labels"]), \
                contextlib.redirect_stdout(io.StringIO()):
            valid = self.catalog_response(labels)
            for response in (
                dict(valid, size=valid["size"] + 1), dict(valid, encoding="none"),
                self.catalog_response(labels + [dict(labels[0])]),
                self.catalog_response([dict(labels[0], color="not-a-color")] + labels[1:]),
                self.catalog_response([dict(labels[0], description="x" * 101)] + labels[1:]),
                self.catalog_response([entry for entry in labels if entry["name"] != "needs-dwayne"]),
            ):
                api.request.return_value = response
                with self.assertRaises(ValueError):
                    triage.main()
                api.request.assert_called_once_with("GET", "/contents/.github/labels.json")
                api.pages.assert_not_called()
                api.reset_mock()

            api.request.return_value = valid
            triage.main()
            self.assertEqual(api.request.call_args_list, [mock.call("GET", "/contents/.github/labels.json")] +
                             [mock.call("POST", "/labels", entry) for entry in labels])

    def test_repository_cannot_inject_an_api_host_or_path(self):
        for repository in ("https://attacker.invalid/repo", "owner/repo/../../user", "-H X:y", "o/r?x=1"):
            with self.subTest(repository=repository), self.assertRaises(ValueError):
                triage.GitHub(repository)


if __name__ == "__main__":
    unittest.main()
