"""Passive cleanup fixtures. No client, relay or media server is started."""

import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import unittest
from unittest import mock

SPEC = importlib.util.spec_from_file_location("party", Path(__file__).with_name("watch_party_two_clients.py"))
party = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(party)


class WatchPartyCleanupTests(unittest.TestCase):
    def client(self, name):
        client = party.Client.__new__(party.Client)
        client.root = Path(name)
        client.command = mock.Mock()
        client.log = io.StringIO()
        client.process = mock.Mock()
        client.process.poll.return_value = None
        return client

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
