"""Exercise a continuous volume drag on an isolated X11 display with xdotool."""
from contextlib import ExitStack
from pathlib import Path
import subprocess
import sys
import tempfile

from watch_party_two_clients import Client, ready, start_media_server


def mouse(*args):
    subprocess.run(['xdotool', *map(str, args)], check=True)


def main(binary):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        server = start_media_server(root)
        stack.callback(server.server_close)
        stack.callback(server.shutdown)
        client = Client(binary, root, 'volume')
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
        state = client.wait(lambda s: s['playback']['volume_bounds'], 'volume track')
        x, y, width, height = state['playback']['volume_bounds']
        window = subprocess.check_output(
            ['xdotool', 'search', '--onlyvisible', '--name', 'Cinlum'], text=True
        ).splitlines()[-1]
        print('Volume bounds', x, y, width, height, flush=True)

        def move(fraction, offset=0):
            mouse('mousemove', '--window', window, round(x + width * fraction),
                  round(y + height / 2 + offset))

        def check(fraction, dragging):
            def matches(state):
                v = state['playback']
                return (v['volume_dragging'] == dragging and v['is_playing']
                        and abs(v['volume'] - fraction) < .02
                        and abs(v['mpv_volume'] - fraction * 100) < 2
                        and v['mpv_muted'] == (fraction == 0))

            state = client.wait(matches, f'volume {fraction}, dragging {dragging}', timeout=4)
            print('Dragging', dragging, 'mpv volume', state['playback']['mpv_volume'], flush=True)

        move(.25)
        mouse('mousedown', 1)
        try:
            check(.25, True)
            for fraction, offset in [(.75, 0), (.5, -50), (-.2, 0), (1.3, 0), (.4, 0)]:
                move(fraction, offset)
                check(max(0, min(1, fraction)), True)
            for i in range(41):
                move(i / 50)
            move(.6, -60)
        finally:
            mouse('mouseup', 1)
        check(.6, False)
        move(.2)
        check(.6, False)
        mouse('click', 1)
        check(.2, False)


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve())
