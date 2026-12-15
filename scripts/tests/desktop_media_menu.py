#!/usr/bin/env python3
"""Exercise desktop card actions in an isolated debug-bridge window on macOS."""
from contextlib import ExitStack
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from urllib.parse import parse_qs, urlsplit

from watch_party_two_clients import Client


class PlexFixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        movie = dict(type="movie", ratingKey="42", title="Menu Fixture", year=2026,
                     duration=7200000, viewOffset=6950000, guid="plex://movie/testfixture",
                     librarySectionID=1, librarySectionUUID="films-001")
        url = urlsplit(self.path)
        if url.path in ("/queue.mp4", "/other.mp4", "/invalid.mp4"):
            self.server.stream_requested.set()
            assert self.server.allow_stream.wait(10)
            if url.path == "/invalid.mp4":
                self.server.invalid_requested.set()
                data = b"invalid media"
            else:
                data = self.server.stream
            # No byte ranges. Recovery cannot rely on seeking a reopened source.
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(len(data)))
            try:
                self.end_headers()
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                # Removing the pending entry can close the staged player first.
                pass
            return
        if self.server.stream:
            movie.update(viewOffset=0, duration=6000, Media=[dict(
                id=1, container="mp4", videoResolution="sd",
                Part=[dict(id=1, key="/queue.mp4", Stream=[])])])
        if url.path in ("/library/metadata/43", "/library/metadata/44"):
            movie["ratingKey"] = url.path.rsplit("/", 1)[1]
            movie["Media"][0]["Part"][0]["key"] = (
                "/invalid.mp4" if movie["ratingKey"] == "43" else "/other.mp4")
        if url.path == self.server.unavailable:
            self.send_error(503)
            return
        if url.path == "/library/sections/1/all":
            self.server.library_requested.set()
        if url.path == "/library/metadata/42":
            self.server.overview_token = self.headers.get("X-Plex-Token")
        detail_title, detail_guid = self.server.detail_title, self.server.detail_guid
        if url.path == self.server.blocked_detail and not self.server.allow_detail.is_set():
            self.server.detail_requested.set()
            assert self.server.allow_detail.wait(10)
        responses = {
            "/": dict(machineIdentifier="menu-fixture"),
            "/identity": dict(machineIdentifier="menu-fixture"),
            "/hubs": dict(Hub=[dict(hubIdentifier="continueWatching", hubKey="continue",
                                    title="Continue Watching", Metadata=[movie])] + [
                dict(hubIdentifier=f"recent:{n}", hubKey=f"fixture:{n}",
                     title=f"Recently Added {n}", Metadata=[dict(movie, ratingKey=str(100+n), title=f"Movie {n}",
                                                               guid=f"plex://movie/fixture{n}", viewOffset=0)])
                for n in range(self.server.extra_rows)]),
            "/library/metadata/42": dict(Metadata=[dict(movie, title=detail_title, guid=detail_guid)]),
            "/library/metadata/43": dict(Metadata=[movie]),
            "/library/metadata/44": dict(Metadata=[movie]),
            "/library/sections": dict(size=0, Directory=[]),
            "/library/sections/1/all": dict(size=1, totalSize=1, offset=0,
                                            Metadata=[dict(movie, title=detail_title, guid=detail_guid)]),
            "/playlists": dict(Metadata=[dict(ratingKey="33", title="Road trip", playlistType="video")]),
            "/library/tags": dict(Tag=[dict(id=1, tag="Optimized for Mobile")]),
            "/library/sections/1/collections": dict(Metadata=[
                dict(ratingKey="32", title="Space", subtype="movie")]),
            "/library/metadata/42/matches": dict(SearchResult=[
                dict(name="Film", year=2026, guid=self.server.match_guid)]),
        }
        data = responses.get(url.path, {"size": 0})
        if url.path == "/playlists" and parse_qs(url.query).get("type") == ["42"]:
            data = dict(Metadata=[dict(ratingKey="90", playlistType="backgroundProcessing")])
        body = json.dumps(dict(MediaContainer=data)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_PUT(self):
        self.server.writes.append(urlsplit(self.path))
        path = urlsplit(self.path).path
        if self.server.reject_match and path in ("/library/metadata/42/match",
                                                  "/library/metadata/42/unmatch"):
            self.send_error(403)
            return
        if path == "/library/metadata/42/match":
            self.server.match_requested.set()
            if self.server.defer_match:
                guid = parse_qs(urlsplit(self.path).query)["guid"][0]
                self.server.deferred_match = (self.server.match_title, guid)
                self.send_response(202)
                self.end_headers()
                return
            early_failure = self.server.fail_before_match
            if early_failure:
                # A proxy can give up while the server is still processing the write.
                self.send_error(503)
            assert self.server.allow_match.wait(30)
            self.server.detail_title = self.server.match_title
            self.server.detail_guid = parse_qs(urlsplit(self.path).query)["guid"][0]
            self.server.match_applied.set()
            if early_failure:
                return
            assert self.server.allow_reply.wait(12)
            if self.server.fail_reply:
                self.send_error(503)
                return
        self.send_response(200)
        self.end_headers()


def exercise_scroll(client, server):
    server.extra_rows = 4
    client.command("fixture_server", server=fixture_connection(server))
    client.wait(lambda s: s["continue_watching"] and s["home_scroll"]["max_y"] > 80,
                "scrollable Home viewport")

    # Aim at the page header, outside the nested horizontal carousels.
    def wheel(dx, dy):
        client.command("scroll", x=440, y=84, delta_x=dx, delta_y=dy, phase="started")
        client.command("scroll", x=440, y=84, delta_x=0, delta_y=0, phase="ended")

    wheel(-60, 0)
    assert client.state()["home_scroll"]["y"] == 0, "Horizontal wheel scrolled Home vertically"
    wheel(0, -60)
    client.wait(lambda s: s["home_scroll"]["y"] < 0, "vertical Home scroll")
    wheel(0, 120)
    client.wait(lambda s: s["home_scroll"]["y"] == 0, "restore Home scroll")


def fixture_connection(server):
    return dict(
        id="menu", name="Menu Fixture", server_type="Plex", machine_id="menu-fixture",
        base_url=f"http://127.0.0.1:{server.server_port}", alternate_urls=[],
        access_token="fixture", user_id="viewer", is_owned=True, is_online=True, profile_id="default")


def exercise(launch, server):
    client = launch("desktop")
    connection = fixture_connection(server)
    client.command("fixture_server", server=connection)
    saved = dict(id="testfixture", source="PlexDiscover", media_type="Movie", title="Menu Fixture",
                 external_ids={}, in_watchlist=True, matched_local_items=[])
    client.wait(lambda s: s["continue_watching"], "Continue Watching")
    client.command("move", x=366, y=209)
    client.wait(lambda s: s["hovered_media_card"], "hover")

    def menu_with(action):
        def visible(state):
            menu = state["media_menu"]
            return menu and menu["height"] > 0 and action in menu["actions"]
        return client.wait(visible, action)["media_menu"]

    def dismiss():
        client.command("key", key="escape")
        client.wait(lambda s: not s["media_menu"], "dismiss")

    def open_menu():
        client.command("secondary_click", x=366, y=209)
        current = server.detail_guid.rsplit("/", 1)[1]
        menu = menu_with("Remove from Watchlist" if current == saved["id"] else "Add to Watchlist")
        assert menu["catalog_id"] == current
        assert not client.state()["has_active_video"]
        return menu

    def unresolved_menu():
        server.overview_token = None
        client.command("secondary_click", x=366, y=209)
        menu = client.wait(lambda s: s["media_menu"] and not s["media_menu"]["catalog_loading"],
                           "unresolved match overview completed")["media_menu"]
        assert server.overview_token == connection["access_token"]
        assert menu["catalog_id"] is None, menu
        assert not any("Watchlist" in action for action in menu["actions"]), menu
        assert "Fix Match…" in menu["actions"], menu

    def restart(name):
        nonlocal client
        client.close()
        client = launch(name)
        client.wait(lambda s: s["continue_watching"], "Home after restarting during Fix Match")
        client.command("resize", width=900, height=560)
        client.command("fixture_watchlist", items=[saved])

    def pending_menu():
        client.command("secondary_click", x=366, y=209)
        menu = menu_with("View Details")
        assert menu["catalog_id"] is None, menu
        assert not any("Watchlist" in action for action in menu["actions"]), menu
        assert "Fix Match…" not in menu["actions"] and "Unmatch…" not in menu["actions"]

    def choose_from_bottom(action, submenu=False):
        rows = (menu_with(action) if submenu else open_menu())["actions"]
        for _ in range(len(rows) - rows.index(action)):
            client.command("key", key="up")
        client.command("key", key="enter")

    client.command("fixture_watchlist", items=[], failed=True)
    client.command("secondary_click", x=366, y=209)
    assert "Add to Watchlist" not in menu_with("Retry Watchlist")["actions"]
    dismiss()
    client.command("fixture_watchlist", items=[saved])
    choose_from_bottom("Get Info")
    assert menu_with("Back")["actions"] == ["Back"]
    dismiss()
    menu = open_menu()
    # Select Add to… with the pointer, then the first destination after Back.
    client.command("click", x=menu["x"] + 75, y=menu["y"] + 34 * 7 + 9 + 17)
    lists = menu_with("Playlist · Road trip")
    assert "Collection · Space" in lists["actions"]
    client.command("click", x=lists["x"] + 47, y=lists["y"] + 47)
    client.wait(lambda s: s["toast"] == "Added to playlist", "playlist update")
    assert len(server.writes) == 1
    write = server.writes[0]
    assert write.path == "/playlists/33/items"
    assert parse_qs(write.query)["uri"] == ["server://menu-fixture/com.plexapp.plugins.library/library/metadata/42"]

    for path in ["/library/metadata/42", "/library/sections/1/collections"]:
        server.unavailable = path
        menu = open_menu()
        client.command("click", x=menu["x"] + 75, y=menu["y"] + 34 * 7 + 9 + 17)
        lists = menu_with("Playlist · Road trip")
        assert "Collection · Space" not in lists["actions"]
        dismiss()
    server.unavailable = None

    for action, expected in [("Fix Match…", "Film (2026)"), ("Unmatch…", "Confirm"),
                             ("Optimize…", "Optimized for Mobile")]:
        choose_from_bottom(action)
        menu_with(expected)
        dismiss()
    assert len(server.writes) == 1
    menu = open_menu()
    client.command("click", x=menu["x"] + 75, y=menu["y"] + 34 * 4 + 17)
    menu_with("Copy Plex Link")
    client.command("click", x=820, y=350)
    client.wait(lambda s: not s["media_menu"], "click outside")
    menu = open_menu()
    client.command("click", x=menu["x"] + 75, y=menu["y"] + 34 * 6 + 9 + 17)
    queued = client.wait(lambda s: s["queued_videos"] == 1, "queue")
    assert not queued["has_active_video"]

    client.command("resize", width=900, height=560)
    menu = open_menu()
    assert "View Queue (1)" in menu["actions"]
    assert menu["overflow"] > 0 and menu["y"] + menu["height"] <= 560
    client.command("click", x=menu["x"] + 75, y=menu["y"] + 17)

    def matched_detail(title, discover_id):
        client.wait(lambda s: s["detail"]["title"] == title and not s["detail"]["loading"]
                    and s["detail"]["catalog_id"] == discover_id, f"{title} linked to {discover_id}")

    matched_detail("Menu Fixture", "testfixture")
    # Keep a menu open in another process using the same profile. Its own
    # pending state never changes, even when the first client completes a match.
    reader = launch("watchlist-reader")
    reader.wait(lambda s: s["continue_watching"], "second instance Home")
    reader.command("resize", width=900, height=560)
    reader.command("fixture_watchlist", items=[saved])
    for new_id, fail_reply in [("confirmed-switch", False), ("uncertain-switch", True)]:
        reader.command("secondary_click", x=366, y=209)
        edit = "Add to Watchlist" if fail_reply else "Remove from Watchlist"
        rows = reader.wait(lambda s: s["media_menu"] and edit in s["media_menu"]["actions"],
                           "other instance resolved Watchlist")["media_menu"]["actions"]
        for _ in range(len(rows) - rows.index(edit)):
            reader.command("key", key="up")

        def reject_stale_edit():
            reader.command("key", key="enter")
            reader.wait(lambda s: "Plex match changed" in (s["error_banner"] or ""),
                        "stale Watchlist action refused")
            reader.command("click", x=310, y=515)
            reader.wait(lambda s: not s["error_banner"], "dismiss changed match")

        client.command("home")
        server.match_title = new_id
        server.match_guid = f"plex://movie/{new_id}"
        server.fail_reply = fail_reply
        server.match_applied.clear()
        server.allow_reply.clear()
        choose_from_bottom("Fix Match…")
        for action in ["Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        try:
            assert server.match_applied.wait(5)
            if fail_reply:
                reject_stale_edit()
            client.command("fixture_hold_profile_switch")
        finally:
            server.allow_reply.set()
        client.wait(lambda s: s["deferred_plex_metadata"], "metadata completed during switch")
        if not fail_reply:
            reject_stale_edit()
        client.command("fixture_reject_profile_switch")
        client.command("close_modal")
        client.wait(lambda s: not s["modal"] and not s["deferred_plex_metadata"], "return to profile")
        assert open_menu()["catalog_id"] == new_id
        dismiss()
        client.command("back")
        matched_detail(new_id, new_id)
    reader.close()

    server.match_title = "Matched Film"
    server.match_guid = "plex://movie/movie"
    server.fail_reply = False
    server.match_requested.clear()
    client.command("home")
    server.allow_match.clear()
    choose_from_bottom("Fix Match…")
    for action in ["Film (2026)", "Confirm"]:
        choose_from_bottom(action, submenu=True)
    try:
        assert server.match_requested.wait(5)
        pending_menu()
    finally:
        server.allow_match.set()
    client.wait(lambda s: s["toast"] == "Metadata match updated" and not s["media_menu"],
                "Fix Match retired the reopened menu")
    assert open_menu()["catalog_id"] == "movie", "stale Home card supplied the previous ID"
    dismiss()
    client.command("back")
    matched_detail("Matched Film", "movie")

    # Finish writes while the detail is visible. The Home preview still has
    # the original GUID. Cover both a new ID and a title-only edit.
    for title in ["New Match", "Retitled Match"]:
        client.command("home")
        server.match_requested.clear()
        server.allow_match.clear()
        server.match_title = title
        server.match_guid = "plex://movie/replacement"
        choose_from_bottom("Fix Match…")
        for action in ["Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        assert server.match_requested.wait(5)
        client.command("detail", server_id="menu", item_id="42")
        matched_detail(server.detail_title, None)
        server.detail_requested.clear()
        server.allow_detail.clear()
        server.allow_match.set()
        assert server.detail_requested.wait(5)
        try:
            assert client.state()["detail"]["catalog_id"] is None, "preview restored stale actions"
        finally:
            server.allow_detail.set()
        matched_detail(title, "replacement")

    # Apply the change on Plex but hold its response. A retained Home card
    # cannot offer the old ID even if the server never confirms the write.
    client.command("home")
    for new_id, fail_reply in [("latest", False), ("unconfirmed", True)]:
        server.fail_reply = fail_reply
        server.match_guid = f"plex://movie/{new_id}"
        server.match_applied.clear()
        server.allow_reply.clear()
        choose_from_bottom("Fix Match…")
        for action in ["Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        try:
            assert server.match_applied.wait(5)
            pending_menu()
        finally:
            server.allow_reply.set()
        result = client.wait(lambda s: not s["media_menu"], "retire menu after metadata response")
        if fail_reply:
            assert "Plex did not confirm" in result["error_banner"]
            client.command("click", x=310, y=515)
            client.wait(lambda s: not s["error_banner"], "dismiss unconfirmed write")
        assert open_menu()["catalog_id"] == new_id
        dismiss()
    server.fail_reply = False

    # A rejected request must restore the previous check, even if it was
    # itself an unconfirmed match whose GUID now agrees with the server.
    server.reject_match = True
    server.match_guid = "plex://movie/rejected"
    for command in ["Fix Match…", "Unmatch…"]:
        choose_from_bottom(command)
        if command == "Fix Match…":
            choose_from_bottom("Film (2026)", submenu=True)
        choose_from_bottom("Confirm", submenu=True)
        client.wait(lambda s: "HTTP 403" in (s["error_banner"] or ""), "rejected metadata change")
        client.command("click", x=310, y=515)
        client.wait(lambda s: not s["error_banner"], "dismiss rejected write")
        assert open_menu()["catalog_id"] == "unconfirmed"
        dismiss()
    server.reject_match = False

    # A fresh overview is insufficient if the HTTP failure precedes the
    # actual rematch. Do not bind a menu or detail action to the previous ID.
    server.match_guid = "plex://movie/delayed"
    server.match_title = "Delayed Match"
    server.fail_before_match = True
    server.match_applied.clear()
    server.allow_match.clear()
    try:
        choose_from_bottom("Fix Match…")
        for action in ["Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        client.wait(lambda s: "Plex did not confirm" in (s["error_banner"] or ""),
                    "proxy error before rematch")
        client.command("click", x=310, y=515)
        client.wait(lambda s: not s["error_banner"], "dismiss proxy error")
        restart("restarted")
        unresolved_menu()
        dismiss()
        client.command("detail", server_id="menu", item_id="42")
        matched_detail(server.detail_title, None)
    finally:
        server.allow_match.set()
        server.fail_before_match = False
    assert server.match_applied.wait(5)
    client.command("home")
    assert open_menu()["catalog_id"] == "delayed"
    dismiss()
    client.command("detail", server_id="menu", item_id="42")
    matched_detail("Delayed Match", "delayed")
    client.command("home")

    # Plex accepts A without applying it, confirms B, then applies A late.
    # A fresh overview after restart still must not make A actionable.
    server.match_guid = "plex://movie/late"
    server.match_title = "Late Match"
    server.defer_match = True
    choose_from_bottom("Fix Match…")
    for action in ["Film (2026)", "Confirm"]:
        choose_from_bottom(action, submenu=True)
    client.wait(lambda s: "Plex did not confirm" in (s["error_banner"] or ""), "deferred match")
    client.command("click", x=310, y=515)
    client.wait(lambda s: not s["error_banner"], "dismiss deferred match")
    server.defer_match = False
    server.match_guid = "plex://movie/retry"
    server.match_title = "Confirmed Retry"
    server.match_applied.clear()
    unresolved_menu()
    server.allow_reply.clear()
    try:
        for action in ["Fix Match…", "Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        assert server.match_applied.wait(5)
        pending_menu()
    finally:
        server.allow_reply.set()
    client.wait(lambda s: not s["media_menu"] and s["toast"] == "Metadata match updated",
                "retry confirmed by Plex")
    assert open_menu()["catalog_id"] == "retry"
    # The earlier request lands while the retry's menu is still open.
    # No journal entry changes, so only another Plex read detects this.
    server.overview_token = None
    server.detail_title, server.detail_guid = server.deferred_match
    choose_from_bottom("Add to Watchlist", submenu=True)
    client.wait(lambda s: "Plex match changed" in (s["error_banner"] or ""),
                "late Plex match refused from retained menu")
    assert server.overview_token == connection["access_token"]
    restart("late-match")
    unresolved_menu()
    dismiss()
    client.command("detail", server_id="menu", item_id="42")
    matched_detail("Late Match", None)
    client.command("home")
    # The latest choice remains usable when Plex returns that association.
    server.detail_title, server.detail_guid = server.match_title, server.match_guid
    assert open_menu()["catalog_id"] == "retry"
    dismiss()

    # Seed a fresh page on disk. Fix Match must expire it before dispatch,
    # even if we return to this profile before Plex sends its response.
    before = server.detail_title
    client.command("library", server_id="menu", library_id="1")
    client.wait(lambda s: s["library"]["first_title"] == before, "initial Library page")
    client.command("home")
    for target in ["returned", "reconnected", "shared"]:
        current = connection
        before = server.detail_title
        server.match_guid = f"plex://movie/{target}"
        server.match_title = f"Matched {target}"
        server.match_requested.clear()
        server.allow_match.clear()
        choose_from_bottom("Fix Match…")
        for action in ["Film (2026)", "Confirm"]:
            choose_from_bottom(action, submenu=True)
        try:
            assert server.match_requested.wait(5)
            if target == "returned":
                client.command("fixture_switch_profile")
                client.wait(lambda s: s["profile_id"] not in (None, "default") and not s["modal"],
                            "switch to guest")
                client.command("fixture_switch_profile", original=True)
            else:
                # Reconnect the same machine before the write finishes.
                # A different Plex member has a distinct scoped server ID.
                client.command("fixture_disconnect")
                client.wait(lambda s: not s["server_count"] and not s["continue_watching"],
                            "disconnect Plex")
                current = (dict(connection, id="menu-shared", user_id="guest", is_owned=False,
                                access_token="guest-fixture") if target == "shared"
                           else dict(connection, access_token="renewed"))
                client.command("fixture_server", server=current)
            client.wait(lambda s: s["profile_id"] == "default" and not s["modal"]
                        and s["continue_watching"], f"Home after {target}")
            client.command("fixture_watchlist", items=[saved])
            pending_menu()
            dismiss()
            server.library_requested.clear()
            client.command("library", server_id=current["id"], library_id="1")
            assert server.library_requested.wait(5), f"No Library refresh during {target}"
            page = client.wait(lambda s: s["library"]["first_title"] == before
                               and not s["library"]["refreshing"], f"Library during {target}")
            assert not page["library"]["from_cache"], target
            assert page["library"]["first_metadata_pending"]
        finally:
            server.allow_match.set()
        client.wait(lambda s: s["library"]["first_title"] == server.match_title
                    and not s["library"]["first_metadata_pending"], f"Library after {target}")
        client.command("home")
        server.overview_token = None
        menu = open_menu()
        assert menu["catalog_id"] == target
        assert server.overview_token == current["access_token"]
        if target == "shared":
            assert "Fix Match…" not in menu["actions"] and "Unmatch…" not in menu["actions"]
        dismiss()
    choose_from_bottom("Add to Queue")
    client.wait(lambda s: s["queued_videos"] == 1, "restore queue after profile switch")

    client.command("fixture_watchlist", items=[saved], show=True)
    for x, kind in [(458, "Show"), (370, "Movie"), (310, None)]:
        client.command("click", x=x, y=130)
        client.wait(lambda s: s["watchlist_filter"] == kind, f"filter {kind}")
    client.command("secondary_click", x=350, y=265)
    menu_with("Remove from Watchlist")
    # Change the action under a keyboard selection between focus and Enter.
    client.command("key", key="down")
    client.command("key", key="down")
    client.command("fixture_watchlist", items=[dict(saved, in_watchlist=False)])
    menu_with("Add to Watchlist")
    client.command("key", key="enter")
    assert client.state()["media_menu"], "Enter activated the replacement command"
    client.command("fixture_watchlist", items=[], failed=True)
    assert "Retry Watchlist" not in menu_with("Add to Watchlist")["actions"]
    client.command("fixture_watchlist", items=[])
    dismiss()
    client.command("home")
    client.command("secondary_click", x=366, y=209)
    assert "Remove from Watchlist" not in menu_with("Add to Watchlist")["actions"]
    dismiss()

    # Insert another member first in Explore's order, then disconnect it.
    # The remaining member's read fails through the disabled HTTPS proxy.
    client.command("fixture_server", server=dict(connection, name="A first member"))
    client.wait(lambda s: s["server_count"] == 2, "two Watchlist members")
    client.command("fixture_watchlist", items=[dict(saved, id="shared")])
    client.command("fixture_disconnect")
    client.wait(lambda s: s["server_count"] == 1 and s["continue_watching"], "member promoted")
    client.command("secondary_click", x=366, y=209)
    assert "Remove from Watchlist" not in menu_with("Retry Watchlist")["actions"]
    client.command("fixture_watchlist", items=[])
    assert "Remove from Watchlist" not in menu_with("Add to Watchlist")["actions"]
    return client


def exercise_native_open(client, server, root):
    # A successful metadata read followed by a real libmpv demux failure.
    client.command("key", key="escape")
    server.stream = b"invalid media"
    client.command("play_queued")
    assert server.stream_requested.wait(10), "Playback never reached libmpv"
    failed = client.wait(lambda s: "Playback failed" in (s["error_banner"] or ""), "load error")
    assert failed["queued_videos"] == 1 and not failed["has_active_video"]

    clip = root / "queue.mp4"
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                    "color=c=red:s=64x64:r=10:d=6", "-c:v", "libx264",
                    "-movflags", "+faststart", str(clip)], check=True)
    server.stream = clip.read_bytes()
    client.command("play_queued")
    opened = client.wait(lambda s: s["has_active_video"], "queued retry")
    assert opened["queued_videos"] == 0 and opened["error_banner"] is None

    # A bad queued item must not consume the only opportunity to advance at EOF.
    client.command("fixture_queue_next", queued="43", successor="44")
    assert server.invalid_requested.wait(15), "EOF did not try the queued title"
    advanced = client.wait(lambda s: s["playback"]["item_id"] == "44"
                           and s["playback"]["position_ms"] > 0, "playing session successor")
    assert advanced["queued_videos"] == 1 and "Playback failed" in advanced["error_banner"]

    # Without a successor, retain the completed title and its final frame.
    server.invalid_requested.clear()
    client.command("fixture_queue_next", queued="43")
    assert server.invalid_requested.wait(15), "Second EOF did not try the queued title"
    ended = client.wait(lambda s: not s["playback"]["transitioning"], "completed rollback")
    assert ended["queued_videos"] == 2
    video = ended["playback"]
    assert video["item_id"] == "44" and video["renderer"] == advanced["playback"]["renderer"]
    assert video["position_ms"] >= 5500 and not video["is_playing"], video
    # An explicit mid-video retry must resume the original title at its clock.
    client.command("switch_media", item_id="42")
    playing = client.wait(lambda s: s["playback"]["item_id"] == "42"
                          and s["playback"]["position_ms"] >= 1500, "mid-video playback")
    server.invalid_requested.clear()
    client.command("play_queued")
    assert server.invalid_requested.wait(10), "Explicit retry never reached libmpv"
    resumed = client.wait(lambda s: not s["playback"]["transitioning"]
                          and s["playback"]["confirmed_position_ms"] is not None
                          and s["playback"]["is_playing"], "mid-video rollback")
    assert resumed["playback"]["item_id"] == "42" and resumed["queued_videos"] == 2
    assert resumed["playback"]["renderer"] == playing["playback"]["renderer"]
    before = playing["playback"]["position_ms"]
    after = resumed["playback"]["confirmed_position_ms"]
    assert after >= before - 200, (before, after)

    # The two titles have distinct URLs. Check the actual libmpv source,
    # including while the replacement is still waiting for its first bytes.
    for action, remaining in [("remove_queued", 2), ("clear_queue", 0)]:
        client.command("fixture_queue_next", queued="44")
        server.stream_requested.clear()
        server.allow_stream.clear()
        try:
            client.command("play_queued")
            assert server.stream_requested.wait(10), "Queued open never reached libmpv"
            paused = client.state()["playback"]
            assert paused["transitioning"] and paused["native_stream_matches"], paused
            client.command(action)
            cancelled = client.wait(lambda s: not s["playback"]["transitioning"]
                                    and s["playback"]["is_playing"]
                                    and (s["playback"]["confirmed_position_ms"] or 0) > paused["position_ms"],
                                    f"{action} during native open")
        finally:
            server.allow_stream.set()
        video = cancelled["playback"]
        assert video["item_id"] == "42" and cancelled["queued_videos"] == remaining
        assert video["native_stream_matches"] and video["renderer"] == playing["playback"]["renderer"]

    # Hold metadata, before the queued player's native open even exists.
    server.blocked_detail = "/library/metadata/44"
    for action in ("remove_queued", "clear_queue"):
        client.command("fixture_queue_next", queued="44")
        server.detail_requested.clear()
        server.stream_requested.clear()
        server.allow_detail.clear()
        try:
            client.command("play_queued")
            assert server.detail_requested.wait(5), "Queued metadata was never requested"
            paused = client.state()["playback"]
            assert paused["transitioning"] and paused["item_id"] == "42"
            client.command(action)
            resumed = client.wait(lambda s: not s["playback"]["transitioning"]
                                  and s["playback"]["is_playing"]
                                  and s["playback"]["position_ms"] > paused["position_ms"],
                                  f"{action} before metadata arrives", timeout=3)
            assert resumed["queued_videos"] == 0
            assert resumed["playback"]["renderer"] == playing["playback"]["renderer"]
        finally:
            server.allow_detail.set()
        assert not server.stream_requested.wait(.3), "Cancelled metadata started a player"
        assert client.state()["playback"]["item_id"] == "42"
    client.command("close_video")
    print("Native retry, EOF continuation, rollback and queue cancellation passed")


def main():
    binary = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/cinlum").resolve()
    os.environ.update(VELORRA_WINDOW_SIZE="1150x760", VELORRA_BACKGROUND="1",
                      HTTPS_PROXY="http://127.0.0.1:1", NO_PROXY="127.0.0.1,localhost")
    with ThreadingHTTPServer(("127.0.0.1", 0), PlexFixture) as server:
        server.extra_rows = 0
        server.stream = None
        server.stream_requested = threading.Event()
        server.allow_stream = threading.Event()
        server.allow_stream.set()
        server.invalid_requested = threading.Event()
        server.unavailable = None
        server.writes = []
        server.detail_title = "Menu Fixture"
        server.detail_guid = "plex://movie/testfixture"
        server.match_title = "Matched Film"
        server.match_guid = "plex://movie/movie"
        server.library_requested = threading.Event()
        server.detail_requested = threading.Event()
        server.blocked_detail = "/library/metadata/42"
        server.allow_detail = threading.Event()
        server.allow_detail.set()
        server.match_applied = threading.Event()
        server.allow_reply = threading.Event()
        server.allow_reply.set()
        server.fail_reply = False
        server.fail_before_match = False
        server.reject_match = False
        server.defer_match = False
        server.match_requested = threading.Event()
        server.allow_match = threading.Event()
        server.allow_match.set()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory(prefix="cinlum-menu-", dir="/tmp") as root:
            with ExitStack() as cleanup:
                cleanup.callback(server.shutdown)

                def launch(name):
                    client = Client(binary, Path(root), name, data_dir=Path(root) / "data")
                    cleanup.callback(client.close)
                    return client

                scroll = Client(binary, Path(root), "scroll")
                try:
                    exercise_scroll(scroll, server)
                finally:
                    scroll.close()
                    server.extra_rows = 0
                client = exercise(launch, server)
                if "--native" in sys.argv[2:]:
                    exercise_native_open(client, server, Path(root))
    print("Desktop menu, queue and Watchlist passed")


if __name__ == "__main__":
    main()
