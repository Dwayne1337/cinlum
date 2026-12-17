use std::collections::HashSet;

use cinlum_core::{AdminActiveSession, AdminDashboardSnapshot, ProgressOwner};
use gpui::{
    AnyElement, Context, ImageSource, ObjectFit, SharedString, div, img, prelude::*, px, rgba,
};

use crate::app::CinlumApp;
use crate::state::{ActiveModal, AdminTab};
use crate::theme::{Palette, format_duration_ms, relative_time_label};
use crate::views::{
    badge_pill, danger_icon_button, icon_only_button, icon_svg, primary_icon_button,
    secondary_button, secondary_icon_button,
};

pub fn render_admin(
    this: &CinlumApp,
    server_id: &str,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    if !this.can_manage_server(server_id) {
        return super::settings::render_settings(this, p, cx);
    }

    let snap = this
        .secondary
        .admin_snapshot
        .as_ref()
        .filter(|s| s.server_id == server_id);
    // Keep local observations out of the server snapshot and its management actions.
    let local = snap.and_then(|s| local_video_session(this, s));
    let stream_count = snap.map_or(0, |s| s.active_sessions.len()) + usize::from(local.is_some());
    let owner = cx.entity().downgrade();
    let refresh_owner = owner.clone();

    let np_count = stream_count.to_string();
    let prof_count = snap.map(|s| s.users.len()).unwrap_or(0).to_string();
    let lib_count = snap.map(|s| s.libraries.len()).unwrap_or(0).to_string();

    let admin_tabs = velorra::Tabs::new("admin-nav", this.admin_tab)
        .segmented()
        .palette(p)
        .items([
            velorra::TabItem::new(AdminTab::NowPlaying, "Now Playing").badge(np_count),
            velorra::TabItem::new(AdminTab::Profiles, "Profiles").badge(prof_count),
            velorra::TabItem::new(AdminTab::Libraries, "Libraries").badge(lib_count),
            velorra::TabItem::new(AdminTab::History, "Watch History"),
        ])
        .on_change(move |&tab, _, cx| {
            let _ = owner.update(cx, |app, cx| {
                app.admin_tab = tab;
                // Other tabs depend on the complete dashboard, including share permissions.
                app.load_admin_dashboard(tab == AdminTab::NowPlaying, cx);
                cx.notify();
            });
        });

    let mut page = div()
        .size_full()
        .flex()
        .flex_col()
        // Header bar
        .child(
            div()
                .w_full()
                .px(px(super::PAGE_INSET))
                .pt(px(super::PAGE_TOP_PADDING))
                .pb(px(16.0))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(secondary_icon_button(
                    "controls-back",
                    Some("icons/chevron-left.svg"),
                    "Servers",
                    p,
                    |app, _, cx| {
                        app.settings_tab = crate::state::SettingsTab::Servers;
                        app.navigate_back(cx);
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(super::page_title("Server Controls", p))
                        .when_some(snap, |el, s| {
                            el.child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                                SharedString::from(format!(
                                    "{} • {} active stream{} • {} profiles",
                                    s.server_name,
                                    stream_count,
                                    if stream_count == 1 { "" } else { "s" },
                                    s.users.len()
                                )),
                            ))
                        }),
                )
                .child(
                    div().flex().items_center().gap_2().child(admin_tabs).child(
                        velorra::Button::icon_only(
                            "admin-refresh-btn",
                            velorra::IconName::RefreshCw,
                        )
                        .palette(p)
                        .tooltip("Refresh dashboard")
                        .on_click(move |_, _, cx| {
                            let _ = refresh_owner.update(cx, |app, cx| {
                                app.load_admin_dashboard(false, cx);
                            });
                        }),
                    ),
                ),
        );

    let mut body = div()
        .w_full()
        .p(px(super::PAGE_INSET))
        .flex()
        .flex_col()
        .gap(px(20.0));

    if let Some(status) = &this.secondary.admin_status {
        body = body.child(
            div()
                .p(px(12.0))
                .rounded(px(10.0))
                .bg(rgba(0x22C55E22))
                .border_1()
                .border_color(rgba(0x22C55E55))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.success)
                        .child(SharedString::from(status.clone())),
                )
                .child(icon_only_button(
                    "admin-dismiss-status",
                    "icons/x.svg",
                    p,
                    |app, _, cx| {
                        app.secondary.admin_status = None;
                        cx.notify();
                    },
                    cx,
                )),
        );
    }

    let session_error = this
        .secondary
        .admin_refresh
        .error
        .as_ref()
        .filter(|_| this.admin_tab == AdminTab::NowPlaying);
    if let Some(err) = this.secondary.admin_error.as_ref().or(session_error) {
        body = body.child(
            div()
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(rgba(0xEF444420))
                .border_1()
                .border_color(rgba(0xEF444455))
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.danger)
                        .child(SharedString::from(err.clone())),
                )
                .child(secondary_button(
                    "admin-retry-err",
                    "Try Again",
                    p,
                    |app, _, cx| app.load_admin_dashboard(false, cx),
                    cx,
                )),
        );
    }

    if this.secondary.admin_refresh.loading() && snap.is_none() {
        body = body.child(
            div()
                .py(px(64.0))
                .w_full()
                .flex()
                .justify_center()
                .text_color(p.text_muted)
                .child("Loading server controls…"),
        );
    } else if let Some(s) = snap {
        body = match this.admin_tab {
            AdminTab::NowPlaying => body.child(render_now_playing(this, s, local.as_ref(), p, cx)),
            AdminTab::Profiles => body.child(render_profiles(this, s, p, cx)),
            AdminTab::Libraries => body.child(render_libraries(this, s, p, cx)),
            AdminTab::History => body.child(render_history(this, s, p, cx)),
        };
    }

    page = page.child(velorra::scroll_area(
        "admin-scroll",
        &this.page_scroll,
        &this.page_scrollbar,
        body.into_any_element(),
        p,
        cx,
    ));
    page.into_any_element()
}

fn local_video_session(
    this: &CinlumApp,
    snap: &AdminDashboardSnapshot,
) -> Option<AdminActiveSession> {
    let v = this.active_video.as_ref()?;
    let profile = this.active_profile.as_ref()?;
    let owner = v.session.progress_owner.as_ref()?;
    let server = this.servers.iter().find(|s| s.id == snap.server_id)?;
    if this.profile_loading
        || owner.profile_id != profile.id
        || owner != &ProgressOwner::from(server)
        || v.item.server_id != snap.server_id
        || v.session.is_offline
        || v.player.is_none()
        || v.ended_notified
        || v.transitioning
        || v.error.is_some()
        || snap
            .active_sessions
            .iter()
            .any(|s| s.item_id == v.item.id && s.current_client != Some(false))
    {
        return None;
    }
    let position = v.confirmed_ms?;
    Some(AdminActiveSession {
        current_client: Some(true),
        session_id: String::new(),
        item_id: v.item.id.clone(),
        title: v.item.title.clone(),
        subtitle: v.item.subtitle.clone(),
        library_title: v
            .item
            .library_title
            .clone()
            .or_else(|| v.detail.as_ref()?.item.library_title.clone()),
        user_name: profile.name.clone(),
        user_thumb: None,
        thumb_url: v.item.thumb_url.clone(),
        player_name: "Cinlum".into(),
        player_platform: "This device".into(),
        player_state: if v.is_buffering {
            "buffering"
        } else if v.is_playing {
            "playing"
        } else {
            "paused"
        }
        .into(),
        view_offset_ms: position,
        duration_ms: v.duration_ms,
        is_transcoding: !v.session.is_direct_play,
        video_decision: String::new(),
        audio_decision: String::new(),
        bandwidth_kbps: 0,
        location: String::new(),
    })
}

fn render_now_playing(
    this: &CinlumApp,
    snap: &AdminDashboardSnapshot,
    local: Option<&AdminActiveSession>,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let sessions = snap.active_sessions.iter().chain(local);
    let count = sessions.clone().count();
    let total_bw = sessions.clone().map(|s| s.bandwidth_kbps).sum::<i64>() as f64 / 1000.0;
    let transcode_count = sessions.clone().filter(|s| s.is_transcoding).count();
    let direct_count = count - transcode_count;

    let mut col = div().flex_none().flex().flex_col().gap(px(20.0)).child(
        div()
            .flex_none()
            .flex()
            .gap(px(14.0))
            .child(stat_tile("Active Streams", count.to_string(), p.accent, p))
            .child(stat_tile(
                "Direct Play",
                format!("{direct_count}"),
                p.success,
                p,
            ))
            .child(stat_tile(
                "Transcoding",
                format!("{transcode_count}"),
                p.warning,
                p,
            ))
            .child(stat_tile(
                "Bandwidth",
                format!("{total_bw:.1} Mbps"),
                p.info,
                p,
            )),
    );

    if count == 0
        && (this.secondary.admin_refresh.error.is_some() || this.secondary.admin_error.is_some())
    {
        return col.into_any_element();
    }
    if count == 0 {
        col = col.child(
            div()
                .p(px(40.0))
                .rounded(px(14.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(icon_svg("icons/shield.svg", 32.0, p.text_subtle))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("Nobody Is Watching Right Now"),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text_muted)
                        .child("Live streams, playback quality, bandwidth, and Stop Stream controls appear here automatically."),
                ),
        );
    } else {
        for (index, s) in sessions.enumerate() {
            let is_local = index == snap.active_sessions.len();
            let thumb = s
                .thumb_url
                .as_deref()
                .and_then(|u| this.image_for_url(u, cx));
            let progress = if s.duration_ms > 0 {
                (s.view_offset_ms as f32 / s.duration_ms as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let srv_id = snap.server_id.clone();
            let sess_id = s.session_id.clone();
            let uname = s.user_name.clone();
            let title = s.title.clone();

            col = col.child(
                div()
                    .p(px(16.0))
                    .rounded(px(14.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border_strong)
                    .flex()
                    .gap(px(16.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .h(px(96.0))
                            .rounded(px(8.0))
                            .overflow_hidden()
                            .bg(p.elevated)
                            .child(match thumb {
                                Some(img_arc) => img(ImageSource::Render(img_arc))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .into_any_element(),
                                None => div().size_full().into_any_element(),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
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
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(crate::theme::accent_ink(p))
                                                    .child(SharedString::from(s.user_name.clone())),
                                            )
                                            .child(badge_pill(
                                                s.player_state.to_uppercase(),
                                                if s.player_state == "playing" {
                                                    rgba(0x22C55E28)
                                                } else {
                                                    rgba(0xF59E0B28)
                                                },
                                                if s.player_state == "playing" {
                                                    p.success
                                                } else {
                                                    p.warning
                                                },
                                            ))
                                            .child(badge_pill(
                                                if s.is_transcoding {
                                                    "TRANSCODE"
                                                } else {
                                                    "DIRECT PLAY"
                                                },
                                                p.elevated,
                                                p.text,
                                            ))
                                            .when(s.bandwidth_kbps > 0, |el| {
                                                el.child(badge_pill(
                                                    format!(
                                                        "{:.1} Mbps • {}",
                                                        s.bandwidth_kbps as f64 / 1000.0,
                                                        s.location.to_uppercase()
                                                    ),
                                                    p.elevated,
                                                    p.text_muted,
                                                ))
                                            }),
                                    )
                                    .when(!s.session_id.is_empty(), |el| {
                                        el.child(danger_icon_button(
                                            SharedString::from(format!(
                                                "stop-sess-{}",
                                                s.session_id
                                            )),
                                            Some("icons/stop-circle.svg"),
                                            "Stop Stream",
                                            p,
                                            move |app, _, cx| {
                                                app.modal =
                                                    Some(ActiveModal::ConfirmTerminateSession {
                                                        server_id: srv_id.clone(),
                                                        session_id: sess_id.clone(),
                                                        user_name: uname.clone(),
                                                        title: title.clone(),
                                                    });
                                                cx.notify();
                                            },
                                            cx,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(15.5))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(s.title.clone())),
                            )
                            .when_some(s.library_title.as_ref(), |el, library| {
                                el.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(p.text_muted)
                                        .child(format!("Library: {library}")),
                                )
                            })
                            .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                                if is_local {
                                    let proxy_off = this.servers.iter()
                                        .find(|server| server.id == snap.server_id)
                                        .and_then(|server| server.plex_timeline_proxy_key())
                                        .is_some_and(|key| this.settings.disabled_plex_timeline_proxies.contains(&key));
                                    if proxy_off {
                                        "Waiting for Plex • Progress uses Plex Direct only. Review proxy access in Settings → Servers.".to_owned()
                                    } else {
                                        "Cinlum on this device • Awaiting Plex confirmation".to_owned()
                                    }
                                } else {
                                    format!(
                                        "{} ({}) • Video: {} • Audio: {}",
                                        s.player_name,
                                        s.player_platform,
                                        s.video_decision,
                                        s.audio_decision
                                    )
                                },
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(p.elevated)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(progress))
                                                    .bg(p.accent),
                                            ),
                                    )
                                    .child(
                                        div().text_size(px(11.5)).text_color(p.text_subtle).child(
                                            SharedString::from(format!(
                                                "{} / {}",
                                                format_duration_ms(s.view_offset_ms),
                                                format_duration_ms(s.duration_ms)
                                            )),
                                        ),
                                    ),
                            ),
                    ),
            );
        }
    }

    if !snap.activities.is_empty() {
        let acts: Vec<AnyElement> = snap
            .activities
            .iter()
            .map(|a| {
                div()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(a.title.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(p.text_muted)
                                    .child(SharedString::from(format!("{:.0}%", a.progress))),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(5.0))
                            .rounded_full()
                            .bg(p.elevated)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative((a.progress as f32 / 100.0).clamp(0.0, 1.0)))
                                    .bg(p.accent),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.text_subtle)
                        .child("BACKGROUND SERVER ACTIVITIES"),
                )
                .children(acts),
        );
    }

    col.into_any_element()
}

fn new_profile_modal(
    server_id: String,
    sections: Option<Vec<cinlum_core::AdminSectionAccess>>,
) -> ActiveModal {
    ActiveModal::CreateManagedUser {
        server_id,
        sections,
        selected_sections: HashSet::new(),
    }
}

#[test]
fn first_profile_uses_cloud_sections_without_granting_default_access() {
    let sections = vec![cinlum_core::AdminSectionAccess {
        section_id: 501,
        section_key: "1".into(),
        title: "Movies".into(),
        kind: "movie".into(),
        is_shared: true,
    }];
    let ActiveModal::CreateManagedUser {
        sections,
        selected_sections,
        ..
    } = new_profile_modal("server".into(), Some(sections))
    else {
        unreachable!()
    };
    assert_eq!(sections.unwrap()[0].section_id, 501);
    assert!(selected_sections.is_empty());
}

#[test]
fn share_editor_requires_a_known_share_or_confirmed_absence() {
    let snap:AdminDashboardSnapshot = serde_json::from_value(serde_json::json!({
        "server_id":"s","server_name":"test","active_sessions":[],"activities":[],"recent_history":[],"libraries":[],"total_history_count":0,
        "shareable_sections_loaded":true, "shared_servers_loaded":false,
        "users":[{"user_id":"u","uuid":"","name":"User","username":"","is_admin":false,"is_managed":true,
        "is_restricted":true,"is_pin_protected":false,"all_libraries":false,"allow_sync":false,
        "allow_channels":false,"allow_tuners":false,"allow_camera_upload":false,"allow_subtitle_admin":false,
        "filter_movies":"","filter_television":"","filter_music":"","sections":[]}]
    })).unwrap();
    let mut data = crate::state::SecondaryData {
        admin_snapshot: Some(snap),
        ..Default::default()
    };
    assert!(!data.share_editable("s", "u", ""));
    data.admin_snapshot.as_mut().unwrap().shared_servers_loaded = true;
    assert!(data.share_editable("s", "u", ""));
    data.admin_snapshot.as_mut().unwrap().users[0].shared_server_id = Some("share".into());
    assert!(!data.share_editable("s", "u", ""));
    assert!(data.share_editable("s", "u", "share"));
    let sections = [1, 2].map(|id| cinlum_core::AdminSectionAccess {
        section_id: id,
        section_key: id.to_string(),
        title: id.to_string(),
        kind: "movie".into(),
        is_shared: true,
    });
    data.admin_snapshot.as_mut().unwrap().users[0].sections = sections.to_vec();
    let original = data.admin_snapshot.as_ref().unwrap().users[0].clone();
    data.admin_snapshot.as_mut().unwrap().users[0]
        .sections
        .reverse();
    assert!(data.share_unchanged("s", &original));
    let mut fresh = data.admin_snapshot.clone().unwrap();
    assert!(crate::state::SecondaryData::verify_share(fresh.clone(), "s", &original).is_ok());
    fresh.users[0].sections[0].is_shared = false;
    assert!(crate::state::SecondaryData::verify_share(fresh, "s", &original).is_err());
    assert!(
        data.share_unchanged("s", &original),
        "cached dashboard alone missed the revocation"
    );
    let access = ActiveModal::EditUserAccess {
        server_id: "s".into(),
        user: Box::new(original.clone()),
        enabled_sections: Default::default(),
        allow_sync: false,
        allow_channels: false,
        allow_tuners: false,
        allow_camera_upload: false,
        allow_subtitle_admin: false,
    };
    let pin = ActiveModal::ManageProfilePin {
        server_id: "s".into(),
        profile_uuid: "u".into(),
        name: "n".into(),
        protected: false,
        owner: false,
    };
    for modal in [access, pin] {
        let mut request = crate::state::Refresh::default();
        let write = request.start(1);
        assert!(!request.can_dismiss(Some(&modal), false));
        assert!(request.finish(write));
        assert!(request.can_dismiss(Some(&modal), false));
    }
    for silent in [true, false] {
        data.admin_snapshot.as_mut().unwrap().shareable_sections = sections.to_vec();
        let confirmed = data.admin_snapshot.clone();
        let mut modal = ActiveModal::CreateManagedUser {
            server_id: "s".into(),
            sections: Some(sections.to_vec()),
            selected_sections: HashSet::from([1, 3]),
        };
        data.dashboard_refresh_failed(silent, "Refresh failed");
        data.sync_profile_sections(Some(&mut modal));
        let stale = data.admin_snapshot.as_ref().unwrap();
        assert!(!stale.shareable_sections_loaded && stale.shareable_sections.is_empty());
        assert!(matches!(
            modal,
            ActiveModal::CreateManagedUser { sections: None, .. }
        ));
        assert_eq!(data.admin_error.is_none(), silent);
        assert_eq!(
            data.admin_snapshot.as_ref().unwrap().users[0]
                .sections
                .len(),
            2
        );
        assert!(!data.share_editable("s", "u", "share"));
        assert!(!data.share_unchanged("s", &original));
        data.admin_snapshot = confirmed;
        data.sync_profile_sections(Some(&mut modal));
        assert!(
            matches!(modal, ActiveModal::CreateManagedUser { sections: Some(_), selected_sections, .. }
            if selected_sections == HashSet::from([1]))
        );
        assert!(data.share_unchanged("s", &original));
    }
    data.admin_snapshot.as_mut().unwrap().users[0].sections[0].is_shared = false;
    assert!(!data.share_unchanged("s", &original));
    let current = &mut data.admin_snapshot.as_mut().unwrap().users[0];
    current.sections = sections.to_vec();
    current.allow_sync = true;
    assert!(!data.share_unchanged("s", &original));
    let current = &mut data.admin_snapshot.as_mut().unwrap().users[0];
    current.allow_sync = false;
    current.filter_movies = "restricted".into();
    assert!(!data.share_unchanged("s", &original));
    let snapshot = data.admin_snapshot.as_mut().unwrap();
    snapshot.users[0].shared_server_id = None;
    snapshot.shareable_sections = sections.to_vec();
    let mut first = snapshot.users[0].clone();
    for section in &mut first.sections {
        section.is_shared = false;
    }
    assert!(data.share_unchanged("s", &first));
    data.admin_snapshot
        .as_mut()
        .unwrap()
        .shareable_sections
        .pop();
    assert!(!data.share_unchanged("s", &first));
}

#[test]
fn missing_catalog_is_distinct_from_empty_and_creation_blocks_dismissal() {
    let failed = new_profile_modal("s".into(), None);
    let empty = new_profile_modal("s".into(), Some(vec![]));
    assert!(matches!(
        failed,
        ActiveModal::CreateManagedUser { sections: None, .. }
    ));
    assert!(matches!(
        empty,
        ActiveModal::CreateManagedUser {
            sections: Some(_),
            ..
        }
    ));
    let mut request = crate::state::Refresh::default();
    let id = request.start(1);
    assert!(!request.can_dismiss(Some(&empty), false));
    assert!(request.can_dismiss(Some(&ActiveModal::AddServer), false));
    assert!(request.finish(id));
    assert!(request.can_dismiss(Some(&empty), false));
}

fn render_profiles(
    this: &CinlumApp,
    snap: &AdminDashboardSnapshot,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let srv_id_create = snap.server_id.clone();
    let shareable = snap
        .shareable_sections_loaded
        .then(|| snap.shareable_sections.clone());

    let rows: Vec<AnyElement> = snap
        .users
        .iter()
        .map(|user| {
            let shared_cnt = user.sections.iter().filter(|s| s.is_shared).count();
            let total_cnt = user.sections.len();
            let thumb = this.avatar_for_url(
                &format!(
                    "plex-profile:{}",
                    if user.uuid.is_empty() {
                        &user.user_id
                    } else {
                        &user.uuid
                    }
                ),
                user.thumb_url.as_deref(),
                cx,
            );
            let mut user_edit = user.clone();
            let editable = this.secondary.share_editable(
                &snap.server_id,
                &user.user_id,
                user.shared_server_id.as_deref().unwrap_or_default(),
            );
            if editable && user_edit.shared_server_id.is_none() {
                user_edit.sections = snap.shareable_sections.clone();
                for section in &mut user_edit.sections {
                    section.is_shared = false;
                }
            }
            let srv_edit = snap.server_id.clone();
            let srv_del = snap.server_id.clone();
            let uid_del = user.user_id.clone();
            let uname_del = user.name.clone();
            let pin_user = user.clone();
            let pin_server = snap.server_id.clone();

            div()
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .w(px(42.0))
                                .h(px(42.0))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(p.elevated)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(match thumb {
                                    Some(img_arc) => img(ImageSource::Render(img_arc))
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .into_any_element(),
                                    None => div()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(crate::theme::accent_ink(p))
                                        .child(SharedString::from(
                                            user.name
                                                .chars()
                                                .next()
                                                .unwrap_or('U')
                                                .to_uppercase()
                                                .to_string(),
                                        ))
                                        .into_any_element(),
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(p.text)
                                                .child(SharedString::from(user.name.clone())),
                                        )
                                        .child(if user.is_admin {
                                            badge_pill("ADMIN", p.accent, p.accent_text)
                                        } else if user.is_managed {
                                            badge_pill("MANAGED", rgba(0x6366F130), p.info)
                                        } else {
                                            badge_pill("FRIEND", rgba(0x14B8A630), p.success)
                                        }),
                                )
                                .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                                    SharedString::from(if user.is_admin {
                                        "Full Owner Access • All Libraries".into()
                                    } else if !snap.shared_servers_loaded {
                                        "Library access could not be loaded".into()
                                    } else if total_cnt > 0 {
                                        format!("{shared_cnt} / {total_cnt} Libraries Shared")
                                    } else {
                                        "No library share configured".into()
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .when(user.is_managed || user.is_admin, |el| {
                            el.child(secondary_icon_button(
                                SharedString::from(format!("manage-pin-{}", user.user_id)),
                                Some("icons/lock.svg"),
                                if user.is_pin_protected {
                                    "Manage PIN"
                                } else {
                                    "Set PIN"
                                },
                                p,
                                move |app, _, cx| {
                                    app.dialog_request.start(0);
                                    app.profile_error = None;
                                    app.admin_pin_input.update(cx, |i, cx| i.set_value("", cx));
                                    app.admin_current_pin_input
                                        .update(cx, |i, cx| i.set_value("", cx));
                                    app.modal = Some(ActiveModal::ManageProfilePin {
                                        server_id: pin_server.clone(),
                                        profile_uuid: pin_user.uuid.clone(),
                                        name: pin_user.name.clone(),
                                        protected: pin_user.is_pin_protected,
                                        owner: pin_user.is_admin,
                                    });
                                    cx.notify();
                                },
                                cx,
                            ))
                        })
                        .when(!user.is_admin && editable, |r| {
                            r.child(secondary_icon_button(
                                SharedString::from(format!("edit-access-{}", user.user_id)),
                                Some("icons/sliders.svg"),
                                "Manage Libraries",
                                p,
                                move |app, _, cx| {
                                    app.dialog_request.start(0);
                                    app.profile_error = None;
                                    let enabled: HashSet<i64> = user_edit
                                        .sections
                                        .iter()
                                        .filter(|s| s.is_shared)
                                        .map(|s| s.section_id)
                                        .collect();
                                    app.admin_filter_movies_input.update(cx, |i, cx| {
                                        i.set_value(user_edit.filter_movies.clone(), cx)
                                    });
                                    app.admin_filter_tv_input.update(cx, |i, cx| {
                                        i.set_value(user_edit.filter_television.clone(), cx)
                                    });
                                    app.admin_filter_music_input.update(cx, |i, cx| {
                                        i.set_value(user_edit.filter_music.clone(), cx)
                                    });
                                    app.modal = Some(ActiveModal::EditUserAccess {
                                        server_id: srv_edit.clone(),
                                        // Preserve the initial Plex share default until edited.
                                        allow_sync: user_edit.shared_server_id.is_none()
                                            || user_edit.allow_sync,
                                        allow_channels: user_edit.allow_channels,
                                        allow_tuners: user_edit.allow_tuners,
                                        allow_camera_upload: user_edit.allow_camera_upload,
                                        allow_subtitle_admin: user_edit.allow_subtitle_admin,
                                        user: Box::new(user_edit.clone()),
                                        enabled_sections: enabled,
                                    });
                                    cx.notify();
                                },
                                cx,
                            ))
                        })
                        .when(!user.is_admin && user.is_managed, |r| {
                            r.child(danger_icon_button(
                                SharedString::from(format!("del-usr-{}", user.user_id)),
                                Some("icons/trash.svg"),
                                "Delete",
                                p,
                                move |app, _, cx| {
                                    app.modal = Some(ActiveModal::ConfirmDeleteManagedUser {
                                        server_id: srv_del.clone(),
                                        user_id: uid_del.clone(),
                                        name: uname_del.clone(),
                                    });
                                    cx.notify();
                                },
                                cx,
                            ))
                        }),
                )
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.text)
                        .child("Managed Profiles & Shared Friends"),
                )
                .child(primary_icon_button(
                    "admin-create-managed",
                    Some("icons/user-plus.svg"),
                    "Add Managed Profile",
                    p,
                    move |app, _, cx| {
                        app.dialog_request.start(0);
                        app.profile_error = None;
                        app.admin_pin_input.update(cx, |i, cx| i.set_value("", cx));
                        app.admin_new_user_input
                            .update(cx, |i, cx| i.set_value("", cx));
                        app.modal =
                            Some(new_profile_modal(srv_id_create.clone(), shareable.clone()));
                        cx.notify();
                    },
                    cx,
                )),
        )
        .when(
            !snap.shared_servers_loaded || !snap.shareable_sections_loaded,
            |el| {
                el.child(
                    div()
                        .flex()
                        .gap_3()
                        .items_center()
                        .text_color(p.warning)
                        .child(if !snap.shared_servers_loaded {
                            "Could not load library access. Retry before editing shares."
                        } else {
                            "Could not load shareable libraries. Retry before adding shares."
                        })
                        .child(secondary_button(
                            "retry-plex-libraries",
                            "Retry",
                            p,
                            |app, _, cx| app.load_admin_dashboard(false, cx),
                            cx,
                        )),
                )
            },
        )
        .children(rows)
        .into_any_element()
}

fn render_libraries(
    this: &CinlumApp,
    snap: &AdminDashboardSnapshot,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let busy = this.secondary.admin_busy_action.as_deref();
    let srv_opt = snap.server_id.clone();
    let srv_clean = snap.server_id.clone();

    let lib_rows: Vec<AnyElement> = snap
        .libraries
        .iter()
        .map(|lib| {
            let sid1 = snap.server_id.clone();
            let lid1 = lib.id.clone();
            let title1 = lib.title.clone();
            let sid2 = snap.server_id.clone();
            let lid2 = lib.id.clone();
            let title2 = lib.title.clone();
            let sid3 = snap.server_id.clone();
            let lid3 = lib.id.clone();
            let title3 = lib.title.clone();

            div()
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(SharedString::from(lib.title.clone())),
                        )
                        .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                            SharedString::from(format!("Section #{} • {:?}", lib.id, lib.kind)),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(secondary_button(
                            SharedString::from(format!("scan-{}", lib.id)),
                            "Scan Files",
                            p,
                            move |app, _, cx| {
                                app.admin_scan_library(
                                    sid1.clone(),
                                    lid1.clone(),
                                    false,
                                    title1.clone(),
                                    cx,
                                );
                            },
                            cx,
                        ))
                        .child(secondary_button(
                            SharedString::from(format!("meta-{}", lib.id)),
                            "Refresh Metadata",
                            p,
                            move |app, _, cx| {
                                app.admin_scan_library(
                                    sid2.clone(),
                                    lid2.clone(),
                                    true,
                                    title2.clone(),
                                    cx,
                                );
                            },
                            cx,
                        ))
                        .child(secondary_button(
                            SharedString::from(format!("trash-{}", lib.id)),
                            "Empty Trash",
                            p,
                            move |app, _, cx| {
                                app.modal = Some(ActiveModal::ConfirmEmptyTrash {
                                    server_id: sid3.clone(),
                                    library_id: lid3.clone(),
                                    title: title3.clone(),
                                });
                                cx.notify();
                            },
                            cx,
                        )),
                )
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .p(px(16.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border_strong)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.text)
                        .child("Server Maintenance"),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(secondary_icon_button(
                            "admin-optimize-db",
                            Some("icons/database.svg"),
                            if busy == Some("optimize") {
                                "Optimizing..."
                            } else {
                                "Optimize Database"
                            },
                            p,
                            move |app, _, cx| {
                                if app.secondary.admin_busy_action.is_none() {
                                    app.admin_run_maintenance(
                                        srv_opt.clone(),
                                        "optimize".into(),
                                        cx,
                                    );
                                }
                            },
                            cx,
                        ))
                        .child(secondary_icon_button(
                            "admin-clean-bundles",
                            Some("icons/sparkles.svg"),
                            if busy == Some("clean_bundles") {
                                "Cleaning..."
                            } else {
                                "Clean Bundles"
                            },
                            p,
                            move |app, _, cx| {
                                if app.secondary.admin_busy_action.is_none() {
                                    app.admin_run_maintenance(
                                        srv_clean.clone(),
                                        "clean_bundles".into(),
                                        cx,
                                    );
                                }
                            },
                            cx,
                        )),
                ),
        )
        .children(lib_rows)
        .into_any_element()
}

fn history_heading(snap: &AdminDashboardSnapshot) -> Option<String> {
    snap.history_loaded.then(|| match snap.total_history_count {
        ..0 => "Recent Plays".into(),
        total => format!("Recent Plays ({total} total)"),
    })
}

#[test]
fn recent_plays_requires_a_successful_history_load_for_zero_total() {
    let mut snap: AdminDashboardSnapshot = serde_json::from_value(serde_json::json!({
        "server_id":"s","server_name":"test","active_sessions":[],"activities":[],
        "recent_history":[],"libraries":[],"total_history_count":0,"users":[]
    }))
    .unwrap();
    assert_eq!(history_heading(&snap), None);
    snap.history_loaded = true;
    assert_eq!(
        history_heading(&snap).as_deref(),
        Some("Recent Plays (0 total)")
    );
    snap.total_history_count = -1;
    assert_eq!(history_heading(&snap).as_deref(), Some("Recent Plays"));
    snap.total_history_count = 45;
    assert_eq!(
        history_heading(&snap).as_deref(),
        Some("Recent Plays (45 total)")
    );
}

fn render_history(
    this: &CinlumApp,
    snap: &AdminDashboardSnapshot,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let Some(heading) = history_heading(snap) else {
        return div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .text_color(p.text_muted)
                    .child("Recent Plays unavailable."),
            )
            .child(secondary_button(
                "admin-retry-history",
                "Retry",
                p,
                |app, _, cx| app.load_admin_dashboard(false, cx),
                cx,
            ))
            .into_any_element();
    };
    let rows: Vec<AnyElement> = snap
        .recent_history
        .iter()
        .map(|entry| {
            let thumb = entry
                .thumb_url
                .as_deref()
                .and_then(|u| this.image_for_url(u, cx));
            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.surface)
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(54.0))
                                .rounded(px(6.0))
                                .overflow_hidden()
                                .bg(p.elevated)
                                .child(match thumb {
                                    Some(img_arc) => img(ImageSource::Render(img_arc))
                                        .size_full()
                                        .object_fit(ObjectFit::Cover)
                                        .into_any_element(),
                                    None => div().size_full().into_any_element(),
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(SharedString::from(entry.title.clone())),
                                )
                                .child(div().text_size(px(12.0)).text_color(p.text_muted).child(
                                    SharedString::from(format!(
                                            "{}{} • {}",
                                            entry.user_name,
                                            entry
                                                .subtitle
                                                .as_deref()
                                                .map(|s| format!(" • {s}"))
                                                .unwrap_or_default(),
                                            entry.media_type
                                        )),
                                )),
                        ),
                )
                .child(div().text_size(px(12.0)).text_color(p.text_subtle).child(
                    SharedString::from(relative_time_label(entry.viewed_at_epoch)),
                ))
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(p.text)
                .child(SharedString::from(heading)),
        )
        .children(rows)
        .into_any_element()
}

fn stat_tile(
    title: &'static str,
    value: String,
    color: gpui::Rgba,
    p: Palette,
) -> impl IntoElement {
    div()
        .flex_1()
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(22.0))
                .font_weight(gpui::FontWeight::EXTRA_BOLD)
                .text_color(color)
                .child(SharedString::from(value)),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child(title),
        )
}
