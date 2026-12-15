use gpui::{AnyElement, ClipboardItem, Context, SharedString, div, prelude::*, px, rgba};

use crate::app::CinlumApp;
use crate::theme::Palette;
use crate::views::{
    badge_pill, danger_button, icon_only_button, primary_icon_button, secondary_button,
    secondary_icon_button, toggle_switch,
};

#[derive(Clone, PartialEq, Eq)]
struct RoomControls {
    relay: String,
    code: String,
    peer: String,
    connected: bool,
    host: bool,
    locked: bool,
    shared: bool,
}

impl RoomControls {
    fn from_room(room: &cinlum_core::WatchTogetherRoomState) -> Self {
        Self {
            relay: room.relay_url.clone(),
            code: room.room_code.clone(),
            peer: room.self_peer_id.clone(),
            connected: room.is_connected,
            host: room.is_host,
            locked: room.is_locked,
            shared: room.shared_control,
        }
    }

    fn current(&self, app: &mut CinlumApp, cx: &mut Context<CinlumApp>) -> bool {
        if app.engine.wt_state().as_ref().map(Self::from_room).as_ref() == Some(self) {
            return true;
        }
        app.sync_wt_state(cx);
        false
    }
}

#[test]
fn room_controls_expire_on_role_reconnect_room_or_toggle_changes() {
    let room: cinlum_core::WatchTogetherRoomState = serde_json::from_value(serde_json::json!({
        "room_code":"ABCDEF","formatted_code":"ABC-DEF","relay_name":"test","relay_url":"ws://test",
        "self_peer_id":"host","is_connected":true,"is_host":true,"can_control":true,
        "shared_control":false,"is_locked":false,"phase":"playing","playback_rate":1.0,
        "local_offset_ms":0,"current_duration_ms":0,"participants":[],"is_playing":true,"position_ms":0
    })).unwrap();
    let captured = RoomControls::from_room(&room);
    let mut current = room.clone();
    current.position_ms += 1;
    assert!(captured == RoomControls::from_room(&current));
    let changes: &[fn(&mut cinlum_core::WatchTogetherRoomState)] = &[
        |r| r.is_host = false,
        |r| r.is_connected = false,
        |r| r.room_code.push('1'),
        |r| r.relay_url.push('1'),
        |r| r.self_peer_id.push('1'),
        |r| r.is_locked = true,
        |r| r.shared_control = true,
    ];
    for change in changes {
        let mut current = room.clone();
        change(&mut current);
        assert!(captured != RoomControls::from_room(&current));
    }
}

pub fn render_watch_together(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let mut page = div()
        .id("wt-scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(super::PAGE_INSET))
        .pt(px(super::PAGE_TOP_PADDING))
        .flex()
        .flex_col()
        .gap(px(22.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(super::page_title("Open Watch Party", p))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text_muted)
                        .child("Watch movies and shows in sync with friends on Cinlum or any Open Watch Party app."),
                ),
        );

    if let Some(item) = &this.party_selection {
        let item = item.clone();
        let host = this
            .secondary
            .wt_state
            .as_ref()
            .filter(|room| room.is_connected && room.is_host && room.can_control)
            .map(|room| {
                (
                    RoomControls::from_room(room),
                    crate::state::RoomMedia::from_room(room),
                )
            });
        page = page.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .rounded_lg()
                .p_3()
                .bg(p.surface)
                .child(super::icon_svg("icons/film.svg", 18., p.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(item.title.clone())),
                )
                .when(host.is_none(), |el| {
                    el.child(
                        div()
                            .text_sm()
                            .text_color(p.text_muted)
                            .child("Host a room to play this title."),
                    )
                })
                .when_some(host, |el, (host, target)| {
                    el.child(primary_icon_button(
                        "party-play",
                        Some("icons/play.svg"),
                        "Play Together",
                        p,
                        move |app, window, cx| {
                            if host.current(app, cx) {
                                app.party_selection = None;
                                app.play_together(item.clone(), target.clone(), window, cx);
                            }
                        },
                        cx,
                    ))
                })
                .child(icon_only_button(
                    "party-clear",
                    "icons/x.svg",
                    p,
                    |app, _, cx| {
                        app.party_selection = None;
                        cx.notify()
                    },
                    cx,
                )),
        );
    }
    if let Some(room) = &this.secondary.wt_state {
        let controls = RoomControls::from_room(room);
        let lock = controls.clone();
        let control = controls.clone();
        let code_copy = room.room_code.clone();
        let locked = room.is_locked;
        let allow_all = room.shared_control;
        let is_host = room.is_host && room.is_connected;
        let room_clone = room.clone();

        let participants: Vec<AnyElement> = room
            .participants
            .iter()
            .map(|peer| {
                let transfer = controls.clone();
                let kick = controls.clone();
                let peer_id = peer.peer_id.clone();
                let peer_id_kick = peer.peer_id.clone();
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(peer.display_name.clone())),
                            )
                            .when(peer.is_host, |el| {
                                el.child(badge_pill("HOST", p.accent, p.accent_text))
                            })
                            .child(badge_pill(
                                peer.player_state.to_uppercase(),
                                p.elevated,
                                p.text_muted,
                            )),
                    )
                    .when(is_host && !peer.is_host, |el| {
                        el.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(secondary_button(
                                    SharedString::from(format!("wt-xfer-{}", peer.peer_id)),
                                    "Make Host",
                                    p,
                                    move |app, _, cx| {
                                        if !transfer.current(app, cx) {
                                            return;
                                        }
                                        app.engine.wt_transfer_host(peer_id.clone());
                                        app.sync_wt_state(cx);
                                    },
                                    cx,
                                ))
                                .child(danger_button(
                                    SharedString::from(format!("wt-kick-{}", peer.peer_id)),
                                    "Kick",
                                    p,
                                    move |app, _, cx| {
                                        if !kick.current(app, cx) {
                                            return;
                                        }
                                        app.engine.wt_kick_participant(peer_id_kick.clone());
                                        app.sync_wt_state(cx);
                                    },
                                    cx,
                                )),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        page = page.child(
            div()
                .p(px(22.0))
                .rounded(px(14.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border_strong)
                .flex()
                .flex_col()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .text_size(px(22.0))
                                        .font_weight(gpui::FontWeight::EXTRA_BOLD)
                                        .text_color(crate::theme::accent_ink(p))
                                        .child(SharedString::from(room.room_code.clone())),
                                )
                                .child(badge_pill(
                                    if room.is_connected {
                                        "CONNECTED"
                                    } else {
                                        "DISCONNECTED"
                                    },
                                    if room.is_connected {
                                        rgba(0x22C55E28)
                                    } else {
                                        rgba(0xF59E0B28)
                                    },
                                    if room.is_connected {
                                        p.success
                                    } else {
                                        p.warning
                                    },
                                ))
                                .when(locked, |el| {
                                    el.child(badge_pill("LOCKED", rgba(0xEF444428), p.danger))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(secondary_icon_button(
                                    "wt-copy-code",
                                    Some("icons/copy.svg"),
                                    "Copy Code",
                                    p,
                                    move |app, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_copy.clone(),
                                        ));
                                        app.toast = Some("Copied Watch Party code".into());
                                        cx.notify();
                                    },
                                    cx,
                                ))
                                .when(is_host, |el| {
                                    el.child(secondary_icon_button(
                                        "wt-lock-toggle",
                                        Some("icons/lock.svg"),
                                        if locked { "Unlock" } else { "Lock" },
                                        p,
                                        move |app, _, cx| {
                                            if !lock.current(app, cx) {
                                                return;
                                            }
                                            app.engine.wt_toggle_lock(!locked);
                                            app.sync_wt_state(cx);
                                        },
                                        cx,
                                    ))
                                    .child(secondary_button(
                                        "wt-ctrl-toggle",
                                        if allow_all {
                                            "Control: Everyone"
                                        } else {
                                            "Control: Host Only"
                                        },
                                        p,
                                        move |app, _, cx| {
                                            if !control.current(app, cx) {
                                                return;
                                            }
                                            app.engine.wt_set_shared_control(!allow_all);
                                            app.sync_wt_state(cx);
                                        },
                                        cx,
                                    ))
                                })
                                .child(danger_button(
                                    "wt-leave-btn",
                                    if is_host { "End Party" } else { "Leave Room" },
                                    p,
                                    move |app, _, cx| {
                                        if !controls.current(app, cx) {
                                            return;
                                        }
                                        app.leave_room(is_host, cx);
                                    },
                                    cx,
                                )),
                        ),
                )
                .when_some(
                    crate::state::RoomMedia::available(room).then(|| {
                        room.current_title
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| "Untitled".into())
                    }),
                    |el, title| {
                        el.child(
                            div()
                                .p(px(12.0))
                                .rounded(px(10.0))
                                .bg(p.elevated)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(SharedString::from(format!("Room Media: {title}"))),
                                )
                                .child(primary_icon_button(
                                    "wt-open-media",
                                    Some("icons/play.svg"),
                                    "Watch Together",
                                    p,
                                    move |app, window, cx| {
                                        app.open_wt_room_media(room_clone.clone(), window, cx)
                                    },
                                    cx,
                                )),
                        )
                    },
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(p.text_subtle)
                                .child(SharedString::from(format!(
                                    "PARTICIPANTS ({})",
                                    room.participants.len()
                                ))),
                        )
                        .children(participants),
                ),
        );
    } else {
        // Two-card Host + Join layout
        page = page.child(
            div()
                .flex()
                .gap(px(20.0))
                .child(
                    div()
                        .flex_1()
                        .p(px(20.0))
                        .rounded(px(14.0))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border_strong)
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(p.text)
                                .child("Host a Room"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(p.text_muted)
                                .child("Automatically picks the fastest Open Watch Party relay (NA, EU, Asia) or your custom relay."),
                        )
                        .child(this.wt_display_name_input.clone())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(p.text)
                                        .child("Allow Everyone to Control Playback"),
                                )
                                .child(toggle_switch(
                                    "wt-allow-all-toggle",
                                    this.wt_allow_everyone,
                                    p,
                                    |app, _, cx| {
                                        app.wt_allow_everyone = !app.wt_allow_everyone;
                                        cx.notify();
                                    },
                                    cx,
                                )),
                        )
                        .child(primary_icon_button(
                            "wt-create-room-btn",
                            Some("icons/plus.svg"),
                            if this.secondary.creating_room() { "Creating…" } else { "Create Watch Party" },
                            p,
                            |app, _, cx| app.wt_create_room(cx),
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .p(px(20.0))
                        .rounded(px(14.0))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border_strong)
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(p.text)
                                .child("Join a Room"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(p.text_muted)
                                .child("Enter a 6-character code (like K7M-Q2X) shared by a friend."),
                        )
                        .child(this.wt_room_code_input.clone())
                        .child(primary_icon_button(
                            "wt-join-room-btn",
                            Some("icons/users.svg"),
                            if this.secondary.pending_join().is_some() { "Joining…" } else { "Join Room" },
                            p,
                            |app, window, cx| app.wt_join_room(None, window, cx),
                            cx,
                        )),
                ),
        );

        if this.secondary.room_history_failed {
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_color(p.warning)
                            .child("Could not refresh Recent Rooms."),
                    )
                    .child(secondary_button(
                        "retry-rooms",
                        "Retry",
                        p,
                        |app, _, cx| app.sync_wt_state(cx),
                        cx,
                    )),
            );
        }
        if !this.secondary.wt_recent.is_empty() {
            let recent_rows: Vec<AnyElement> = this
                .secondary
                .wt_recent
                .iter()
                .map(|r| {
                    let code = r.code.clone();
                    let relay = r.relay_url.clone();
                    let code_del = r.code.clone();
                    let relay_del = r.relay_url.clone();
                    let profile = this.active_profile.as_ref().map(|p| p.id.as_str());
                    let key = recent_room_key(profile, &r.code, r.relay_url.as_deref());
                    div()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(crate::theme::accent_ink(p))
                                        .child(SharedString::from(r.formatted_code.clone())),
                                )
                                .child(
                                    div().text_size(px(12.5)).text_color(p.text_muted).child(
                                        SharedString::from(relay_label(r.relay_url.as_deref())),
                                    ),
                                )
                                .when_some(
                                    this.secondary.room_removal_errors.get(&key),
                                    |el, error| {
                                        el.child(
                                            div()
                                                .text_color(p.text_muted)
                                                .child(SharedString::from(error.clone())),
                                        )
                                    },
                                )
                                .when_some(r.last_title.clone(), |el, t| {
                                    el.child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(p.text_muted)
                                            .child(SharedString::from(t)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(secondary_button(
                                    SharedString::from(format!("wt-rejoin-{key}")),
                                    if this.secondary.room_request.as_ref().is_some_and(|request| {
                                        request.matches_row(&code, relay.as_deref())
                                    }) {
                                        "Joining…"
                                    } else if relay.is_some() {
                                        "Rejoin"
                                    } else {
                                        "Rejoin on current relay"
                                    },
                                    p,
                                    move |app, window, cx| {
                                        app.join_on_relay(
                                            Some(code.clone()),
                                            relay.clone(),
                                            window,
                                            cx,
                                        )
                                    },
                                    cx,
                                ))
                                .child(icon_only_button(
                                    SharedString::from(format!("wt-delrec-{key}")),
                                    "icons/trash.svg",
                                    p,
                                    move |app, _, cx| {
                                        if let Err(error) = app.engine.wt_remove_recent_room(
                                            code_del.clone(),
                                            relay_del.clone(),
                                        ) {
                                            app.secondary.room_removal_errors.insert(
                                                key,
                                                format!("Could not remove recent room: {error}"),
                                            );
                                            cx.notify();
                                        } else {
                                            app.secondary.room_removal_errors.remove(&key);
                                            app.secondary
                                                .remove_room(&code_del, relay_del.as_deref());
                                            app.sync_wt_state(cx);
                                        }
                                    },
                                    cx,
                                )),
                        )
                        .into_any_element()
                })
                .collect();

            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(p.text)
                            .child("Recent Rooms"),
                    )
                    .children(recent_rows),
            );
        }
    }

    page.into_any_element()
}

// Use only the public origin and an opaque identifier for the destination.
// A room's position, title and code are independent of its saved relay.
fn relay_label(relay: Option<&str>) -> String {
    let Some(relay) = relay else {
        return "Current relay".into();
    };
    let origin = reqwest::Url::parse(relay)
        .ok()
        .filter(|url| matches!(url.scheme(), "ws" | "wss" | "http" | "https") && url.has_host())
        .map_or_else(
            || "Custom relay".into(),
            |url| url.origin().ascii_serialization(),
        );
    let alias = recent_room_key(None, "", Some(relay)) & 0xff_ffff_ffff;
    format!("{origin} · Relay {alias:010X}")
}

#[test]
fn relay_labels_distinguish_untitled_destinations_without_private_components() {
    let mut rows = [
        "wss://user:pass@relay.invalid:8443/path?q=hidden#fragment",
        "wss://relay.invalid:8443/other",
        "wss://second.invalid/ws",
    ];
    let labels = rows.map(|relay| relay_label(Some(relay)));
    let alias = labels[0]
        .strip_prefix("wss://relay.invalid:8443 · Relay ")
        .unwrap();
    assert_eq!(alias.len(), 10);
    assert!(alias.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(labels[0], labels[1]);
    rows.reverse();
    assert_eq!(
        rows.map(|relay| relay_label(Some(relay))),
        [labels[2].clone(), labels[1].clone(), labels[0].clone()]
    );
    assert_eq!(relay_label(None), "Current relay");
}

fn recent_room_key(profile: Option<&str>, code: &str, relay: Option<&str>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (profile, code, relay).hash(&mut hasher);
    hasher.finish()
}

#[test]
fn recent_room_controls_distinguish_relays_profiles_and_legacy_rows() {
    let key = |profile, relay| recent_room_key(Some(profile), "ABCDEF", relay);
    let first = key("one", Some("relay-a"));
    assert_ne!(first, key("one", Some("relay-b")));
    assert_ne!(first, key("one", None));
    assert_ne!(first, key("two", Some("relay-a")));
}
