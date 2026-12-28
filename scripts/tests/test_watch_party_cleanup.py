"""Isolated watch party fixtures. No real player or relay is started."""

import contextlib
import importlib.util
import io
import http.client
import tempfile
from pathlib import Path
import subprocess
import threading
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location("party", Path(__file__).with_name("watch_party_two_clients.py"))
party = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(party)


class WatchPartyTests(unittest.TestCase):
    def test_media_byte_ranges(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(subprocess, "run"):
            root = Path(directory)
            (root / "clip.mp4").write_bytes(b"0123456789")
            server = party.start_media_server(root)
            try:
                for header, status, content_range, expected in [
                    (None, 200, None, b"0123456789"),
                    ("2-4", 206, "bytes 2-4/10", b"234"),
                    ("7-", 206, "bytes 7-9/10", b"789"),
                    ("8-15", 206, "bytes 8-9/10", b"89"),
                    ("-3", 206, "bytes 7-9/10", b"789"),
                    ("-20", 206, "bytes 0-9/10", b"0123456789"),
                    ("-0", 416, "bytes */10", b""),
                    ("10-", 416, "bytes */10", b""),
                    ("8-5", 416, "bytes */10", b""),
                ]:
                    with self.subTest(header=header):
                        conn = http.client.HTTPConnection(*server.server_address, timeout=5)
                        try:
                            headers = {"Range": f"bytes={header}"} if header else {}
                            conn.request("GET", "/clip.mp4", headers=headers)
                            response = conn.getresponse()
                            self.assertEqual(response.status, status)
                            self.assertEqual(response.getheader("Content-Range"), content_range)
                            self.assertEqual(response.read(), expected)
                        finally:
                            conn.close()
            finally:
                server.shutdown()
                server.server_close()

    def client(self, name):
        client = party.Client.__new__(party.Client)
        client.root = Path(name)
        client.command = mock.Mock()
        client.log = io.StringIO()
        client.process = mock.Mock()
        client.process.poll.return_value = None
        return client

    @staticmethod
    def playback(position, playing=True, item="one"):
        return {"app": {"playback": {"item_id": item, "has_frame": True, "is_buffering": False,
                                     "error": None, "position_ms": position, "is_playing": playing, "speed": 1.25,
                                     "confirmed_position_ms": position},
                        "watch_together": {"phase": "playing" if playing else "paused",
                                           "position_ms": position}}}

    def test_wait_limits_each_request_and_rejects_late_match(self):
        guest = self.client("guest")
        now = 0

        def advance(seconds):
            nonlocal now
            now += seconds

        def command(action, timeout):
            advance(.5)
            return self.playback(1000, playing=now > 1)

        guest.command.side_effect = command
        with mock.patch.object(party.time, "monotonic", side_effect=lambda: now), \
                mock.patch.object(party.time, "sleep", side_effect=advance), \
                self.assertRaisesRegex(AssertionError, "late response"):
            guest.wait(lambda s: s["playback"]["is_playing"], "late response", timeout=1)
        self.assertEqual(guest.command.call_args_list,
                         [mock.call("state", timeout=1), mock.call("state", timeout=.35)])
        guest.state()
        guest.command.assert_called_with("state", timeout=15)

    def seek_state(self, observed, relayed, *, playing=False, rate=1.0, displayed=19400):
        state = self.playback(displayed, playing)
        state["app"]["playback"]["confirmed_position_ms"] = observed
        state["app"]["watch_together"].update(position_ms=relayed, playback_rate=rate)
        return state

    def test_late_join_waits_for_meaningful_seek_from_paused_position(self):
        host, guest = self.client("host"), self.client("guest")
        states = iter([
            self.seek_state(None, 9400, displayed=9400),
            self.seek_state(9400, 9400, displayed=14000),  # The display is ahead even at pause.
            self.seek_state(None, 19400),
            self.seek_state(9400, 19400),
            self.seek_state(19400, 9400),
            self.seek_state(9600, 9600),
            self.seek_state(19400, 19400, playing=True),
            self.seek_state(19400, 17500),
            self.seek_state(19400, 19300),
            self.seek_state(19400, 19300),
            self.seek_state(19400, 9400, rate=1.25),
            self.seek_state(None, 19300, rate=1.25),
            self.seek_state(19400, 19300, rate=1.25),
        ])
        actions = []
        reads = 0

        def command(action, **args):
            nonlocal reads
            if action != "state":
                actions.append((reads, args["name"]))
                return
            reads += 1
            return next(states)

        host.command.side_effect = command
        guest.command.side_effect = lambda action, **args: actions.append((reads, action))
        with mock.patch.object(party.time, "sleep"):
            party.join_paused_host(host, guest, "room")
        self.assertEqual(actions, [(0, "play_pause"), (2, "seek_forward"), (9, "speed_up"), (13, "wt_join")])
        guest.command.assert_called_once_with("wt_join", code="room")

    def test_optimistic_seek_never_joins_without_player_and_relay_confirmation(self):
        for observed, relayed in ((None, 19400), (9400, 19400), (19400, None), (19400, 9400),
                                  (19400, 17500), (16400, 16500), (16500, 16400)):
            with self.subTest(observed=observed, relayed=relayed):
                host, guest = self.client("host"), self.client("guest")
                before = self.seek_state(9400, 9400, displayed=9400)
                pending = self.seek_state(observed, relayed, rate=1.25)
                host.command.side_effect = [None, before, None] + [pending] * 25
                with mock.patch.object(party.time, "monotonic", side_effect=range(200)), \
                        mock.patch.object(party.time, "sleep"), self.assertRaisesRegex(AssertionError, "forward seek"):
                    party.join_paused_host(host, guest, "room")
                guest.command.assert_not_called()

    def test_failed_seek_never_joins_guest(self):
        host, guest = self.client("host"), self.client("guest")
        host.command.return_value = self.playback(13000, playing=False)
        with mock.patch.object(party.time, "monotonic", side_effect=range(200)), \
                mock.patch.object(party.time, "sleep"), self.assertRaisesRegex(AssertionError, "forward seek"):
            party.join_paused_host(host, guest, "room")
        guest.command.assert_not_called()

    def test_guest_seek_requires_confirmed_baseline_and_more_than_seven_seconds(self):
        host, guest = self.client("host"), self.client("guest")
        guest.command.side_effect = [
            self.seek_state(None, 9400, displayed=8000),
            self.seek_state(9400, 9400, displayed=8000),
            self.seek_state(None, 19400),
            self.seek_state(9400, 19400),
            self.seek_state(16400, 19400),
            self.seek_state(16401, 19400),
        ]
        reads = []
        host.command.side_effect = lambda *a, **kw: reads.append(guest.command.call_count)
        with mock.patch.object(party.time, "sleep"):
            party.verify_guest_seek(host, guest)
        host.command.assert_called_once_with("player_action", name="seek_forward")
        self.assertEqual(reads, [2])
        self.assertEqual(guest.command.call_count, 6)

    def test_resume_requires_both_counters_to_advance_and_converge(self):
        host, guest = self.client("host"), self.client("guest")
        host.command.side_effect = [self.playback(p) for p in (1000, 1000, 1200, 1000, 3000, 3050)]
        guest.command.side_effect = [self.playback(p) for p in (1100, 1100, 1100, 1300, 1500, 2900)]
        with mock.patch.object(party.time, "monotonic", return_value=10.0), \
                mock.patch.object(party.time, "sleep") as sleep:
            party.wait_for_resume(host, guest)
        self.assertEqual((host.command.call_count, guest.command.call_count), (6, 6))
        self.assertEqual(sleep.call_count, 4)

    def test_playing_join_retries_when_sampling_delay_masks_drift(self):
        host, guest = self.client("host"), self.client("guest")
        # Both requests must be in flight before the guest advances the clock.
        together = threading.Barrier(2, timeout=2)
        now = 10.0
        samples = []

        def advance(seconds):
            nonlocal now
            now += seconds

        def host_state(action, timeout):
            position = round(now * 1250)
            together.wait()
            return self.playback(position)

        def guest_state(action, timeout):
            together.wait()
            delay, lag = next(rounds)
            advance(delay)
            position = round(now * 1250) - lag
            samples.append(position)
            return self.playback(position)

        # First pair looks aligned despite 2s of drift. The next pair
        # appears 1350ms apart even though the true lag is still 1600ms.
        rounds = iter(((1.6, 2000), (.2, 1600), (0, 1600), (0, 100)))
        host.command.side_effect = host_state
        guest.command.side_effect = guest_state
        with mock.patch.object(party.time, "monotonic", side_effect=lambda: now), \
                mock.patch.object(party.time, "sleep", side_effect=advance):
            h, g = party.wait_for_playing_join(host, guest)
        self.assertEqual(len(samples), 4)
        self.assertEqual(h["playback"]["position_ms"] - g["playback"]["position_ms"], 100)

    def test_rejoin_waits_for_both_clients_before_each_guest_toggle(self):
        host, guest = self.client("host"), self.client("guest")
        actions = []
        host.command.side_effect = [self.playback(0, playing, "two")
                                    for playing in (False, True, False, False, True, True)]
        flags = iter((True, True, True, False, False, True))

        def command(action, **args):
            if action == "state":
                return self.playback(0, next(flags), "two")
            actions.append((host.command.call_count, action, args))

        guest.command.side_effect = command
        with mock.patch.object(party.time, "monotonic", return_value=10.0), \
                mock.patch.object(party.time, "sleep"):
            party.verify_guest_controls(host, guest)
        self.assertEqual(actions, [(2, "player_action", {"name": "play_pause"}),
                                   (4, "player_action", {"name": "play_pause"})])
        self.assertEqual(host.command.call_count, 6)

    def test_unresponsive_client_is_killed_and_reaped(self):
        client = self.client("guest")
        timeout = subprocess.TimeoutExpired("guest", 5)
        client.process.wait.side_effect = [timeout, timeout, 0]
        client.close()
        self.assertEqual(client.process.mock_calls, [
            mock.call.poll(), mock.call.wait(timeout=5), mock.call.terminate(),
            mock.call.wait(timeout=5), mock.call.kill(), mock.call.wait(),
        ])
        self.assertTrue(client.log.closed)

    def test_cleanup_errors_leave_original_failure_and_finish_other_resources(self):
        host, guest, server = self.client("host"), self.client("guest"), mock.Mock()
        guest.process.wait.side_effect = subprocess.TimeoutExpired("guest", 5)
        guest.process.kill.side_effect = OSError("kill failed")
        server.shutdown.side_effect = OSError("shutdown failed")
        errors = io.StringIO()
        cause = AssertionError("playback assertion")
        with contextlib.redirect_stderr(errors), self.assertRaises(AssertionError) as caught:
            try:
                raise cause
            finally:
                party.cleanup([host, guest], server)
        self.assertIs(caught.exception, cause)
        self.assertTrue(guest.log.closed and host.log.closed)
        server.server_close.assert_called_once_with()
        self.assertIn("kill failed", errors.getvalue())
        self.assertIn("shutdown failed", errors.getvalue())

    def test_cleanup_failure_alone_fails_the_fixture(self):
        server = mock.Mock()
        server.shutdown.side_effect = OSError("shutdown failed")
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaisesRegex(RuntimeError, "cleanup"):
            party.cleanup([], server)
        server.server_close.assert_called_once_with()
