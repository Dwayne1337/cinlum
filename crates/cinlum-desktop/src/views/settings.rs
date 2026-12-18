use cinlum_core::{
    AdminUserAccessUpdate, AppSettings, AudioChannelLimit, CacheAhead, CacheBehind,
    PlaybackDefaults, SkipMode, ThemeMode, TranscodeQuality, VideoFit,
};
use gpui::{AnyElement, ClipboardItem, Context, SharedString, div, prelude::*, px, rgba};

use crate::app::CinlumApp;
use crate::state::{
    ActiveModal, MAIN_SIDEBAR_SHORTCUTS, MORE_SIDEBAR_SHORTCUTS, PLAYLISTS_SIDEBAR_SHORTCUT,
    ServerConnectKind, SettingsTab, home_section_id, ordered_home_hubs, ordered_libraries,
};
use crate::theme::{
    Palette, effective_skip_credits, effective_skip_intro, effective_skip_recap,
    palette_from_settings, skip_mode_label,
};
use crate::views::{
    badge_pill, danger_icon_button, icon_only_button, icon_svg, primary_icon_button,
    secondary_button, secondary_icon_button, toggle_switch,
};
use velorra::{
    IconName, TabItem, Tabs, modal_backdrop_styled, section_card as settings_card,
    section_heading as settings_heading, select_menu, setting_row,
};

pub fn render_settings(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let owner = cx.entity().downgrade();
    let settings_tabs = Tabs::new("settings-nav", this.settings_tab)
        .pill()
        .palette(p.with_accent(crate::theme::accent_ink(p)))
        .items([
            TabItem::new(SettingsTab::General, "General").icon(IconName::Sliders),
            TabItem::new(SettingsTab::Layout, "Layout").icon(IconName::Layers),
            TabItem::new(SettingsTab::Servers, "Servers").icon(IconName::Server),
            TabItem::new(SettingsTab::Playback, "Playback").icon(IconName::Play),
            TabItem::new(SettingsTab::Services, "Services").icon(IconName::Plug),
            TabItem::new(SettingsTab::Hotkeys, "Shortcuts").icon(IconName::Keyboard),
            TabItem::new(SettingsTab::Data, "Data").icon(IconName::Database),
        ])
        .on_change(move |&tab, _, cx| {
            let _ = owner.update(cx, |app, cx| {
                app.settings_tab = tab;
                app.show_pairing = false;
                app.settings_scroll
                    .set_offset(gpui::point(px(0.0), px(0.0)));
                app.settings_menu = None;
                cx.notify();
            });
        });

    let detail = match this.settings_tab {
        SettingsTab::General => render_general(this, p, cx),
        SettingsTab::Layout => render_layout(this, p, cx),
        SettingsTab::Servers => render_servers(this, p, cx),
        SettingsTab::Playback => render_playback(this, p, cx),
        SettingsTab::Services => render_services(this, p, cx),
        SettingsTab::Hotkeys => render_hotkeys(this, p),
        SettingsTab::Data => render_data(this, p, cx),
    };

    let description = match this.settings_tab {
        SettingsTab::General => "Make Cinlum feel like yours.",
        SettingsTab::Layout => "Choose what appears on Home and in your sidebar.",
        SettingsTab::Servers => "Your libraries, all in one place.",
        SettingsTab::Playback => "Fine-tune your viewing experience.",
        SettingsTab::Services => "Connect the services you use.",
        SettingsTab::Hotkeys => "Keep your hands on the keyboard.",
        SettingsTab::Data => "Manage local storage and app data.",
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .px(px(super::PAGE_INSET))
                .pt(px(super::PAGE_TOP_PADDING))
                .pb(px(20.0))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(super::page_title("Settings", p))
                .when(this.settings_unsaved, |el| {
                    el.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_color(p.warning)
                                    .child("Preferences have not been saved."),
                            )
                            .child(secondary_button(
                                "retry-settings",
                                "Retry preferences",
                                p,
                                |app, _, cx| {
                                    app.persist_settings(cx);
                                },
                                cx,
                            )),
                    )
                })
                .when(this.services_unsaved(), |el| {
                    el.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_color(p.warning).child(
                                "Service changes have not been saved. Review them in Services.",
                            ))
                            .when(this.can_retry_services(cx), |el| {
                                el.child(secondary_button(
                                    "retry-services",
                                    "Retry services",
                                    p,
                                    |app, _, cx| app.retry_services(cx),
                                    cx,
                                ))
                            }),
                    )
                })
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text_muted)
                        .child(description),
                ),
        )
        .child(
            div()
                .flex_none()
                .mx(px(super::PAGE_INSET))
                .pb(px(18.0))
                .child(settings_tabs),
        )
        .child(velorra::scroll_area(
            "settings-detail-scroll",
            &this.settings_scroll,
            &this.settings_scrollbar,
            div()
                .w_full()
                .px(px(super::PAGE_INSET))
                .pt(px(6.0))
                .pb(px(40.0))
                .child(div().w_full().max_w(px(900.0)).child(detail))
                .into_any_element(),
            p,
            cx,
        ))
        .into_any_element()
}

fn render_general(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(this.updates.row(p, cx))
        .child(settings_heading("Appearance & Interface", p))
        .child(settings_card(
            p,
            vec![
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Theme"),
                    )
                    .child(
                        div().flex().gap(px(14.0)).children(
                            [
                                (ThemeMode::System, "System"),
                                (ThemeMode::Dark, "Dark"),
                                (ThemeMode::Oled, "OLED"),
                                (ThemeMode::Light, "Light"),
                            ]
                            .into_iter()
                            .map(|(mode, label)| {
                                let selected = this.settings.theme_mode == mode;
                                let mut preview_settings = this.settings.clone();
                                preview_settings.theme_mode = mode;
                                let preview = if selected && mode == ThemeMode::System {
                                    p
                                } else {
                                    palette_from_settings(&preview_settings)
                                };
                                div()
                                    .id(SharedString::from(format!("theme-{label}")))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(9.0))
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .h(px(82.0))
                                            .flex_none()
                                            .rounded(px(9.0))
                                            .overflow_hidden()
                                            .border_2()
                                            .border_color(if selected {
                                                p.accent
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .p(px(7.0))
                                            .bg(preview.bg)
                                            .flex()
                                            .gap(px(7.0))
                                            .child(
                                                div()
                                                    .w(px(25.0))
                                                    .rounded(px(3.0))
                                                    .bg(preview.sidebar),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(5.0))
                                                    .child(
                                                        div()
                                                            .h(px(28.0))
                                                            .rounded(px(3.0))
                                                            .bg(preview.surface_hover),
                                                    )
                                                    .child(div().flex().gap(px(4.0)).children(
                                                        (0..3).map(|_| {
                                                            div()
                                                                .h(px(23.0))
                                                                .flex_1()
                                                                .rounded(px(2.0))
                                                                .bg(preview.surface)
                                                        }),
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(12.0))
                                            .text_color(if selected {
                                                p.text
                                            } else {
                                                p.text_muted
                                            })
                                            .child(label)
                                            .when(selected, |el| {
                                                el.child(icon_svg(
                                                    "icons/check.svg",
                                                    13.0,
                                                    crate::theme::accent_ink(p),
                                                ))
                                            }),
                                    )
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.settings.theme_mode = mode;
                                        app.persist_settings(cx);
                                    }))
                                    .into_any_element()
                            }),
                        ),
                    )
                    .into_any_element(),
                setting_row(
                    "Accent Color",
                    "Highlight color across buttons & active items",
                    div()
                        .flex()
                        .gap_2()
                        .children(
                            ["#E5A00D", "#6366F1", "#EC4899", "#10B981", "#3B82F6"]
                                .into_iter()
                                .map(|hex| {
                                    let hex_s = hex.to_string();
                                    let active = this.settings.accent_hex.eq_ignore_ascii_case(hex);
                                    let swatch =
                                        crate::theme::parse_hex_color(hex).unwrap_or(p.accent);
                                    div()
                                        .id(SharedString::from(format!("acc-{hex}")))
                                        .w(px(24.0))
                                        .h(px(24.0))
                                        .rounded_full()
                                        .bg(swatch)
                                        .border_2()
                                        .border_color(if active {
                                            p.text
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.settings.accent_hex = hex_s.clone();
                                            app.persist_settings(cx);
                                        }))
                                }),
                        )
                        .into_any_element(),
                    p,
                ),
            ],
        ))
        .into_any_element()
}

fn render_layout(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(36.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(settings_heading("Sidebar shortcuts", p))
                .child(
                    div().text_size(px(12.5)).text_color(p.text_muted).child(
                        "Choose which pages appear in the sidebar. Changes apply immediately.",
                    ),
                )
                .child(render_sidebar_shortcuts(this, p, cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(settings_heading("Sidebar libraries", p))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_muted)
                        .child("Keep your favorite libraries visible and arrange them your way."),
                )
                .child(render_sidebar_layout(this, p, cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(settings_heading("Home screen", p))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_muted)
                        .child("Show the sections you want. Use the arrows to change their order."),
                )
                .child(render_home_layout(this, p, cx)),
        )
        .into_any_element()
}

fn render_sidebar_shortcuts(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let mut list = div().flex().flex_col().gap(px(2.0));
    for (heading, shortcuts) in [
        (
            "Navigation",
            MAIN_SIDEBAR_SHORTCUTS
                .iter()
                .chain(std::iter::once(&PLAYLISTS_SIDEBAR_SHORTCUT))
                .collect::<Vec<_>>(),
        ),
        ("More", MORE_SIDEBAR_SHORTCUTS.iter().collect::<Vec<_>>()),
    ] {
        list = list.child(
            div()
                .flex_none()
                .px(px(10.0))
                .pt(px(14.0))
                .pb(px(6.0))
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(heading),
        );
        for shortcut in shortcuts {
            let visible = crate::state::is_sidebar_item_visible(shortcut.key, &this.settings);
            let key = shortcut.key;
            list = list.child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(12.0))
                    .rounded(px(8.0))
                    .hover(|style| style.bg(p.surface))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(20.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(icon_svg(shortcut.icon, 16.0, p.text_muted))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(if visible { p.text } else { p.text_subtle })
                                    .child(shortcut.title),
                            ),
                    )
                    .child(toggle_switch(
                        SharedString::from(format!("sidebar-shortcut-{key}")),
                        visible,
                        p,
                        move |app, _, cx| app.toggle_sidebar_hidden(key, cx),
                        cx,
                    )),
            );
        }
    }
    list.child(div().px(px(10.0)).pt(px(12.0)).text_size(px(12.0)).text_color(p.text_muted)
        .child(if cfg!(target_os="macos") {"Settings stays available from the Cinlum menu or ⌘, even when hidden here."}
            else {"Settings stays available from the application menu or Ctrl+, even when hidden here."}))
        .into_any_element()
}

fn render_servers(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let rows: Vec<AnyElement> = this
        .servers
        .iter()
        .map(|srv| {
            let sid = srv.id.clone();
            let control_id = sid.clone();
            let server_row = div()
                .gap(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .truncate()
                                .text_color(p.text)
                                .child(SharedString::from(this.source_name(srv))),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .truncate()
                                .text_color(p.text_muted)
                                .child(SharedString::from(format!(
                                    "{:?} • {}",
                                    srv.server_type, srv.base_url
                                ))),
                        ),
                )
                .when(this.can_manage_server(&sid), |row| {
                    row.child(secondary_icon_button(
                        SharedString::from(format!("controls-{control_id}")),
                        Some("icons/sliders.svg"),
                        "Controls",
                        p,
                        move |app, _, cx| {
                            app.navigate(
                                crate::state::Destination::ServerControls {
                                    server_id: control_id.clone(),
                                },
                                cx,
                            )
                        },
                        cx,
                    ))
                })
                .child(danger_icon_button(
                    SharedString::from(format!("rm-srv-{}", srv.id)),
                    Some("icons/trash.svg"),
                    "Disconnect",
                    p,
                    move |app, _, cx| app.remove_server(sid.clone(), cx),
                    cx,
                ));
            let Some(key) = srv.plex_write_proxy_key() else {
                return server_row.into_any_element();
            };
            let trusted = !this.settings.disabled_plex_timeline_proxies.contains(&key);
            let description = format!(
                "If Plex Direct is unavailable, use {} for watch history, library changes and server administration. Turn this off if you don’t trust this proxy.",
                srv.base_url
            );
            let toggle = toggle_switch(
                format!("plex-actions-{}", srv.id),
                trusted,
                p,
                move |app: &mut CinlumApp, _, cx| app.set_plex_proxy_trust(&key, !trusted, cx),
                cx,
            );
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(server_row)
                .child(setting_row(
                    "Trust HTTPS proxy for server actions",
                    description,
                    toggle,
                    p,
                ))
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(settings_heading("Connected Media Servers", p))
                .child(primary_icon_button(
                    "set-add-server",
                    Some("icons/plus.svg"),
                    "Connect Server",
                    p,
                    |app, _, cx| {
                        app.open_add_server(cx);
                    },
                    cx,
                )),
        )
        .children(this.plex_accounts.iter().map(|account| {
            let id = account.id.clone();
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_color(p.text)
                .child(SharedString::from(format!(
                    "Plex · {} / {}",
                    account.account_name, account.member_name
                )))
                .child(secondary_button(
                    SharedString::from(format!("member-{id}")),
                    "Change Plex Profile",
                    p,
                    move |app, _, cx| app.start_plex_oauth(Some(id.clone()), cx),
                    cx,
                ))
        }))
        .child(if rows.is_empty() {
            div()
                .p(px(24.0))
                .rounded(px(12.0))
                .bg(p.surface)
                .text_color(p.text_muted)
                .child("No servers connected yet.")
                .into_any_element()
        } else {
            settings_card(p, rows).into_any_element()
        })
        .into_any_element()
}

fn render_playback(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let s = &this.settings;
    let intro_mode = effective_skip_intro(s);
    let recap_mode = effective_skip_recap(s);
    let credits_mode = effective_skip_credits(s);

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(settings_heading("Video, Audio & Skip Controls", p))
        .child(settings_card(
            p,
            vec![
                setting_row(
                    "When selecting a video",
                    "Choose what happens when you click a movie, episode or clip.",
                    setting_select(
                        this,
                        "video-selection",
                        if s.play_on_video_select { "Play or resume" } else { "Show details" },
                        vec![
                            ("Show details", SettingValue::PlayOnVideoSelect(false)),
                            ("Play or resume", SettingValue::PlayOnVideoSelect(true)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Streaming Quality",
                    "Changing quality reopens supported streams at the current position.",
                    setting_select(
                        this,
                        "quality",
                        quality_label(s.transcode_quality),
                        vec![
                            (
                                "Original",
                                SettingValue::Quality(TranscodeQuality::Original),
                            ),
                            (
                                "1080p · 20 Mbps",
                                SettingValue::Quality(TranscodeQuality::P1080Mbps20),
                            ),
                            (
                                "1080p · 12 Mbps",
                                SettingValue::Quality(TranscodeQuality::P1080Mbps12),
                            ),
                            (
                                "1080p · 8 Mbps",
                                SettingValue::Quality(TranscodeQuality::P1080Mbps8),
                            ),
                            (
                                "720p · 4 Mbps",
                                SettingValue::Quality(TranscodeQuality::P720Mbps4),
                            ),
                            (
                                "720p · 2 Mbps",
                                SettingValue::Quality(TranscodeQuality::P720Mbps2),
                            ),
                            (
                                "480p · 1.5 Mbps",
                                SettingValue::Quality(TranscodeQuality::P480Mbps1_5),
                            ),
                            (
                                "360p · 720 Kbps",
                                SettingValue::Quality(TranscodeQuality::P360Kbps720),
                            ),
                            (
                                "240p · 320 Kbps",
                                SettingValue::Quality(TranscodeQuality::P240Kbps320),
                            ),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Buffer Ahead",
                    "Updates during playback. Uses up to 4 GiB of RAM depending on the target and available memory.",
                    setting_select(
                        this,
                        "cache-ahead",
                        cache_label(s.cache_ahead),
                        BUFFER_TARGETS
                            .into_iter()
                            .map(|v| (cache_label(v), SettingValue::CacheAhead(v)))
                            .collect(),
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Buffer Behind",
                    "Keep played media in memory for quick rewinds. This limit is separate from Buffer Ahead.",
                    setting_select(
                        this,
                        "cache-behind",
                        rewind_label(s.cache_behind),
                        REWIND_LIMITS
                            .into_iter()
                            .map(|v| (rewind_label(v), SettingValue::CacheBehind(v)))
                            .collect(),
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Hardware Decoding",
                    "Use your graphics processor for smoother, more efficient playback",
                    toggle_button(
                        "set-hwdec",
                        s.hardware_decoding,
                        p,
                        |app, _, cx| {
                            let old = app.settings.clone();
                            app.settings.hardware_decoding = !app.settings.hardware_decoding;
                            app.playback_settings_changed(&old, cx);
                        },
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Audio Passthrough",
                    "Pass AC3 / EAC3 / DTS / TrueHD bitstreams directly",
                    toggle_button(
                        "set-passthru",
                        s.audio_passthrough,
                        p,
                        |app, _, cx| {
                            let old = app.settings.clone();
                            app.settings.audio_passthrough = !app.settings.audio_passthrough;
                            app.playback_settings_changed(&old, cx);
                        },
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Audio Channels",
                    "Auto, 5.1 Surround, or Stereo downmix",
                    setting_select(
                        this,
                        "channels",
                        match s.audio_channel_limit {
                            AudioChannelLimit::Auto => "Automatic",
                            AudioChannelLimit::Surround51 => "5.1 surround",
                            AudioChannelLimit::Stereo => "Stereo",
                        },
                        vec![
                            ("Automatic", SettingValue::Channels(AudioChannelLimit::Auto)),
                            (
                                "5.1 surround",
                                SettingValue::Channels(AudioChannelLimit::Surround51),
                            ),
                            ("Stereo", SettingValue::Channels(AudioChannelLimit::Stereo)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Auto-Play Next Episode",
                    "Automatically start the next episode at end of playback",
                    toggle_button(
                        "set-autoplay",
                        s.auto_play_next,
                        p,
                        |app, _, cx| {
                            app.settings.auto_play_next = !app.settings.auto_play_next;
                            app.persist_settings(cx);
                        },
                        cx,
                    ),
                    p,
                ),
            ],
        ))
        .child(render_playback_defaults(this, p, cx))
        .child(settings_heading("Skip Intro, Recap & Credits", p))
        .child(settings_card(
            p,
            vec![
                setting_row(
                    "Skip Intro / Opening",
                    "Choose when to skip the opening sequence",
                    setting_select(
                        this,
                        "skip-intro",
                        skip_mode_label(intro_mode),
                        vec![
                            ("Disabled", SettingValue::Intro(SkipMode::Disabled)),
                            (
                                "Show Skip Button",
                                SettingValue::Intro(SkipMode::ShowButton),
                            ),
                            ("Auto Skip", SettingValue::Intro(SkipMode::AutoSkip)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Skip Recap / Flashback",
                    "Disabled, Show Skip Button, or Auto Skip",
                    setting_select(
                        this,
                        "skip-recap",
                        skip_mode_label(recap_mode),
                        vec![
                            ("Disabled", SettingValue::Recap(SkipMode::Disabled)),
                            (
                                "Show Skip Button",
                                SettingValue::Recap(SkipMode::ShowButton),
                            ),
                            ("Auto Skip", SettingValue::Recap(SkipMode::AutoSkip)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Skip Credits",
                    "Disabled, Show Skip Button, or Auto Skip",
                    setting_select(
                        this,
                        "skip-credits",
                        skip_mode_label(credits_mode),
                        vec![
                            ("Disabled", SettingValue::Credits(SkipMode::Disabled)),
                            (
                                "Show Skip Button",
                                SettingValue::Credits(SkipMode::ShowButton),
                            ),
                            ("Auto Skip", SettingValue::Credits(SkipMode::AutoSkip)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
                setting_row(
                    "Auto-Skip Countdown",
                    "Seconds before Auto Skip triggers",
                    setting_select(
                        this,
                        "skip-delay",
                        countdown_label(s.auto_skip_delay_seconds),
                        vec![
                            ("Immediately", SettingValue::Delay(0)),
                            ("3 seconds", SettingValue::Delay(3)),
                            ("5 seconds", SettingValue::Delay(5)),
                            ("8 seconds", SettingValue::Delay(8)),
                        ],
                        p,
                        cx,
                    ),
                    p,
                ),
            ],
        ))
        .into_any_element()
}

fn shader_choices(preset: &str, supported: bool) -> (String, Vec<(&'static str, SettingValue)>) {
    let mut options = vec![("Off", SettingValue::Shader("none"))];
    options.extend([
            ("Anime4K Fast", SettingValue::Shader("anime4k_fast")),
            ("Anime4K High Quality", SettingValue::Shader("anime4k_hq")),
            ("ArtCNN", SettingValue::Shader("artcnn")),
            ("NVIDIA Image Scaling", SettingValue::Shader("nvscaler")),
        ].into_iter().filter(|(_, value)| matches!(value, SettingValue::Shader(id) if crate::mpv::MpvPlayer::preset_available(supported, id))));
    let label = options
        .iter()
        .find_map(|(label, value)| {
            matches!(value, SettingValue::Shader(id) if *id == preset).then_some(*label)
        })
        .map_or_else(|| format!("{preset} (unavailable)"), str::to_owned);
    (label, options)
}

#[test]
fn software_only_shader_choices_keep_saved_presets_visible_but_unavailable() {
    let (label, choices) = shader_choices("artcnn", false);
    assert!(label.contains("unavailable"));
    assert_eq!(choices.len(), 1);
    assert!(matches!(choices[0].1, SettingValue::Shader("none")));
    assert_eq!(shader_choices("none", false).0, "Off");
    assert_eq!(shader_choices("artcnn", true).0, "ArtCNN");
    let (label, choices) = shader_choices("nvscaler", true);
    assert!(label.contains("unavailable"));
    assert_eq!(choices.len(), 4);
    assert!(
        choices
            .iter()
            .all(|(_, value)| !matches!(value, SettingValue::Shader("nvscaler")))
    );
}

fn render_playback_defaults(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let s = &this.settings;
    let d = s.playback_defaults.normalized();
    let (shader_label, shader_options) = shader_choices(
        &s.shader_preset,
        this.active_video
            .as_ref()
            .and_then(|v| v.player.as_ref())
            .map_or(cfg!(target_os = "macos"), |player| {
                player.supports_shaders()
            }),
    );
    let percent = |value: f64| format!("{}%", (value * 100.0).round() as i32);
    let playback_rows = vec![
        setting_number(
            "default-zoom",
            "Zoom",
            "Scale the picture",
            percent(d.zoom),
            |s| s.playback_defaults.zoom,
            0.5,
            3.0,
            0.05,
            p,
            |s, v| s.playback_defaults.zoom = v,
            cx,
        ),
        setting_row(
            "Framing",
            "Fit shows the whole picture; Fill crops the edges",
            setting_select(
                this,
                "default-fit",
                match d.fit {
                    VideoFit::Fit => "Fit",
                    VideoFit::Fill => "Fill",
                    VideoFit::Stretch => "Stretch",
                },
                vec![
                    ("Fit", SettingValue::Fit(VideoFit::Fit)),
                    ("Fill", SettingValue::Fit(VideoFit::Fill)),
                    ("Stretch", SettingValue::Fit(VideoFit::Stretch)),
                ],
                p,
                cx,
            ),
            p,
        ),
        setting_number(
            "default-speed",
            "Playback Speed",
            "Playback speed for current and future videos",
            format!("{}×", d.speed),
            |s| s.playback_defaults.speed,
            0.25,
            3.0,
            0.25,
            p,
            |s, v| s.playback_defaults.speed = v,
            cx,
        ),
        setting_number(
            "default-volume",
            "Volume",
            "Volume for current and future videos",
            percent(d.volume),
            |s| s.playback_defaults.volume,
            0.0,
            1.0,
            0.05,
            p,
            |s, v| s.playback_defaults.volume = v,
            cx,
        ),
        setting_number(
            "default-mini-size",
            "Mini-player Size",
            "Drag any corner to resize; the last size is remembered",
            format!("{} px", d.mini_player_width.round() as i32),
            |s| s.playback_defaults.mini_player_width,
            240.0,
            3840.0,
            40.0,
            p,
            |s, v| s.playback_defaults.mini_player_width = v,
            cx,
        ),
    ];
    let sync_rows = vec![
        setting_number(
            "default-audio-delay",
            "Audio Delay",
            "Positive values delay audio; remembered title sync takes priority",
            format!("{:+} ms", d.audio_delay_ms),
            |s| s.playback_defaults.audio_delay_ms as f64,
            -10_000.0,
            10_000.0,
            50.0,
            p,
            |s, v| s.playback_defaults.audio_delay_ms = v.round() as i32,
            cx,
        ),
        setting_number(
            "default-sub-delay",
            "Subtitle Delay",
            "Positive values delay subtitles; remembered title sync takes priority",
            format!("{:+} ms", d.subtitle_delay_ms),
            |s| s.playback_defaults.subtitle_delay_ms as f64,
            -10_000.0,
            10_000.0,
            50.0,
            p,
            |s, v| s.playback_defaults.subtitle_delay_ms = v.round() as i32,
            cx,
        ),
        setting_row(
            "Remember Tracks per Title",
            "Restore audio, subtitles and sync for each title",
            toggle_button(
                "set-remember-tracks",
                s.remember_tracks_per_title,
                p,
                |app, _, cx| {
                    app.settings.remember_tracks_per_title =
                        !app.settings.remember_tracks_per_title;
                    app.persist_settings(cx);
                },
                cx,
            ),
            p,
        ),
    ];
    let subtitle_rows = vec![
        setting_number(
            "default-sub-size",
            "Text Size",
            "Subtitle font size",
            format!("{} px", s.subtitle_font_size),
            |s| s.subtitle_font_size as f64,
            18.0,
            72.0,
            2.0,
            p,
            |s, v| s.subtitle_font_size = v.round() as i32,
            cx,
        ),
        setting_number(
            "default-sub-background",
            "Background Opacity",
            "Dark background behind subtitle text",
            percent(s.subtitle_bg_opacity),
            |s| s.subtitle_bg_opacity,
            0.0,
            1.0,
            0.05,
            p,
            |s, v| s.subtitle_bg_opacity = v,
            cx,
        ),
        setting_number(
            "default-sub-position",
            "Vertical Position",
            "0% is the top; 100% is the bottom",
            format!("{}%", d.subtitle_position),
            |s| s.playback_defaults.subtitle_position as f64,
            0.0,
            100.0,
            5.0,
            p,
            |s, v| s.playback_defaults.subtitle_position = v.round() as i32,
            cx,
        ),
        setting_row(
            "Text Color",
            "Default subtitle text color",
            setting_select(
                this,
                "default-sub-color",
                match s.subtitle_color_hex.as_str() {
                    "#FFFFFF" => "White",
                    "#FFE066" => "Yellow",
                    "#A7F3D0" => "Mint",
                    _ => "Custom",
                },
                vec![
                    ("White", SettingValue::SubtitleColor("#FFFFFF")),
                    ("Yellow", SettingValue::SubtitleColor("#FFE066")),
                    ("Mint", SettingValue::SubtitleColor("#A7F3D0")),
                ],
                p,
                cx,
            ),
            p,
        ),
    ];
    let picture_rows = vec![
        setting_number(
            "default-brightness",
            "Brightness",
            "Adjust picture brightness",
            format!("{:+.0}", d.brightness),
            |s| s.playback_defaults.brightness,
            -100.0,
            100.0,
            5.0,
            p,
            |s, v| s.playback_defaults.brightness = v,
            cx,
        ),
        setting_number(
            "default-contrast",
            "Contrast",
            "Adjust the difference between light and dark",
            format!("{:+.0}", d.contrast),
            |s| s.playback_defaults.contrast,
            -100.0,
            100.0,
            5.0,
            p,
            |s, v| s.playback_defaults.contrast = v,
            cx,
        ),
        setting_number(
            "default-saturation",
            "Saturation",
            "Adjust color intensity",
            format!("{:+.0}", d.saturation),
            |s| s.playback_defaults.saturation,
            -100.0,
            100.0,
            5.0,
            p,
            |s, v| s.playback_defaults.saturation = v,
            cx,
        ),
        setting_number(
            "default-gamma",
            "Gamma",
            "Adjust midtone brightness",
            format!("{:+.0}", d.gamma),
            |s| s.playback_defaults.gamma,
            -100.0,
            100.0,
            5.0,
            p,
            |s, v| s.playback_defaults.gamma = v,
            cx,
        ),
        setting_row(
            "Shader",
            "Requires the GPU video renderer",
            setting_select(this, "default-shader", shader_label, shader_options, p, cx),
            p,
        ),
        setting_row(
            "Ambient Lighting",
            "Extend video colors around the picture",
            toggle_button(
                "set-ambient",
                s.ambient_lighting,
                p,
                |app, _, cx| {
                    app.settings.ambient_lighting = !app.settings.ambient_lighting;
                    app.persist_settings(cx);
                },
                cx,
            ),
            p,
        ),
        setting_row(
            "Loudness Normalization",
            "Keep audio levels more consistent",
            toggle_button(
                "set-normalization",
                s.loudness_normalization,
                p,
                |app, _, cx| {
                    let old = app.settings.clone();
                    app.settings.loudness_normalization = !app.settings.loudness_normalization;
                    app.playback_settings_changed(&old, cx);
                },
                cx,
            ),
            p,
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(settings_heading("Playback Defaults", p))
        .child(
            div().text_size(px(12.0)).text_color(p.text_muted).child(
                "Changes apply to the current video and become the defaults for new videos.",
            ),
        )
        .child(settings_card(p, playback_rows))
        .child(settings_heading("Audio & Subtitle Sync Defaults", p))
        .child(settings_card(p, sync_rows))
        .child(settings_heading("Subtitle Appearance", p))
        .child(settings_card(p, subtitle_rows))
        .child(settings_heading("Picture & Sound Defaults", p))
        .child(settings_card(p, picture_rows))
        .child(secondary_button(
            "reset-playback-defaults",
            "Reset playback defaults",
            p,
            |app, _, cx| {
                let defaults = AppSettings::default();
                let old = app.settings.clone();
                app.settings.playback_defaults = PlaybackDefaults::default();
                app.settings.subtitle_font_size = defaults.subtitle_font_size;
                app.settings.subtitle_bg_opacity = defaults.subtitle_bg_opacity;
                app.settings.subtitle_color_hex = defaults.subtitle_color_hex;
                app.settings.shader_preset = defaults.shader_preset;
                app.settings.ambient_lighting = defaults.ambient_lighting;
                app.settings.loudness_normalization = defaults.loudness_normalization;
                app.settings.remember_tracks_per_title = defaults.remember_tracks_per_title;
                app.playback_settings_changed(&old, cx);
            },
            cx,
        ))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn setting_number(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    label: String,
    read: fn(&AppSettings) -> f64,
    min: f64,
    max: f64,
    step: f64,
    p: Palette,
    update: fn(&mut AppSettings, f64),
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    setting_row(
        title,
        description,
        div()
            .w(px(170.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(secondary_button(
                format!("{id}-less"),
                "−",
                p,
                move |app, _, cx| {
                    let old = app.settings.clone();
                    let value = read(&app.settings);
                    update(
                        &mut app.settings,
                        (((value - step) / step).round() * step).clamp(min, max),
                    );
                    app.playback_settings_changed(&old, cx);
                },
                cx,
            ))
            .child(div().text_size(px(12.5)).text_color(p.text).child(label))
            .child(secondary_button(
                format!("{id}-more"),
                "+",
                p,
                move |app, _, cx| {
                    let old = app.settings.clone();
                    let value = read(&app.settings);
                    update(
                        &mut app.settings,
                        (((value + step) / step).round() * step).clamp(min, max),
                    );
                    app.playback_settings_changed(&old, cx);
                },
                cx,
            ))
            .into_any_element(),
        p,
    )
}

fn discord_setting(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    if !cfg!(target_os = "macos") {
        return setting_row(
            "Discord Rich Presence",
            "Rich Presence is currently supported on macOS only.",
            div()
                .text_color(p.text_muted)
                .child("Unavailable")
                .into_any_element(),
            p,
        );
    }
    setting_row(
        "Discord Rich Presence",
        "Show what you are watching on Discord",
        toggle_button(
            "set-discord",
            this.settings.discord_rpc_enabled,
            p,
            |app, _, cx| {
                app.settings.discord_rpc_enabled = !app.settings.discord_rpc_enabled;
                if !app.settings.discord_rpc_enabled {
                    app.engine.clear_discord_presence();
                }
                app.persist_settings(cx);
            },
            cx,
        ),
        p,
    )
}

fn render_services(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let url = this.settings_seerr_url_input.read(cx).text();
    let http = crate::state::http_seerr_target(url).is_some();
    let allowed = crate::state::seerr_permission(url, this.seerr_http_consent.as_deref()).is_some();
    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(settings_heading("Integrations & Services", p))
        .child(settings_card(
            p,
            vec![
                discord_setting(this, p, cx),
                setting_row(
                    "Companion Remote Server",
                    if this.settings.companion_remote_enabled && this.remote_pairing.is_none() {
                        "Waiting for preferences to save. Turn off to cancel. Use only on a trusted network."
                    } else {
                        "Paired playback controls over unencrypted WebSocket. Use only on a trusted network."
                    },
                    toggle_button("set-companion", this.settings.companion_remote_enabled, p, |app, _, cx| app.toggle_remote(cx), cx),
                    p,
                ),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when_some(this.remote_pairing.as_ref(), |el, code| {
                        el.child(div().flex().gap_2().items_center()
                            .child(SharedString::from(format!("Port {}", this.settings.companion_remote_port)))
                            .child(secondary_button("show-pairing", if this.show_pairing {"Hide pairing code"} else {"Show pairing code"}, p,
                                |app,_,cx| {app.show_pairing = !app.show_pairing; cx.notify();}, cx))
                            .when(this.show_pairing, |row| row.child(SharedString::from(code.clone()))))
                    })
                    .child(this.settings_trakt_input.clone())
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Seerr URL & API Key"),
                    )
                    .child(this.settings_seerr_url_input.clone())
                    .when(http, |el| el.child(setting_row(
                        "Allow HTTP for this Seerr address",
                        "HTTP sends your API key and requests in cleartext. Anyone who can observe the connection can read them. Use HTTPS unless you trust this network.",
                        toggle_button("seerr-http-consent", allowed, p, |app, _, cx| {
                            let url = app.settings_seerr_url_input.read(cx).text();
                            app.seerr_http_consent = if crate::state::seerr_permission(url, app.seerr_http_consent.as_deref()).is_some() {
                                None
                            } else {
                                crate::state::http_seerr_target(url).map(str::to_owned)
                            };
                            cx.notify();
                        }, cx),
                        p,
                    )))
                    .child(this.settings_seerr_key_input.clone())
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Custom Watch Together Relay URL (optional)"),
                    )
                    .child(this.settings_relay_input.clone())
                    .child(primary_icon_button(
                        "set-save-services",
                        Some("icons/check.svg"),
                        "Save Service Credentials",
                        p,
                        |app, _, cx| app.save_service_settings(cx),
                        cx,
                    ))
                    .into_any_element(),
            ],
        ))
        .into_any_element()
}

fn render_hotkeys(this: &CinlumApp, p: Palette) -> AnyElement {
    let rows: Vec<AnyElement> = crate::playback::player_shortcuts(&this.settings.hotkeys)
        .map(|(action, keys)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(px(6.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text)
                        .child(SharedString::from(action)),
                )
                .child(badge_pill(keys, p.elevated, crate::theme::accent_ink(p)))
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(settings_heading("Player Keyboard Shortcuts", p))
        .child(settings_card(p, rows))
        .into_any_element()
}

fn clear_export_failure(banner: &mut Option<String>) {
    if banner
        .as_deref()
        .is_some_and(|error| error.starts_with("Could not export settings:"))
    {
        *banner = None;
    }
}

#[test]
fn successful_export_clears_only_the_export_error() {
    let mut banner = Some("Could not export settings: read error".into());
    clear_export_failure(&mut banner);
    assert!(banner.is_none());
    banner = Some("Could not save settings: write error".into());
    clear_export_failure(&mut banner);
    assert_eq!(
        banner.as_deref(),
        Some("Could not save settings: write error")
    );
}

fn render_data(_this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let mpv_status = if crate::mpv::is_libmpv_available() {
        "Detected & Ready (macOS / Windows / Linux)".to_string()
    } else {
        format!("Not found — {}", crate::mpv::install_hint())
    };
    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(settings_heading("Runtime & Configuration", p))
        .child(settings_card(
            p,
            vec![
                setting_row(
                    "libmpv Video & Audio Engine",
                    &mpv_status,
                    badge_pill(
                        if crate::mpv::is_libmpv_available() {
                            "READY"
                        } else {
                            "MISSING"
                        },
                        if crate::mpv::is_libmpv_available() {
                            rgba(0x22C55E28)
                        } else {
                            rgba(0xEF444428)
                        },
                        if crate::mpv::is_libmpv_available() {
                            p.success
                        } else {
                            p.danger
                        },
                    )
                    .into_any_element(),
                    p,
                ),
                setting_row(
                    "Export Settings JSON",
                    "Copy preferences without API keys or access tokens",
                    secondary_icon_button(
                        "set-export-json",
                        Some("icons/copy.svg"),
                        "Copy JSON",
                        p,
                        |app, _, cx| {
                            match app.engine.export_settings_json() {
                                Ok(json) => {
                                    cx.write_to_clipboard(ClipboardItem::new_string(json));
                                    clear_export_failure(&mut app.error_banner);
                                    app.toast = Some(
                                        "Copied settings without API keys or access tokens".into(),
                                    );
                                }
                                Err(error) => {
                                    app.error_banner =
                                        Some(format!("Could not export settings: {error}"))
                                }
                            }
                            cx.notify();
                        },
                        cx,
                    )
                    .into_any_element(),
                    p,
                ),
            ],
        ))
        .into_any_element()
}

// ---- Modals ----

pub fn render_modal(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> Option<AnyElement> {
    let modal = this.modal.as_ref()?;
    let body = match modal {
        ActiveModal::AddServer => render_add_server_modal(this, p, cx),
        ActiveModal::ProfileSwitcher | ActiveModal::LinkPlexMember(_) => {
            render_profile_modal(this, p, cx)
        }
        ActiveModal::ManageProfilePin {
            server_id,
            profile_uuid,
            name,
            protected,
            owner,
        } => {
            let sid = server_id.clone();
            let uuid = profile_uuid.clone();
            let remove_sid = sid.clone();
            let remove_uuid = uuid.clone();
            modal_shell(
                &format!("Plex PIN · {name}"),
                440.0,
                p,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(p.text_muted)
                            .child("Changes are saved to Plex Home and apply on every device."),
                    )
                    .when(*owner && *protected, |el| {
                        el.child(this.admin_current_pin_input.clone())
                    })
                    .child(this.admin_pin_input.clone())
                    .when_some(this.profile_error.clone(), |el, error| {
                        el.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.danger)
                                .child(SharedString::from(error)),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .when(*protected, |el| {
                                el.child(secondary_button(
                                    "profile-pin-remove",
                                    "Remove PIN",
                                    p,
                                    move |app, _, cx| {
                                        app.admin_save_profile_pin(
                                            remove_sid.clone(),
                                            remove_uuid.clone(),
                                            true,
                                            cx,
                                        )
                                    },
                                    cx,
                                ))
                            })
                            .child(primary_icon_button(
                                "profile-pin-save",
                                Some("icons/lock.svg"),
                                if this.dialog_request.loading() {
                                    "Saving…"
                                } else {
                                    "Save PIN"
                                },
                                p,
                                move |app, _, cx| {
                                    app.admin_save_profile_pin(sid.clone(), uuid.clone(), false, cx)
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
                cx,
            )
        }
        ActiveModal::EditUserAccess {
            server_id,
            user,
            enabled_sections,
            allow_sync,
            allow_channels,
            allow_tuners,
            allow_camera_upload,
            allow_subtitle_admin,
        } => render_edit_user_access_modal(
            this,
            server_id,
            user,
            enabled_sections,
            *allow_sync,
            *allow_channels,
            *allow_tuners,
            *allow_camera_upload,
            *allow_subtitle_admin,
            p,
            cx,
        ),
        ActiveModal::CreateManagedUser {
            server_id,
            sections,
            selected_sections,
        } => render_create_managed_user_modal(
            this,
            server_id,
            sections.as_deref(),
            selected_sections,
            p,
            cx,
        ),
        ActiveModal::ConfirmTerminateSession {
            server_id,
            session_id,
            user_name,
            title,
        } => {
            let sid = server_id.clone();
            let sess = session_id.clone();
            let un = user_name.clone();
            modal_shell(
                "Stop Active Stream?",
                440.0,
                p,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(div().text_size(px(13.0)).text_color(p.text_muted).child(
                        SharedString::from(format!("Disconnect {user_name} watching \"{title}\"?")),
                    ))
                    .child(this.admin_terminate_reason_input.clone())
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(secondary_button(
                                "term-cancel",
                                "Cancel",
                                p,
                                |app, _, cx| app.close_modal(cx),
                                cx,
                            ))
                            .child(danger_icon_button(
                                "term-confirm",
                                Some("icons/stop-circle.svg"),
                                "Stop Stream",
                                p,
                                move |app, _, cx| {
                                    app.admin_terminate_session(
                                        sid.clone(),
                                        sess.clone(),
                                        un.clone(),
                                        cx,
                                    );
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
                cx,
            )
        }
        ActiveModal::ConfirmEmptyTrash { title, .. } => {
            let warning = format!(
                "Empty trash for “{title}”? This permanently deletes metadata for missing media from this library."
            );
            let buttons = div()
                .flex()
                .justify_end()
                .gap_2()
                .child(secondary_button(
                    "trash-cancel",
                    "Cancel",
                    p,
                    |app, _, cx| app.close_modal(cx),
                    cx,
                ))
                .child(danger_icon_button(
                    "trash-confirm",
                    Some("icons/trash.svg"),
                    "Empty Trash",
                    p,
                    |app, _, cx| app.confirm_empty_trash(cx),
                    cx,
                ));
            modal_shell(
                "Empty Library Trash?",
                440.0,
                p,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(p.text_muted)
                            .child(warning),
                    )
                    .child(buttons)
                    .into_any_element(),
                cx,
            )
        }
        ActiveModal::ConfirmDeleteManagedUser {
            server_id,
            user_id,
            name,
        } => {
            let sid = server_id.clone();
            let uid = user_id.clone();
            let nm = name.clone();
            modal_shell(
                "Delete Managed Profile?",
                420.0,
                p,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(div().text_size(px(13.0)).text_color(p.text_muted).child(
                        SharedString::from(format!(
                            "Remove managed Plex Home profile \"{name}\"? This cannot be undone."
                        )),
                    ))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(secondary_button(
                                "delu-cancel",
                                "Cancel",
                                p,
                                |app, _, cx| app.close_modal(cx),
                                cx,
                            ))
                            .child(danger_icon_button(
                                "delu-confirm",
                                Some("icons/trash.svg"),
                                "Delete Profile",
                                p,
                                move |app, _, cx| {
                                    app.admin_delete_managed_user(
                                        sid.clone(),
                                        uid.clone(),
                                        nm.clone(),
                                        cx,
                                    )
                                },
                                cx,
                            )),
                    )
                    .into_any_element(),
                cx,
            )
        }
    };

    let body = if matches!(
        modal,
        ActiveModal::ProfileSwitcher | ActiveModal::LinkPlexMember(_)
    ) {
        div()
            .id("profile-switcher-dialog")
            .child(body)
            .on_mouse_down_out(cx.listener(|app, _: &gpui::MouseDownEvent, _, cx| {
                app.close_modal(cx);
            }))
            .into_any_element()
    } else {
        body
    };
    Some(modal_backdrop_styled(body, p))
}

fn render_add_server_modal(
    this: &CinlumApp,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let kind_btn = |kind: ServerConnectKind, label: &'static str, cx: &mut Context<CinlumApp>| {
        let active = this.connect_kind == kind;
        div()
            .id(SharedString::from(format!("srv-kind-{label}")))
            .px(px(14.0))
            .py(px(7.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .bg(if active { p.accent } else { p.bg })
            .text_color(if active { p.accent_text } else { p.text_muted })
            .text_size(px(13.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(label)
            .on_click(cx.listener(move |app, _, _, cx| {
                if app.connect_kind != kind {
                    app.open_add_server(cx);
                    app.connect_kind = kind;
                }
                cx.notify();
            }))
    };

    let mut content = div().flex().flex_col().gap(px(14.0)).child(
        div()
            .flex()
            .gap_2()
            .child(kind_btn(ServerConnectKind::Plex, "Plex", cx))
            .child(kind_btn(ServerConnectKind::Jellyfin, "Jellyfin", cx))
            .child(kind_btn(ServerConnectKind::Emby, "Emby", cx)),
    );

    if this.connect_kind == ServerConnectKind::Plex {
        let auth = &this.plex_auth;
        content = content
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child("Sign in via your browser on plex.tv to automatically discover your owned & shared Plex Media Servers."),
            )
            .when_some(auth.status.clone(), |el, st| {
                el.child(div().text_size(px(12.5)).text_color(crate::theme::accent_ink(p)).child(SharedString::from(st)))
            })
            .when_some(auth.error.clone(), |el, err| {
                el.child(div().text_size(px(12.5)).text_color(p.danger).child(SharedString::from(err)))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(primary_icon_button(
                        "plex-oauth-start",
                        Some("icons/cinlum.svg"),
                        if auth.is_polling { "Waiting for browser..." } else { "Sign In with Plex" },
                        p,
                        |app, _, cx| app.start_plex_oauth(None, cx),
                        cx,
                    ))
                    .when_some(auth.auth_url.clone(), |el, url| {
                        el.child(secondary_button(
                            "plex-reopen-browser",
                            "Open Browser Again",
                            p,
                            move |_, _, cx| cx.open_url(&url),
                            cx,
                        ))
                    }),
            );
    } else {
        content = content
            .child(this.server_url_input.clone())
            .child(this.server_user_input.clone())
            .child(this.server_pass_input.clone())
            .when_some(this.plex_auth.error.clone(), |el, err| {
                el.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.danger)
                        .child(SharedString::from(err)),
                )
            })
            .child(primary_icon_button(
                "connect-jf-emby-btn",
                Some("icons/server.svg"),
                if this.dialog_request.loading() {
                    "Connecting…"
                } else if this.connect_kind == ServerConnectKind::Jellyfin {
                    "Connect Jellyfin"
                } else {
                    "Connect Emby"
                },
                p,
                |app, _, cx| app.connect_jellyfin_or_emby(cx),
                cx,
            ));
    }

    modal_shell(
        "Connect Media Server",
        480.0,
        p,
        content.into_any_element(),
        cx,
    )
}

fn render_profile_modal(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let pending = match &this.modal {
        Some(ActiveModal::LinkPlexMember(link)) => Some(&link.0),
        _ => None,
    };
    let choices = pending.map(|link| link.profiles());
    let profiles = choices.as_ref().unwrap_or(&this.profiles);
    let mut content = div().flex().flex_col().gap(px(18.0));
    if let Some(target) = &this.profile_target {
        content = content
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(super::profile_avatar(
                        this,
                        target.plex_home_uuid.as_deref().unwrap_or(&target.id),
                        &target.name,
                        target.avatar_url.as_deref(),
                        56.0,
                        p,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(SharedString::from(target.name.clone())),
                            )
                            .child(div().text_size(px(12.5)).text_color(p.text_muted).child(
                                if pending.is_some() {
                                    "Enter this profile’s Plex PIN."
                                } else {
                                    "Enter your Cinlum PIN."
                                },
                            )),
                    ),
            )
            .child(this.profile_pin_input.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(secondary_button(
                        "profile-pin-back",
                        "Back",
                        p,
                        |app, _, cx| {
                            if !app.profile_loading {
                                app.pending_link.clear();
                                app.profile_target = None;
                                app.profile_error = None;
                                app.profile_pin_input
                                    .update(cx, |i, cx| i.set_value("", cx));
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .child(primary_icon_button(
                        "profile-unlock",
                        Some("icons/lock.svg"),
                        if this.profile_loading {
                            "Unlocking…"
                        } else {
                            "Unlock"
                        },
                        p,
                        |app, _, cx| app.submit_profile_pin(cx),
                        cx,
                    )),
            );
    } else {
        let prompt = match pending {
            Some(link) => format!("Choose a profile for {}. It stays connected alongside your other servers.", link.account_name()),
            None => "Each profile has its own servers and settings on this device. Choose Plex members in Settings → Servers.".into(),
        };
        content = content
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child(SharedString::from(prompt)),
            )
            .child(
                div()
                    .id("profile-choices")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(profiles.iter().map(|profile| {
                        let id = profile.id.clone();
                        div()
                            .id(SharedString::from(format!("profile-choice-{id}")))
                            .flex_none()
                            .p(px(10.0))
                            .rounded(px(9.0))
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .cursor_pointer()
                            .bg(if profile.is_active {
                                p.surface
                            } else {
                                rgba(0x00000000)
                            })
                            .hover(|style| style.bg(p.surface_hover))
                            .child(super::profile_avatar(
                                this,
                                profile.plex_home_uuid.as_deref().unwrap_or(&profile.id),
                                &profile.name,
                                profile.avatar_url.as_deref(),
                                48.0,
                                p,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(p.text)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(SharedString::from(profile.name.clone())),
                            )
                            .when(profile.is_pin_protected, |el| {
                                el.child(icon_svg("icons/lock.svg", 14.0, p.text_subtle))
                            })
                            .when(profile.is_active, |el| {
                                el.child(icon_svg(
                                    "icons/check.svg",
                                    16.0,
                                    crate::theme::accent_ink(p),
                                ))
                            })
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.select_profile(id.clone(), window, cx)
                            }))
                    })),
            );
        if this.profile_loading {
            content = content.child(div().text_color(p.text_muted).child("Switching profile…"));
        } else if pending.is_none() {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(this.profile_name_input.clone()),
                    )
                    .child(primary_icon_button(
                        "add-profile",
                        Some("icons/plus.svg"),
                        "Add Profile",
                        p,
                        |app, _, cx| app.create_local_profile(cx),
                        cx,
                    )),
            );
        }
    }
    if let Some(error) = &this.profile_error {
        content = content.child(
            div()
                .text_size(px(12.5))
                .text_color(p.danger)
                .child(SharedString::from(error.clone())),
        );
    }
    modal_shell(
        if pending.is_some() {
            "Choose Plex Profile"
        } else {
            "Cinlum Profiles"
        },
        460.0,
        p,
        content.into_any_element(),
        cx,
    )
}

fn render_sidebar_layout(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let libs = ordered_libraries(&this.libraries, &this.settings);
    let mut rows: Vec<AnyElement> = Vec::new();
    let total = libs.len();

    for (idx, lib) in libs.iter().enumerate() {
        let hide_key = format!("lib::{}::{}", lib.server_id, lib.id);
        let order_key = format!("{}::{}", lib.server_id, lib.id);
        let hidden = this.settings.hidden_sidebar_items.contains(&hide_key)
            || this.settings.hidden_sidebar_items.contains(&order_key);
        let hk_clone = hide_key.clone();
        let ok_up = order_key.clone();
        let ok_dn = order_key.clone();

        rows.push(
            div()
                .id(SharedString::from(format!("sidebar-layout-row-{idx}")))
                .px(px(10.0))
                .py(px(12.0))
                .rounded(px(8.0))
                .hover(|s| s.bg(p.surface))
                .gap(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .text_size(px(13.0))
                        .text_color(if hidden { p.text_subtle } else { p.text })
                        .child(SharedString::from(format!(
                            "{} — {}",
                            lib.server_name, lib.title
                        ))),
                )
                .child(
                    div()
                        .flex_none()
                        .items_center()
                        .flex()
                        .gap_1()
                        .when(idx == 0, |el| el.child(div().w(px(34.0)).flex_none()))
                        .when(idx > 0, |el| {
                            el.child(icon_only_button(
                                SharedString::from(format!("sb-up-{idx}")),
                                "icons/chevron-up.svg",
                                p,
                                move |app, _, cx| app.move_sidebar_library(&ok_up, -1, cx),
                                cx,
                            ))
                        })
                        .when(idx + 1 == total, |el| {
                            el.child(div().w(px(34.0)).flex_none())
                        })
                        .when(idx + 1 < total, |el| {
                            el.child(icon_only_button(
                                SharedString::from(format!("sb-dn-{idx}")),
                                "icons/chevron-down.svg",
                                p,
                                move |app, _, cx| app.move_sidebar_library(&ok_dn, 1, cx),
                                cx,
                            ))
                        })
                        .child(toggle_switch(
                            SharedString::from(format!("sb-vis-{idx}")),
                            !hidden,
                            p,
                            move |app, _, cx| app.toggle_sidebar_hidden(&hk_clone, cx),
                            cx,
                        )),
                )
                .into_any_element(),
        );
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .when(rows.is_empty(), |el| {
            el.child(
                div()
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child("Connect a server to choose which libraries appear here."),
            )
        })
        .children(rows)
        .into_any_element()
}

fn render_home_layout(this: &CinlumApp, p: Palette, cx: &mut Context<CinlumApp>) -> AnyElement {
    let hubs = ordered_home_hubs(&this.all_hubs, &this.settings);
    let mut rows: Vec<AnyElement> = Vec::new();

    let total = hubs.len();
    for (idx, hub) in hubs.iter().enumerate() {
        let sec_id = home_section_id(hub);
        let hidden = this.settings.hidden_home_sections.contains(&sec_id);
        let s1 = sec_id.clone();
        let s2 = sec_id.clone();
        let s3 = sec_id.clone();

        rows.push(
            div()
                .id(SharedString::from(format!("home-layout-row-{idx}")))
                .px(px(10.0))
                .py(px(12.0))
                .rounded(px(8.0))
                .hover(|s| s.bg(p.surface))
                .gap(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .text_color(if hidden { p.text_subtle } else { p.text })
                        .child(SharedString::from(hub.title.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .items_center()
                        .flex()
                        .gap_1()
                        .when(idx == 0, |el| el.child(div().w(px(34.0)).flex_none()))
                        .when(idx > 0, |el| {
                            el.child(icon_only_button(
                                SharedString::from(format!("hm-up-{idx}")),
                                "icons/chevron-up.svg",
                                p,
                                move |app, _, cx| app.move_home_section(&s1, -1, cx),
                                cx,
                            ))
                        })
                        .when(idx + 1 == total, |el| {
                            el.child(div().w(px(34.0)).flex_none())
                        })
                        .when(idx + 1 < total, |el| {
                            el.child(icon_only_button(
                                SharedString::from(format!("hm-dn-{idx}")),
                                "icons/chevron-down.svg",
                                p,
                                move |app, _, cx| app.move_home_section(&s2, 1, cx),
                                cx,
                            ))
                        })
                        .child(toggle_switch(
                            SharedString::from(format!("hm-vis-{idx}")),
                            !hidden,
                            p,
                            move |app, _, cx| app.toggle_home_section_hidden(&s3, cx),
                            cx,
                        )),
                )
                .into_any_element(),
        );
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .children(rows)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_edit_user_access_modal(
    this: &CinlumApp,
    server_id: &str,
    user: &cinlum_core::AdminManagedUser,
    enabled_sections: &std::collections::HashSet<i64>,
    allow_sync: bool,
    allow_channels: bool,
    allow_tuners: bool,
    allow_camera_upload: bool,
    allow_subtitle_admin: bool,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    if !this.secondary.share_unchanged(server_id, user) {
        return modal_shell("Manage Access",520.,p,div().flex().flex_col().gap_3()
            .child("Library access changed or could not be loaded. Refresh and reopen the editor before saving.")
            .child(secondary_button("retry-share","Retry",p,|app,_,cx|app.load_admin_dashboard(false,cx),cx))
            .into_any_element(),cx);
    }
    let sec_rows: Vec<AnyElement> = user
        .sections
        .iter()
        .map(|sec| {
            let sid = sec.section_id;
            let on = enabled_sections.contains(&sid);
            div()
                .id(SharedString::from(format!("acc-sec-{sid}")))
                .p(px(8.0))
                .rounded(px(8.0))
                .hover(|s| s.bg(p.surface_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(ActiveModal::EditUserAccess {
                        enabled_sections, ..
                    }) = &mut app.modal
                    {
                        if !enabled_sections.remove(&sid) {
                            enabled_sections.insert(sid);
                        }
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text)
                        .child(SharedString::from(sec.title.clone())),
                )
                .child(badge_pill(
                    if on { "SHARED" } else { "OFF" },
                    if on { p.accent } else { p.elevated },
                    if on { p.accent_text } else { p.text_subtle },
                ))
                .into_any_element()
        })
        .collect();

    let srv_save = server_id.to_string();
    let user_id = user.user_id.clone();
    let ss_id = user.shared_server_id.clone().unwrap_or_default();
    let uname = user.name.clone();
    let sec_ids: Vec<i64> = {
        let mut v: Vec<i64> = enabled_sections.iter().copied().collect();
        v.sort();
        v
    };

    modal_shell(
        &format!("Manage Access: {}", user.name),
        520.0,
        p,
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .id("edit-access-scroll")
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(sec_rows)
                    .child(div().h(px(1.0)).bg(p.border))
                    .child(perm_toggle(
                        "Allow Downloads / Sync",
                        allow_sync,
                        p,
                        |m| {
                            if let ActiveModal::EditUserAccess { allow_sync, .. } = m {
                                *allow_sync = !*allow_sync;
                            }
                        },
                        cx,
                    ))
                    .child(perm_toggle(
                        "Allow Live TV & DVR Tuners",
                        allow_tuners,
                        p,
                        |m| {
                            if let ActiveModal::EditUserAccess { allow_tuners, .. } = m {
                                *allow_tuners = !*allow_tuners;
                            }
                        },
                        cx,
                    ))
                    .child(perm_toggle(
                        "Allow Channels",
                        allow_channels,
                        p,
                        |m| {
                            if let ActiveModal::EditUserAccess { allow_channels, .. } = m {
                                *allow_channels = !*allow_channels;
                            }
                        },
                        cx,
                    ))
                    .child(perm_toggle(
                        "Allow Subtitle Admin",
                        allow_subtitle_admin,
                        p,
                        |m| {
                            if let ActiveModal::EditUserAccess {
                                allow_subtitle_admin,
                                ..
                            } = m
                            {
                                *allow_subtitle_admin = !*allow_subtitle_admin;
                            }
                        },
                        cx,
                    ))
                    .child(perm_toggle(
                        "Allow Camera Upload",
                        allow_camera_upload,
                        p,
                        |m| {
                            if let ActiveModal::EditUserAccess {
                                allow_camera_upload,
                                ..
                            } = m
                            {
                                *allow_camera_upload = !*allow_camera_upload;
                            }
                        },
                        cx,
                    ))
                    .child(this.admin_filter_movies_input.clone())
                    .child(this.admin_filter_tv_input.clone())
                    .child(this.admin_filter_music_input.clone()),
            )
            .when_some(this.profile_error.clone(), |el, error| {
                el.child(div().text_color(p.danger).child(SharedString::from(error)))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(secondary_button(
                        "edit-acc-cancel",
                        "Cancel",
                        p,
                        |app, _, cx| app.close_modal(cx),
                        cx,
                    ))
                    .child(primary_icon_button(
                        "edit-acc-save",
                        Some("icons/check.svg"),
                        if this.dialog_request.loading() {
                            "Saving…"
                        } else {
                            "Save Changes"
                        },
                        p,
                        move |app, _, cx| {
                            let fm = app.admin_filter_movies_input.read(cx).text().to_string();
                            let ftv = app.admin_filter_tv_input.read(cx).text().to_string();
                            let fmu = app.admin_filter_music_input.read(cx).text().to_string();
                            let update = AdminUserAccessUpdate {
                                shared_server_id: ss_id.clone(),
                                library_section_ids: sec_ids.clone(),
                                allow_sync,
                                allow_channels,
                                allow_tuners,
                                allow_camera_upload,
                                allow_subtitle_admin,
                                filter_movies: fm,
                                filter_television: ftv,
                                filter_music: fmu,
                            };
                            app.admin_update_user_access(
                                srv_save.clone(),
                                user_id.clone(),
                                update,
                                uname.clone(),
                                cx,
                            );
                        },
                        cx,
                    )),
            )
            .into_any_element(),
        cx,
    )
}

fn render_create_managed_user_modal(
    this: &CinlumApp,
    server_id: &str,
    sections: Option<&[cinlum_core::AdminSectionAccess]>,
    selected_sections: &std::collections::HashSet<i64>,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let sec_rows: Vec<AnyElement> = sections
        .unwrap_or_default()
        .iter()
        .map(|sec| {
            let sid = sec.section_id;
            let on = selected_sections.contains(&sid);
            div()
                .id(SharedString::from(format!("newu-sec-{sid}")))
                .p(px(8.0))
                .rounded(px(8.0))
                .hover(|s| s.bg(p.surface_hover))
                .cursor_pointer()
                .flex()
                .justify_between()
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.dialog_request.loading() {
                        return;
                    }
                    if let Some(ActiveModal::CreateManagedUser {
                        selected_sections, ..
                    }) = &mut app.modal
                    {
                        if !selected_sections.remove(&sid) {
                            selected_sections.insert(sid);
                        }
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text)
                        .child(SharedString::from(sec.title.clone())),
                )
                .child(badge_pill(
                    if on { "YES" } else { "NO" },
                    if on { p.accent } else { p.elevated },
                    if on { p.accent_text } else { p.text_subtle },
                ))
                .into_any_element()
        })
        .collect();

    let srv_id = server_id.to_string();
    let ids: Vec<i64> = {
        let mut v: Vec<i64> = selected_sections.iter().copied().collect();
        v.sort();
        v
    };

    modal_shell(
        "Create Managed Plex Home Profile",
        460.0,
        p,
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(this.admin_new_user_input.clone())
            .child(this.admin_pin_input.clone())
            .when_some(this.profile_error.clone(), |el, error| {
                el.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.danger)
                        .child(SharedString::from(error)),
                )
            })
            .child(
                div()
                    .id("newu-sec-scroll")
                    .child(match sections {
                        None => "Could not load shareable libraries.",
                        Some([]) => "No libraries are available to share.",
                        Some(_) => "Select at least one library to share.",
                    })
                    .when(sections.is_none(), |el| {
                        el.child(secondary_button(
                            "newu-retry-libraries",
                            "Retry libraries",
                            p,
                            |app, _, cx| app.load_admin_dashboard(false, cx),
                            cx,
                        ))
                    })
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(sec_rows),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(!this.dialog_request.loading(), |el| {
                        el.child(secondary_button(
                            "newu-cancel",
                            "Cancel",
                            p,
                            |app, _, cx| app.close_modal(cx),
                            cx,
                        ))
                    })
                    .when(sections.is_some_and(|s| !s.is_empty()), |el| {
                        el.child(primary_icon_button(
                            "newu-create",
                            Some("icons/user-plus.svg"),
                            if this.dialog_request.loading() {
                                "Creating…"
                            } else {
                                "Create Profile"
                            },
                            p,
                            move |app, _, cx| {
                                let name =
                                    app.admin_new_user_input.read(cx).text().trim().to_string();
                                if !name.is_empty() {
                                    app.admin_create_managed_user(
                                        srv_id.clone(),
                                        name,
                                        ids.clone(),
                                        cx,
                                    );
                                }
                            },
                            cx,
                        ))
                    }),
            )
            .into_any_element(),
        cx,
    )
}

fn perm_toggle(
    label: &'static str,
    on: bool,
    p: Palette,
    mutate: impl Fn(&mut ActiveModal) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("perm-{label}")))
        .p(px(8.0))
        .rounded(px(8.0))
        .hover(|s| s.bg(p.surface_hover))
        .cursor_pointer()
        .flex()
        .justify_between()
        .on_click(cx.listener(move |app, _, _, cx| {
            if let Some(m) = &mut app.modal {
                mutate(m);
                cx.notify();
            }
        }))
        .child(div().text_size(px(13.0)).text_color(p.text).child(label))
        .child(badge_pill(
            if on { "ON" } else { "OFF" },
            if on { p.accent } else { p.elevated },
            if on { p.accent_text } else { p.text_subtle },
        ))
        .into_any_element()
}

fn modal_shell(
    title: &str,
    width: f32,
    p: Palette,
    body: AnyElement,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    velorra::modal_shell(
        title.to_string(),
        width,
        p,
        body,
        |app, _, cx| {
            app.close_modal(cx);
        },
        cx,
    )
}

#[derive(Clone, Copy)]
enum SettingValue {
    PlayOnVideoSelect(bool),
    Quality(TranscodeQuality),
    CacheAhead(CacheAhead),
    CacheBehind(CacheBehind),
    Channels(AudioChannelLimit),
    Intro(SkipMode),
    Recap(SkipMode),
    Credits(SkipMode),
    Delay(u16),
    Fit(VideoFit),
    SubtitleColor(&'static str),
    Shader(&'static str),
}

impl SettingValue {
    fn apply(self, settings: &mut AppSettings) {
        match self {
            Self::CacheAhead(v) => settings.cache_ahead = v,
            Self::CacheBehind(v) => settings.cache_behind = v,
            Self::PlayOnVideoSelect(v) => settings.play_on_video_select = v,
            Self::Quality(v) => settings.transcode_quality = v,
            Self::Channels(v) => settings.audio_channel_limit = v,
            Self::Intro(v) => {
                settings.skip_intro_mode = Some(v);
                settings.auto_skip_intro = v == SkipMode::AutoSkip;
            }
            Self::Recap(v) => settings.skip_recap_mode = Some(v),
            Self::Credits(v) => {
                settings.skip_credits_mode = Some(v);
                settings.auto_skip_credits = v == SkipMode::AutoSkip;
            }
            Self::Delay(v) => settings.auto_skip_delay_seconds = Some(v),
            Self::Fit(v) => settings.playback_defaults.fit = v,
            Self::SubtitleColor(v) => settings.subtitle_color_hex = v.into(),
            Self::Shader(v) => settings.shader_preset = v.into(),
        }
    }
}

pub(super) const REWIND_LIMITS: [CacheBehind; 6] = [
    CacheBehind::Off,
    CacheBehind::Mib25,
    CacheBehind::Mib50,
    CacheBehind::Mib128,
    CacheBehind::Mib256,
    CacheBehind::Mib512,
];

pub(super) fn rewind_label(limit: CacheBehind) -> &'static str {
    match limit {
        CacheBehind::Off => "Off",
        CacheBehind::Mib25 => "25 MiB",
        CacheBehind::Mib50 => "50 MiB",
        CacheBehind::Mib128 => "128 MiB",
        CacheBehind::Mib256 => "256 MiB",
        CacheBehind::Mib512 => "512 MiB",
    }
}

pub(super) const BUFFER_TARGETS: [CacheAhead; 5] = [
    CacheAhead::Automatic,
    CacheAhead::ThirtySeconds,
    CacheAhead::OneMinute,
    CacheAhead::TwoMinutes,
    CacheAhead::FiveMinutes,
];

pub(super) fn cache_label(target: CacheAhead) -> &'static str {
    match target {
        CacheAhead::Automatic => "Automatic",
        CacheAhead::ThirtySeconds => "30 seconds",
        CacheAhead::OneMinute => "1 minute",
        CacheAhead::TwoMinutes => "2 minutes",
        CacheAhead::FiveMinutes => "5 minutes",
    }
}

fn quality_label(quality: TranscodeQuality) -> &'static str {
    match quality {
        TranscodeQuality::Original => "Original",
        TranscodeQuality::P1080Mbps20 => "1080p · 20 Mbps",
        TranscodeQuality::P1080Mbps12 => "1080p · 12 Mbps",
        TranscodeQuality::P1080Mbps8 => "1080p · 8 Mbps",
        TranscodeQuality::P720Mbps4 => "720p · 4 Mbps",
        TranscodeQuality::P720Mbps2 => "720p · 2 Mbps",
        TranscodeQuality::P480Mbps1_5 => "480p · 1.5 Mbps",
        TranscodeQuality::P360Kbps720 => "360p · 720 Kbps",
        TranscodeQuality::P240Kbps320 => "240p · 320 Kbps",
    }
}

fn countdown_label(delay: Option<u16>) -> String {
    match delay.unwrap_or(5) {
        0 => "Immediately".into(),
        1 => "1 second".into(),
        n => format!("{n} seconds"),
    }
}

#[test]
fn countdown_preserves_nonpreset_delays_and_default() {
    assert_eq!(countdown_label(None), "5 seconds");
    assert_eq!(countdown_label(Some(0)), "Immediately");
    assert_eq!(countdown_label(Some(1)), "1 second");
    assert_eq!(countdown_label(Some(14)), "14 seconds");
}

fn setting_select(
    this: &CinlumApp,
    id: &'static str,
    label: impl Into<SharedString>,
    options: Vec<(&'static str, SettingValue)>,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let expanded = this.settings_menu == Some(id);
    let options = options
        .into_iter()
        .map(|(text, value)| (SharedString::from(text), value))
        .collect();
    select_menu(
        id,
        label,
        expanded,
        options,
        p,
        move |app, _, cx| {
            app.settings_menu = if expanded { None } else { Some(id) };
            cx.notify();
        },
        |app, _, cx| {
            app.settings_menu = None;
            cx.notify();
        },
        |app, value, window, cx| {
            let old = app.settings.clone();
            value.apply(&mut app.settings);
            app.settings_menu = None;
            app.playback_settings_changed(&old, cx);
            if old.transcode_quality != app.settings.transcode_quality {
                app.video_change_quality(app.settings.transcode_quality, None, window, cx);
            }
        },
        cx,
    )
}

fn toggle_button(
    id: &'static str,
    on: bool,
    p: Palette,
    on_click: impl Fn(&mut CinlumApp, &mut gpui::Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    toggle_switch(id, on, p, on_click, cx)
}
