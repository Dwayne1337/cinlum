"""Run against a cinlum-desktop debug-bridge build with ffmpeg and libmpv."""
from contextlib import ExitStack
from pathlib import Path
import sys
import tempfile

from watch_party_two_clients import Client, ready, start_media_server


def main(binary):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        server = start_media_server(root)
        stack.callback(server.server_close)
        stack.callback(server.shutdown)
        client = Client(binary, root, 'timeline')
        stack.callback(client.close)
        client.command('ping')
        client.command('fixture_server', server=dict(
            id='party-fixture', name='Party Fixture', server_type='Plex',
            base_url=f'http://127.0.0.1:{server.server_port}',
            alternate_urls=[], access_token='fixture', user_id=None,
            machine_id='party-fixture', is_owned=True, is_online=True,
            profile_id='default'))
        client.wait(lambda s: s['server_count'] == 1, 'fixture server')
        client.command('play', server_id='party-fixture', item_id='one')
        client.wait(ready, 'decoded video')
        client.command('player_controls')
        state = client.wait(lambda s: s['playback']['timeline_bounds'], 'timeline')
        x, y, width, height = state['playback']['timeline_bounds']
        y += height / 2

        # A window exit can leave the timeline as the last mouse position.
        # Let the real inactivity timer fire without sending a hover-out event.
        client.command('move', x=x + width / 2, y=y)
        client.wait(lambda s: s['playback']['seek_preview_ms'] is not None, 'seek preview', timeout=2)
        hidden = client.wait(lambda s: not s['playback']['show_controls'], 'idle controls', timeout=8)
        assert hidden['playback']['seek_preview_ms'] is None, 'seek preview outlived controls'
        client.command('player_controls')
        shown = client.wait(lambda s: s['playback']['show_controls'], 'restored controls')
        assert shown['playback']['seek_preview_ms'] is None, 'stale preview returned with controls'

        def check_seek(fraction):
            target = 180_000 * fraction

            def reached(state):
                video = state['playback']
                position = video['confirmed_position_ms']
                return (video['is_playing'] and position is not None
                        and abs(position - target) < 3000)

            state = client.wait(reached, f'seek to {target} ms', timeout=5)
            print('Confirmed playback at', state['playback']['confirmed_position_ms'], 'ms')

        for fraction in (.75, .25):
            client.command('click', x=x + width * fraction, y=y)
            check_seek(fraction)
        client.command('drag', from_x=x + width / 4, from_y=y,
                       to_x=x + width / 2, to_y=y - height * 2)
        check_seek(.5)


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve())
