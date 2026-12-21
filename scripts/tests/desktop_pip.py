#!/usr/bin/env python3
"""Exercise desktop PiP through cinlumctl against a synthetic video fixture."""

from contextlib import ExitStack
from pathlib import Path
import subprocess
import sys
import tempfile

from watch_party_two_clients import Client, ready, start_media_server


def cli(binary, debug_dir, *args):
    result = subprocess.run(
        [str(binary), "--dir", str(debug_dir), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout


def main(binary, cli_binary):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        server = start_media_server(root)
        stack.callback(server.server_close)
        stack.callback(server.shutdown)
        client = Client(binary, root, "pip")
        stack.callback(client.close)

        cli(cli_binary, client.debug, "ping")
        client.command("fixture_server", server=dict(
            id="party-fixture", name="Party Fixture", server_type="Plex",
            base_url=f"http://127.0.0.1:{server.server_port}",
            alternate_urls=[], access_token="fixture", user_id=None,
            machine_id="party-fixture", is_owned=True, is_online=True,
            profile_id="default"))
        client.wait(lambda state: state["server_count"] == 1, "fixture server")
        client.command("play", server_id="party-fixture", item_id="one")

        def check_playback(pip, previous):
            def advanced(state):
                if state["has_pip"] != pip or not ready(state):
                    return False
                video = state["playback"]
                position = video["confirmed_position_ms"]
                return (video["renderer"] == previous["renderer"]
                        and position is not None
                        and position >= previous["confirmed_position_ms"] + 500)

            return client.wait(advanced, f"playback advancing with PiP={pip}")["playback"]

        before = client.wait(lambda s: ready(s) and s["playback"]["confirmed_position_ms"] is not None,
                             "initial playback position")
        assert not before["has_pip"], before
        cli(cli_binary, client.debug, "player", "pip")
        opened = check_playback(True, before["playback"])

        cli(cli_binary, client.debug, "player", "pip")
        check_playback(False, opened)
        print("PASS PiP opened and restored through cinlumctl")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: desktop_pip.py CINLUM_BINARY CINLUMCTL_BINARY")
    main(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
