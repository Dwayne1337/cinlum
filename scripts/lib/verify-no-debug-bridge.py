#!/usr/bin/env python3
"""Reject exact debug-bridge byte markers: 0 clean, 1 forbidden, 2 read error."""

import errno
import os
import stat
import sys


MARKERS = (
    b"VELORRA_DEBUG_DIR",
    b"VELORRA_BACKGROUND",
    b"VELORRA_WINDOW_SIZE",
    b"command.json",
    b"response.json",
    b"state.json",
    b"Unknown cinlum debug action",
)
CHUNK_SIZE = 4 * 1024 * 1024
OVERLAP = max(map(len, MARKERS)) - 1


def find_marker(stream, chunk_size=CHUNK_SIZE):
    """Search raw bytes with bounded memory, including across chunk boundaries."""
    if chunk_size < 1:
        raise ValueError("chunk size must be positive")
    tail = b""
    while True:
        chunk = stream.read(chunk_size)
        if not chunk:
            return None
        data = tail + chunk
        for marker in MARKERS:
            if data.find(marker) != -1:
                return marker
        # Retain from the combined data so even very small chunks work.
        tail = data[-OVERLAP:]


def scan_file(path):
    # Opening a FIFO for a blocking read waits for a writer before fstat.
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    fd = os.open(path, flags)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise OSError(errno.EINVAL, "expected a regular file", path)
        with os.fdopen(fd, "rb", closefd=False) as stream:
            return find_marker(stream)
    finally:
        os.close(fd)


def main(argv=None):
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        print("Usage: verify-no-debug-bridge.py BINARY", file=sys.stderr)
        return 2
    path = args[0]
    try:
        marker = scan_file(path)
    except OSError as error:
        print(f"ERROR: Could not check Cinlum binary ({path}) for debug-bridge markers: {error}", file=sys.stderr)
        return 2
    if marker is not None:
        print(f"ERROR: Packaged Cinlum binary ({path}) contains a forbidden debug-bridge marker: {marker.decode('ascii')}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
