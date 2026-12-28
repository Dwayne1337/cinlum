#!/usr/bin/env python3
"""Run two real desktop clients against an OWP relay and synthetic Plex media.

Build: cargo build --locked -p cinlum-desktop --features debug-bridge
Run: python3 scripts/tests/watch_party_two_clients.py
Requires ffmpeg and native libmpv. Uses public relays by default; --relay accepts
an OWP-compatible relay URL. Leaves logs/results in a fresh directory under /tmp.
No user data or media-server credentials are read or copied.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse


class Client:
    def __init__(self, binary, root, name, *, data_dir=None, cli_binary=None):
        self.cli_binary = cli_binary or Path(binary).with_name("cinlumctl" + Path(binary).suffix)
        if not self.cli_binary.is_file():
            raise FileNotFoundError(f"Build both desktop binaries with --features debug-bridge: {self.cli_binary}")
        self.root = root / name
        self.debug = self.root / 'debug'
        self.debug.mkdir(parents=True)
        self.log = (self.root / 'app.log').open('w')
        env = os.environ.copy()
        env.update(CINLUM_DATA_DIR=str(data_dir or self.root / 'data'),
                   VELORRA_DEBUG_DIR=str(self.debug))
        try:
            self.process = subprocess.Popen([str(binary), '--background'], env=env,
                                            stdout=self.log, stderr=subprocess.STDOUT)
        except BaseException:
            self.log.close()
            raise

    def command(self, action, *, timeout=15, **args):
        if self.process.poll() is not None:
            raise RuntimeError(f'{self.root.name} exited: {self.process.returncode}')
        if action == 'player_action' and args.keys() == {'name'}:
            command = ['player', args['name']]
            payload = None
        else:
            command = [action, '-'] if args else [action]
            payload = json.dumps(args) if args else None
        result = subprocess.run(
            [str(self.cli_binary), '--dir', str(self.debug), '--compact',
             '--timeout', str(max(1, int(timeout * 1000))), *command],
            input=payload, text=True, capture_output=True, timeout=timeout + 1)
        if result.returncode:
            raise RuntimeError(f'{self.root.name}: {action}: {result.stderr.strip()}')
        return json.loads(result.stdout)

    def state(self, timeout=15):
        return self.command('state', timeout=timeout)['app']

    def wait(self, predicate, label, timeout=25):
        return wait_states((self,), predicate, label, timeout)[0]

    def close(self):
        try:
            if self.process.poll() is not None:
                return
            try:
                self.command('quit')
                self.process.wait(timeout=5)
            except (AssertionError, RuntimeError, OSError, subprocess.TimeoutExpired):
                self.process.terminate()
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait()
        finally:
            self.log.close()


def within_drift(states, elapsed):
    # Each player samples somewhere between request and response. Even
    # overlapping requests can hide up to a round of playback at this rate.
    host, guest = (state['playback'] for state in states)
    uncertainty = elapsed * 1000 * max(host['speed'], guest['speed'])
    return abs(host['position_ms'] - guest['position_ms']) + uncertainty < 1500


def wait_states(clients, predicate, label, timeout=25, *, check_drift=False):
    """Request snapshots concurrently, sharing one monotonic deadline."""
    deadline = time.monotonic() + timeout
    states = []

    def read(client):
        remaining = deadline - time.monotonic()
        return client.state(timeout=remaining) if remaining > 0 else None

    with ThreadPoolExecutor(max_workers=len(clients)) as pool:
        while (started := time.monotonic()) < deadline:
            states = [read(clients[0])] if len(clients) == 1 else list(pool.map(read, clients))
            finished = time.monotonic()
            remaining = deadline - finished
            if remaining <= 0:
                break
            elapsed = finished - started
            if len(clients) > 1 and elapsed > .25:
                continue
            if predicate(*states) and (not check_drift or within_drift(states, elapsed)):
                return states
            time.sleep(min(.15, remaining))
    names = ', '.join(client.root.name for client in clients)
    raise AssertionError(f'{names}: {label}: {json.dumps(states)}')


def join_paused_host(host, guest, code):
    def paused_and_synced(state):
        room = state.get('watch_together') or {}
        if not ready(state) or state['playback']['is_playing'] or room.get('phase') != 'paused':
            return False
        # position_ms in playback can show a requested seek before mpv observes it.
        observed = state['playback'].get('confirmed_position_ms')
        relayed = room.get('position_ms')
        return (observed is not None and relayed is not None
                and abs(observed - relayed) < 1500)

    host.command('player_action', name='play_pause')
    before = host.wait(paused_and_synced, 'confirmed host pause and relay position')
    observed_before = before['playback']['confirmed_position_ms']
    relayed_before = before['watch_together']['position_ms']

    def seek_confirmed(state):
        return (paused_and_synced(state)
                and state['playback']['confirmed_position_ms'] > observed_before + 7000
                and state['watch_together']['position_ms'] > relayed_before + 7000)

    host.command('player_action', name='seek_forward')
    host.wait(seek_confirmed, 'paused host and relay completed forward seek')
    host.command('player_action', name='speed_up')
    host.wait(lambda s: seek_confirmed(s) and s['watch_together']['playback_rate'] == 1.25,
              'confirmed paused seek and relay rate')
    guest.command('wt_join', code=code)


def verify_guest_seek(host, guest):
    def confirmed(state):
        return state['playback'].get('confirmed_position_ms')

    before = confirmed(guest.wait(lambda s: confirmed(s) is not None, 'confirmed guest position'))
    host.command('player_action', name='seek_forward')
    guest.wait(lambda s: confirmed(s) is not None and confirmed(s) > before + 7000,
               'host seek propagated')


def playing(*states):
    return all(ready(s) and s['playback']['is_playing']
               and (s.get('watch_together') or {}).get('phase') == 'playing' for s in states)


def wait_for_playing_join(host, guest):
    return wait_states((host, guest), playing, 'playing late join within 1.5 seconds', check_drift=True)


def wait_for_resume(host, guest):
    clients = host, guest
    initial = wait_states(clients, playing, 'host resume propagated and relay released barrier')
    start = [s['playback']['position_ms'] for s in initial]

    def advanced(h, g):
        if not playing(h, g):
            return False
        hp, gp = h['playback']['position_ms'], g['playback']['position_ms']
        return hp > start[0] and gp > start[1]

    return wait_states(clients, advanced, 'both players advancing within 1.5 seconds', check_drift=True)


def verify_guest_controls(host, guest):
    def both(playing, label):
        def reached(*states):
            return all(ready(s, 'two') and s['playback']['is_playing'] == playing for s in states)
        wait_states((host, guest), reached, label)

    both(True, 'both playing after rejoin')
    guest.command('player_action', name='play_pause')
    both(False, 'guest pause propagated')
    guest.command('player_action', name='play_pause')
    both(True, 'guest resume propagated')


def cleanup(clients, server):
    original = sys.exc_info()[1]
    failures = []

    def attempt(label, operation):
        try:
            operation()
        except Exception as error:
            failures.append(error)
            print(f'Cleanup failed for {label}: {error}', file=sys.stderr)

    if clients:
        try:
            clients[0].command('wt_end')
        except (AssertionError, RuntimeError, TimeoutError):
            pass  # The host may already have ended the room or exited.
        except Exception as error:
            failures.append(error)
            print(f'Cleanup failed while ending room: {error}', file=sys.stderr)
    for client in reversed(clients):
        attempt(client.root.name, client.close)
    attempt('media server shutdown', server.shutdown)
    attempt('media server socket', server.server_close)
    if failures and original is None:
        raise RuntimeError(f'{len(failures)} fixture cleanup operation(s) failed') from failures[0]


def start_media_server(root):
    clip = root / 'clip.mp4'
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-f', 'lavfi',
                    '-i', 'testsrc2=size=320x180:rate=24', '-t', '180', '-c:v',
                    'libx264', '-preset', 'ultrafast', '-pix_fmt', 'yuv420p',
                    '-movflags', '+faststart', str(clip)], check=True)

    def item(ident):
        return dict(ratingKey=ident, type='movie', title=f'Party fixture {ident}',
                    year=2026, duration=180000,
                    Media=[dict(id=1, container='mp4', videoResolution='sd',
                                Part=[dict(id=1, key='/clip.mp4', Stream=[])])])

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            path = urlparse(self.path).path
            if path == '/clip.mp4':
                data = clip.read_bytes()
                total = len(data)
                start, end = 0, total - 1
                ranged = re.fullmatch(r'bytes=([0-9]*)-([0-9]*)', self.headers.get('Range', ''))
                if ranged and any(ranged.groups()):
                    low, high = ranged.groups()
                    if low:
                        start = int(low)
                        if high:
                            end = min(int(high), end)
                    else:
                        start = max(0, total - int(high))
                    if start > end:
                        self.send_response(416)
                        self.send_header('Content-Range', f'bytes */{total}')
                        self.send_header('Content-Length', '0')
                        self.end_headers()
                        return
                else:
                    ranged = False
                data = data[start:end + 1]
                self.send_response(206 if ranged else 200)
                self.send_header('Content-Type', 'video/mp4')
                self.send_header('Accept-Ranges', 'bytes')
                if ranged:
                    self.send_header('Content-Range', f'bytes {start}-{end}/{total}')
            else:
                container = {}
                if path == '/identity':
                    container = dict(machineIdentifier='party-fixture')
                elif path == '/library/sections':
                    container = dict(Directory=[dict(key='1', title='Fixture', type='movie')])
                elif path.startswith('/library/metadata/'):
                    container = dict(Metadata=[item(path.split('/')[3])])
                elif path.endswith('/all') or path.endswith('/recentlyAdded'):
                    container = dict(Metadata=[item('one'), item('two')], size=2, totalSize=2)
                data = json.dumps(dict(MediaContainer=container)).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            try:
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def ready(state, ident='one'):
    video = state.get('playback')
    return (video and video['item_id'] == ident and video['has_frame']
            and not video['is_buffering'] and not video['error'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path('target/debug/cinlum'))
    parser.add_argument('--relay', default='')
    args = parser.parse_args()
    root = Path(tempfile.mkdtemp(prefix='cinlum-two-clients-', dir='/tmp'))
    print(f'Artifacts: {root}', flush=True)
    clients = []
    server = start_media_server(root)
    results = []

    def passed(label, host, guest, states=None):
        h, g = states or wait_states((host, guest), lambda *_: True, label)
        snapshot = dict(check=label, host=h, guest=g)
        results.append(snapshot)
        (root / 'results.json').write_text(json.dumps(results, indent=2))
        print(f'PASS {label}', flush=True)

    try:
        host = Client(args.binary.resolve(), root, 'host')
        clients.append(host)
        guest = Client(args.binary.resolve(), root, 'guest')
        clients.append(guest)
        for client, name in [(host, 'QA Host'), (guest, 'QA Guest')]:
            client.command('ping')
            client.command('fixture_server', server=dict(
                id='party-fixture', name='Party Fixture', server_type='Plex',
                base_url=f'http://127.0.0.1:{server.server_port}',
                alternate_urls=[], access_token='fixture', user_id=None,
                machine_id='party-fixture', is_owned=True, is_online=True,
                profile_id='default'))
            client.wait(lambda s: s['server_count'] == 1, 'fixture server')
            client.command('wt_configure', relay=args.relay, name=name)
            client.command('watch_together')
        assert host.process.pid != guest.process.pid
        host.command('wt_create')
        hs = host.wait(lambda s: (s.get('watch_together') or {}).get('is_host'), 'create room')
        code = hs['watch_together']['room_code']
        host.command('play', server_id='party-fixture', item_id='one')
        host.wait(ready, 'host decoded video')
        # Freeze the host at a nonzero position and non-default rate before late join.
        host.wait(lambda s: s['watch_together']['phase'] == 'playing' and s['playback']['is_playing'],
                  'host initial barrier released')
        join_paused_host(host, guest, code)
        guest.wait(ready, 'late-join decoded video')
        guest.wait(lambda s: not s['playback']['is_playing'] and s['playback']['speed'] == 1.25,
                   'late-join pause and speed')
        h, g = wait_states((host, guest), lambda *_: True, 'paused late join')
        assert abs(h['playback']['position_ms'] - g['playback']['position_ms']) < 1500
        assert len(g['watch_together']['participants']) == 2
        passed('two processes: late join adopts media, paused position and 1.25x', host, guest, (h, g))

        before = guest.state()['playback']
        guest.command('player_action', name='play_pause')
        time.sleep(.6)
        assert guest.state()['playback']['is_playing'] == before['is_playing']
        assert not guest.state()['watch_together']['can_control']
        passed('host-only guest cannot control playback', host, guest)

        host.command('player_action', name='play_pause')
        states = wait_for_resume(host, guest)
        passed('host resume advances both players within 1.5 seconds', host, guest, states)
        guest.command('wt_leave')
        guest.command('close_video')
        guest.command('wt_join', code=code)
        states = wait_for_playing_join(host, guest)
        passed('late join while host is playing', host, guest, states)
        host.command('player_action', name='play_pause')
        guest.wait(lambda s: not s['playback']['is_playing'], 'host pause propagated')
        passed('host pause propagated', host, guest)
        verify_guest_seek(host, guest)
        passed('host seek propagated', host, guest)
        host.command('player_action', name='speed_up')
        guest.wait(lambda s: s['playback']['speed'] == 1.5, 'rate propagated')
        passed('host speed change propagated', host, guest)
        host.command('switch_media', item_id='two')
        host.wait(lambda s: ready(s, 'two'), 'host replacement decoded')
        guest.wait(lambda s: ready(s, 'two'), 'guest replacement decoded')
        guest.wait(lambda s: s['watch_together']['phase'] == 'playing',
                   'media epoch barrier released')
        passed('media replacement opens and decodes on both clients', host, guest)

        guest.command('wt_leave')
        guest.wait(lambda s: s['watch_together'] is None, 'guest left')
        guest.command('wt_join', code=code)
        guest.wait(lambda s: ready(s, 'two') and s.get('watch_together') and len(s['watch_together']['participants']) == 2,
                   'guest rejoined')
        passed('guest leave and rejoin', host, guest)
        host.command('wt_configure', shared_control=True)
        guest.wait(lambda s: s['watch_together']['can_control'], 'shared control granted')
        verify_guest_controls(host, guest)
        passed('shared control: guest controls host playback', host, guest)
        host.command('wt_end')
        guest.wait(lambda s: not (s.get('watch_together') or {}).get('is_connected'), 'room ended')
        passed('host ends room and guest disconnects', host, guest)
    finally:
        cleanup(clients, server)
    print(f'Completed {len(results)} checks. Artifacts: {root}', flush=True)


if __name__ == '__main__':
    main()
