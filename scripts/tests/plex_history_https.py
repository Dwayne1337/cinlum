"""Exercise linked Plex history and HLS recovery through an isolated TLS fixture."""

import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit


class Proxy(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_PUT(self):
        url = urlsplit(self.path)
        if self.headers["Host"] == f"127-0-0-1.fixture.plex.direct:{self.server.server_port}":
            self.server.direct_updates.append(url.path)
        else:
            self.server.proxy_writes.append((url.path, parse_qs(url.query)))
        self.send_response(204)
        self.end_headers()

    def do_GET(self):
        url = urlsplit(self.path)
        body = b""
        if url.path == "/identity":
            body = b'{"MediaContainer":{"machineIdentifier":"test"}}'
            self.send_response(200)
        elif url.path == "/library/metadata/42":
            self.server.metadata_reads.append(self.headers["Host"])
            body = b'{"MediaContainer":{"Metadata":[{"ratingKey":"42","Genre":[]}]}}'
            self.send_response(200)
        elif self.headers["Host"] != f"127-0-0-1.fixture.plex.direct:{self.server.server_port}":
            self.server.proxy_writes.append((url.path, parse_qs(url.query)))
            self.send_response(204 if url.path in ("/:/timeline", "/:/scrobble", "/:/unscrobble") else 403)
            self.send_header("X-Plex-Machine-Identifier", "test")
        elif url.path == "/download/7":
            self.server.download_probes.append(self.headers.get("Range"))
            self.send_response(416)
        elif url.path == "/:/timeline":
            self.server.timelines.append(parse_qs(url.query).get("ratingKey"))
            self.send_response(204)
        else:
            self.server.writes.append((url.path, parse_qs(url.query).get("key")))
            status = [404, 404, 302, 204, 403][len(self.server.writes) - 1]
            self.send_response(status)
            if len(self.server.writes) == 2:
                self.send_header("X-Plex-Protocol", "1.0")
            if status == 403:
                self.send_header("X-Plex-Machine-Identifier", "test")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    with tempfile.TemporaryDirectory() as directory:
        cert = Path(directory) / "cert.pem"
        key = Path(directory) / "key.pem"
        subprocess.run([
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1,DNS:127-0-0-1.fixture.plex.direct",
            "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", key, "-out", cert,
        ], check=True, stderr=subprocess.PIPE)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        with HTTPServer(("127.0.0.1", 0), Proxy) as server:
            server.socket = context.wrap_socket(server.socket, server_side=True)
            server.writes = []
            server.proxy_writes = []
            server.metadata_reads = []
            server.download_probes = []
            server.direct_updates = []
            server.timelines = []
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                subprocess.run([
                    "cargo", "test", "--locked", "--profile", "ci", "-p", "cinlum-core",
                    "--lib", "--", "--ignored", "linked_history_https_proxy_replay",
                    "linked_hls_https_recovery", "linked_download_https_recovery",
                ], cwd=Path(__file__).resolve().parents[2], check=True,
                    env=dict(os.environ, CINLUM_TEST_TLS_CERT=str(cert),
                             CINLUM_TEST_TLS_PORT=str(server.server_port)))
            finally:
                server.shutdown()
                thread.join()
            assert server.metadata_reads == [f"127.0.0.1:{server.server_port}"] * 3, server.metadata_reads
            assert not server.download_probes
            assert [(path, query.get("ratingKey", query.get("key")), query.get("state"), query.get("offline"))
                    for path, query in server.proxy_writes] == [
                ("/:/timeline", ["live"], ["playing"], None),
                ("/:/timeline", ["resume"], ["stopped"], ["1"]),
                ("/:/scrobble", ["43"], None, None),
                ("/:/unscrobble", ["43"], None, None),
                ("/actions/removeFromContinueWatching", ["43"], None, None),
                ("/:/unscrobble", ["44"], None, None),
            ], server.proxy_writes
            assert server.direct_updates == [
                "/library/metadata/42/subtitles", "/library/sections/1/emptyTrash", "/library/metadata/42",
            ], server.direct_updates
            assert server.timelines == [["standalone"], ["prefer-direct"]], server.timelines
            assert server.writes == [("/:/scrobble", ["42"])] * 4 + [("/:/unscrobble", ["42"])]


if __name__ == "__main__":
    main()
