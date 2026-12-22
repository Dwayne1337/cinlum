#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
# Compile the actual AppState with release optimization. This catches result
# delivery failures that Rust tests and Swift typechecking cannot detect.
swiftc -O -parse-as-library \
    -import-objc-header apps/apple/Shared/Generated/cinlum_coreFFI.h \
    -I apps/apple/Shared/Generated -L target/release -lcinlum_core \
    -Xlinker -rpath -Xlinker "$ROOT_DIR/target/release" \
    apps/apple/Shared/Generated/cinlum_core.swift \
    apps/apple/Shared/State/AppState.swift \
    apps/apple/Shared/State/PlaybackPolicy.swift \
    apps/apple/Shared/State/PlaybackVersions.swift \
    apps/apple/Shared/State/ModelExtensions.swift \
    apps/apple/Shared/Player/MusicPlayerEngine.swift \
    apps/apple/Shared/Player/PlexHLS.swift \
    apps/apple/Shared/Player/SkipMarkers.swift \
    apps/apple/Shared/Theme/CinlumTheme.swift \
    apps/apple/Shared/Theme/PlatformBridge.swift \
    apps/apple/Shared/Views/Admin/AdminDashboardView.swift \
    apps/apple/Shared/Views/Auth/AuthSheets.swift \
    apps/apple/Shared/Views/Components/ProfileAvatar.swift \
    apps/apple/Shared/Views/Components/MediaCardView.swift \
    apps/apple/Shared/Views/Detail/MediaDetailView.swift \
    apps/apple/Shared/Views/Explore/DiscoveryDetails.swift \
    apps/apple/Shared/Views/Downloads/DownloadUpdates.swift \
    apps/apple/Tests/DownloadUpdateFixtures.swift \
    apps/apple/Tests/ViewFixtures.swift \
    apps/apple/Tests/PlaybackFixtures.swift \
    scripts/tests/home_loading.swift -o target/home-loading-check
python3 - <<'PY'
import http.server
import json
import os
import socket
import subprocess
import tempfile
import threading
import wave
from urllib.parse import parse_qs, urlsplit

class Server(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != f'/livetv/dvrs/{self.server.dvr_key}/channels/2.1/tune?waitUntilTuned=1':
            self.send_error(404)
            return
        part = {'key': '/livetv/sessions/tuner/consumer/index.m3u8'}
        self.respond({'MediaContainer': {'Metadata': [{'live': True, 'tuneStatus': 'tuned', 'Media': [{'Part': [part]}]}]}})

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == '/livetv/dvrs':
            body = {'MediaContainer': {'Dvr': [{'key': self.server.dvr_key, 'lineup': 'demo'}]}}
        elif url.path == f'/livetv/dvrs/{self.server.dvr_key}':
            body = {'MediaContainer': {'ChannelMapping': [
                {'lineupIdentifier': '001', 'enabled': '1', 'deviceIdentifier': '2.1'}
            ]}}
        elif url.path == '/livetv/epg/channels':
            body = {'MediaContainer': {'Channel': [{'identifier': '001', 'callSign': 'TEST', 'title': 'News'}]}}
        elif url.path == '/:/scrobble':
            self.server.progress.append((parse_qs(url.query)['key'][0], 'watched', None))
            body = {}
        elif url.path == '/:/timeline':
            query = parse_qs(url.query)
            self.server.progress.append(tuple(query[key][0] for key in ('ratingKey', 'state', 'time')))
            body = {}
        elif url.path == '/identity':
            body = {'MediaContainer': {'machineIdentifier': self.server.machine_id}}
        elif url.path == '/library/metadata/series':
            if 'includeRelated' in parse_qs(url.query):
                return self.send_error(503)
            body = {'MediaContainer': {'Metadata': [
                {'ratingKey': 'series', 'type': 'show', 'title': 'Dexter', 'childCount': 1}
            ]}}
        elif url.path == '/library/metadata/series/children':
            body = {'MediaContainer': {'size': 2, 'Directory': [{'key': '/library/metadata/series/allLeaves'}],
                    'Metadata': [{'ratingKey': 'season', 'type': 'season', 'title': 'Season 6', 'index': 6}]}}
        elif '/hubs/search' in self.path or '/library/metadata/' in self.path:
            def movie(key, library, resolution, codec):
                return {'ratingKey': key, 'type': 'movie', 'title': 'Example', 'year': 2026,
                        'librarySectionTitle': library, 'guid': 'plex://movie/example',
                        'Media': [{'id': 42, 'videoResolution': resolution, 'videoCodec': codec,
                                   'Part': [{'id': int(key), 'key': '/library/parts/' + key + '/file'}]}]}
            hd = movie('1', 'Movies', '1080', 'h264')
            uhd = movie('2', 'Movies UHD', '4k', 'hevc')
            if '/hubs/search' in self.path:
                body = {'MediaContainer': {'Hub': [{'type': 'movie', 'Metadata': [hd, uhd]}]}}
            else:
                # The first provider entry has no playable Part. HLS must
                # retain the second entry's provider index after filtering.
                uhd['Media'].insert(0, {'id': 41, 'Part': []})
                body = {'MediaContainer': {'Metadata': [uhd if '/metadata/2?' in self.path else hd]}}
        elif '/recentlyAdded' in self.path:
            body = {'MediaContainer': {'Metadata': [{'ratingKey': '1', 'title': 'Example', 'type': 'movie', 'year': 2026}]}}
        elif self.path.startswith('/library/sections'):
            body = {'MediaContainer': {'Directory': [{'key': '1', 'title': 'Movies', 'type': 'movie'}]}}
        elif self.path.startswith('/hubs'):
            body = {'MediaContainer': {'Hub': [{'hubIdentifier': 'home.movies.recent', 'title': 'Recently Added Movies', 'Metadata': [{'ratingKey': '1', 'title': 'Example', 'type': 'movie', 'year': 2026}]}, {'hubIdentifier': 'home.continue', 'title': 'Continue Watching', 'Metadata': [{'ratingKey': '2', 'title': 'First Blood', 'type': 'episode', 'grandparentTitle': 'Dexter', 'parentIndex': 5, 'index': 5}]}, {'hubIdentifier': 'home.popular', 'title': 'Popular in Your Libraries', 'Metadata': [{'ratingKey': '3', 'title': 'Recommended Film', 'type': 'movie', 'year': 2026}]}]}}
        else:
            body = {'MediaContainer': {}}
        self.respond(body)

    def respond(self, body):
        payload = json.dumps(body).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_):
        pass

with tempfile.TemporaryDirectory(prefix='cinlum-home-check-') as directory, \
     socket.socket() as busy, \
     http.server.ThreadingHTTPServer(('127.0.0.1', 0), Server) as primary, \
     http.server.ThreadingHTTPServer(('127.0.0.1', 0), Server) as secondary:
    env = dict(os.environ, CINLUM_DATA_DIR=directory)
    with wave.open(os.path.join(directory, 'silence.wav'), 'wb') as audio:
        audio.setparams((1, 2, 8000, 0, 'NONE', ''))
        audio.writeframes(bytes(30 * 8000 * 2))
    # Reserve the listener's actual wildcard address. A loopback-only HTTP
    # fixture may coexist with a wildcard listener on macOS.
    busy.bind(('0.0.0.0', 0))
    env['CINLUM_TEST_BUSY_PORT'] = str(busy.getsockname()[1])
    with socket.socket() as available:
        available.bind(('0.0.0.0', 0))
        env['CINLUM_TEST_REMOTE_PORT'] = str(available.getsockname()[1])
    for server, machine, key in [(primary, 'fixture', 'CINLUM_TEST_SERVER'),
                                 (secondary, 'fixture2', 'CINLUM_SECOND_SERVER')]:
        server.machine_id = machine
        server.dvr_key = '28' if server is primary else 39
        server.progress = []
        env[key] = f'http://127.0.0.1:{server.server_port}'
        threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        subprocess.run(['target/home-loading-check'], env=env, check=True, timeout=30)
        expected = [('queued', 'paused', '200'), ('queued', 'stopped', '300'), ('queued', 'watched', None),
                    ('other', 'stopped', '400'), ('queued', 'playing', '50'),
                    ('1', 'playing', '12000'), ('1', 'stopped', '15000')]
        if primary.progress != expected or secondary.progress:
            raise RuntimeError(f'Unexpected profile progress: {primary.progress}, {secondary.progress}')
    finally:
        primary.shutdown()
        secondary.shutdown()
PY
