use super::player::{place_player_menu, player_menu_surface, popover_row};
use crate::views::icon_svg;
use crate::{
    app::CinlumApp,
    state::{PlayerPanel, VideoFit},
    theme::{Palette, format_duration_ms},
};
use cinlum_core::{AudioChannelLimit, TranscodeQuality};
use gpui::{AnyElement, Context, MouseButton, SharedString, Window, div, prelude::*, px};
use std::sync::Arc;

pub fn render_panel(
    this: &CinlumApp,
    window: &Window,
    p: Palette,
    cx: &mut Context<CinlumApp>,
) -> Option<AnyElement> {
    let v = this.active_video.as_ref()?;
    let panel = v.panel?;
    let mut rows = Vec::new();
    let title = match panel {
        PlayerPanel::Settings => "Playback settings",
        PlayerPanel::Zoom => "Zoom & framing",
        PlayerPanel::Speed => "Playback speed",
        PlayerPanel::Quality => "Version & quality",
        PlayerPanel::Sync => "Audio & subtitle sync",
        PlayerPanel::Sleep => "Sleep timer",
        PlayerPanel::SubtitleStyle => "Subtitle appearance",
        PlayerPanel::SubtitleSearch => "Find subtitles",
        PlayerPanel::AudioOutput => "Audio output",
        PlayerPanel::Queue => "Episodes & queue",
        PlayerPanel::Video => "Picture & sound",
        PlayerPanel::Shortcuts => "Keyboard shortcuts",
    };
    match panel {
        PlayerPanel::Settings => {
            for (dest, title, value) in [
                (
                    PlayerPanel::Zoom,
                    "Zoom & framing",
                    format!("{}% · {:?}", (v.zoom * 100.0).round() as i32, v.fit_mode),
                ),
                (
                    PlayerPanel::Speed,
                    "Playback speed",
                    format!("{}x", v.speed),
                ),
                (
                    PlayerPanel::Quality,
                    "Version & quality",
                    if v.session.is_direct_play {
                        "Original".into()
                    } else {
                        "Transcoding".into()
                    },
                ),
                (
                    PlayerPanel::Sync,
                    "Audio & subtitle sync",
                    format!("{} / {} ms", v.audio_delay_ms, v.subtitle_delay_ms),
                ),
                (
                    PlayerPanel::SubtitleStyle,
                    "Subtitle appearance",
                    format!("{} px", this.settings.subtitle_font_size),
                ),
                (
                    PlayerPanel::SubtitleSearch,
                    "Find subtitles",
                    "Online search".into(),
                ),
                (
                    PlayerPanel::Sleep,
                    "Sleep timer",
                    if v.sleep_at_end {
                        "End of video".into()
                    } else if let Some(deadline) = v.sleep_deadline {
                        format_duration_ms(
                            deadline
                                .saturating_duration_since(std::time::Instant::now())
                                .as_millis() as i64,
                        )
                    } else {
                        "Off".into()
                    },
                ),
                (
                    PlayerPanel::AudioOutput,
                    "Audio output",
                    "Device & channels".into(),
                ),
                (PlayerPanel::Video, "Picture & sound", "Adjustments".into()),
                (
                    PlayerPanel::Queue,
                    "Episodes & queue",
                    format!("{} items", v.queue.len()),
                ),
                (
                    PlayerPanel::Shortcuts,
                    "Keyboard shortcuts",
                    "View all".into(),
                ),
            ] {
                if dest == PlayerPanel::SubtitleSearch && !v.supports_subtitle_search() {
                    if v.online_plex_video() {
                        rows.push(note(p, "Subtitle downloads are unavailable because Plex did not identify the playing file."));
                    }
                    continue;
                }
                rows.push(navigation_row(
                    format!("settings-{dest:?}"),
                    title.into(),
                    Some(value),
                    dest,
                    p,
                    move |app, _, cx| {
                        if let Some(v) = &mut app.active_video {
                            v.panel = Some(dest);
                        }
                        cx.notify();
                    },
                    cx,
                ));
            }
            rows.push(popover_row(
                "player-screenshot".into(),
                "Save video screenshot".into(),
                Some("PNG".into()),
                false,
                p,
                |app, _, cx| app.video_screenshot(cx),
                cx,
            ));
            rows.push(popover_row(
                "player-autoplay".into(),
                "Auto-play next episode".into(),
                Some(
                    if this.settings.auto_play_next {
                        "On"
                    } else {
                        "Off"
                    }
                    .into(),
                ),
                this.settings.auto_play_next,
                p,
                |app, _, cx| {
                    app.settings.auto_play_next = !app.settings.auto_play_next;
                    app.persist_settings(cx);
                },
                cx,
            ));
        }
        PlayerPanel::Zoom => {
            rows.push(value_label(
                p,
                "Zoom",
                &format!("{}%", (v.zoom * 100.0).round() as i32),
            ));
            rows.push(slider(
                "zoom-control",
                v.zoom,
                0.5,
                3.0,
                p,
                |app, value, cx| app.video_set_zoom(value, cx),
                cx,
            ));
            rows.push(
                div()
                    .flex()
                    .gap_2()
                    .children([0.75, 1.0, 1.25, 1.5, 2.0].into_iter().map(|scale| {
                        let selected = (scale - v.zoom).abs() < 0.01;
                        small_button(
                            format!("zoom-{scale}"),
                            format!("{}%", (scale * 100.0) as i32),
                            selected,
                            p,
                            move |app, _, cx| app.video_set_zoom(scale, cx),
                            cx,
                        )
                    }))
                    .into_any_element(),
            );
            for (fit, label) in [
                (VideoFit::Fit, "Fit · show the whole picture"),
                (VideoFit::Fill, "Fill · crop to the window"),
                (VideoFit::Stretch, "Stretch · fill without borders"),
            ] {
                rows.push(popover_row(
                    format!("fit-{fit:?}"),
                    label.into(),
                    None,
                    v.fit_mode == fit,
                    p,
                    move |app, _, cx| app.video_set_fit(fit, cx),
                    cx,
                ));
            }
            rows.push(note(p, &crate::playback::zoom_help(&this.settings.hotkeys)));
        }
        PlayerPanel::Speed => {
            for speed in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
                rows.push(popover_row(
                    format!("speed-{speed}"),
                    if speed == 1.0 {
                        "Normal · 1x".into()
                    } else {
                        format!("{speed}x")
                    },
                    None,
                    (v.speed - speed).abs() < 0.01,
                    p,
                    move |app, _, cx| app.video_set_speed(speed, cx),
                    cx,
                ));
            }
        }
        PlayerPanel::Sync => {
            for subtitle in [false, true] {
                let value = if subtitle {
                    v.subtitle_delay_ms
                } else {
                    v.audio_delay_ms
                };
                let label = if subtitle {
                    "Subtitle delay"
                } else {
                    "Audio delay"
                };
                rows.push(value_label(p, label, &format!("{value:+} ms")));
                rows.push(
                    div()
                        .flex()
                        .gap_2()
                        .child(small_button(
                            format!("sync-minus-{subtitle}"),
                            "−50 ms".into(),
                            false,
                            p,
                            move |app, _, cx| app.video_set_sync(subtitle, value - 50, cx),
                            cx,
                        ))
                        .child(small_button(
                            format!("sync-reset-{subtitle}"),
                            "Reset".into(),
                            value == 0,
                            p,
                            move |app, _, cx| app.video_set_sync(subtitle, 0, cx),
                            cx,
                        ))
                        .child(small_button(
                            format!("sync-plus-{subtitle}"),
                            "+50 ms".into(),
                            false,
                            p,
                            move |app, _, cx| app.video_set_sync(subtitle, value + 50, cx),
                            cx,
                        ))
                        .into_any_element(),
                );
                rows.push(slider(
                    if subtitle {
                        "subtitle-delay"
                    } else {
                        "audio-delay"
                    },
                    value as f64,
                    -10_000.0,
                    10_000.0,
                    p,
                    move |app, value, cx| {
                        app.video_set_sync(subtitle, (value / 50.0).round() as i32 * 50, cx)
                    },
                    cx,
                ));
            }
            rows.push(note(p, "Positive values play audio or show subtitles later. Offsets and track choices are remembered per title when enabled."));
        }
        PlayerPanel::Sleep => {
            if !this.can_control_video() {
                rows.push(note(p, "Timed pause requires room playback control."));
            }
            for minutes in [None, Some(15), Some(30), Some(45), Some(60), Some(90)] {
                if minutes.is_some() && !this.can_control_video() {
                    continue;
                }
                rows.push(popover_row(
                    format!("sleep-{minutes:?}"),
                    minutes
                        .map(|m| format!("{m} minutes"))
                        .unwrap_or("Off".into()),
                    None,
                    minutes.is_none() && v.sleep_deadline.is_none() && !v.sleep_at_end,
                    p,
                    move |app, _, cx| app.video_sleep_timer(minutes, false, cx),
                    cx,
                ));
            }
            rows.push(popover_row(
                "sleep-end".into(),
                "At the end of this video".into(),
                None,
                v.sleep_at_end,
                p,
                |app, _, cx| app.video_sleep_timer(None, true, cx),
                cx,
            ));
            if let Some(deadline) = v.sleep_deadline {
                rows.push(note(
                    p,
                    &format!(
                        "Pauses playback in {}",
                        format_duration_ms(
                            deadline
                                .saturating_duration_since(std::time::Instant::now())
                                .as_millis() as i64
                        )
                    ),
                ));
            }
        }
        PlayerPanel::Quality => {
            rows.push(section(p, "Buffer ahead"));
            for target in super::settings::BUFFER_TARGETS {
                let label = super::settings::cache_label(target);
                rows.push(popover_row(
                    format!("buffer-{label}"),
                    label.into(),
                    None,
                    this.settings.cache_ahead == target,
                    p,
                    move |app, _, cx| {
                        let old = app.settings.clone();
                        app.settings.cache_ahead = target;
                        app.playback_settings_changed(&old, cx);
                    },
                    cx,
                ));
            }
            rows.push(note(
                p,
                "Uses up to 4 GiB of RAM depending on the target and available memory.",
            ));
            rows.push(section(p, "Buffer behind"));
            for limit in super::settings::REWIND_LIMITS {
                let label = super::settings::rewind_label(limit);
                rows.push(popover_row(
                    format!("rewind-{label}"),
                    label.into(),
                    None,
                    this.settings.cache_behind == limit,
                    p,
                    move |app, _, cx| {
                        let old = app.settings.clone();
                        app.settings.cache_behind = limit;
                        app.playback_settings_changed(&old, cx);
                    },
                    cx,
                ));
            }
            rows.push(note(
                p,
                "Keeps played media for quick rewinds, separate from Buffer Ahead.",
            ));
            if v.item.media_type == cinlum_core::MediaType::Channel {
                rows.push(note(p, "Live channel · tuner quality"));
            } else if v.session.is_offline {
                rows.push(note(p, "Downloaded file · original quality"));
            } else {
                if let Some(detail) = &v.detail
                    && detail.versions.len() > 1
                {
                    rows.push(section(p, "Versions"));
                    for version in &detail.versions {
                        let id = version.id.clone();
                        let quality = v.quality;
                        if id != v.session.version_id
                            && !crate::state::RoomMedia::permits_launch(
                                None,
                                this.engine.wt_state().as_ref(),
                            )
                        {
                            rows.push(note(p, &format!("{} · Host only", version.title)));
                            continue;
                        }
                        rows.push(popover_row(
                            format!("player-version-{id}"),
                            version.title.clone(),
                            version.container.clone(),
                            v.session.version_id == id,
                            p,
                            move |app, window, cx| {
                                app.video_change_quality(quality, Some(id.clone()), window, cx)
                            },
                            cx,
                        ));
                    }
                }
                rows.push(section(p, "Streaming quality"));
                for (quality, label) in [
                    (TranscodeQuality::Original, "Original"),
                    (TranscodeQuality::P1080Mbps20, "1080p · 20 Mbps"),
                    (TranscodeQuality::P1080Mbps12, "1080p · 12 Mbps"),
                    (TranscodeQuality::P1080Mbps8, "1080p · 8 Mbps"),
                    (TranscodeQuality::P720Mbps4, "720p · 4 Mbps"),
                    (TranscodeQuality::P720Mbps2, "720p · 2 Mbps"),
                    (TranscodeQuality::P480Mbps1_5, "480p · 1.5 Mbps"),
                    (TranscodeQuality::P360Kbps720, "360p · 720 Kbps"),
                    (TranscodeQuality::P240Kbps320, "240p · 320 Kbps"),
                ] {
                    rows.push(popover_row(
                        format!("quality-{quality:?}"),
                        label.into(),
                        None,
                        v.quality == quality
                            && v.error.is_none()
                            && v.player
                                .as_ref()
                                .is_some_and(|player| v.transitioning || !player.is_loading()),
                        p,
                        move |app, window, cx| app.video_change_quality(quality, None, window, cx),
                        cx,
                    ));
                }
                rows.push(note(
                    p,
                    "Changing version or quality keeps your current position and play/pause state.",
                ));
            }
        }
        PlayerPanel::SubtitleStyle => {
            rows.push(value_label(
                p,
                "Text size",
                &format!("{} px", this.settings.subtitle_font_size),
            ));
            rows.push(slider(
                "subtitle-size",
                this.settings.subtitle_font_size as f64,
                18.0,
                72.0,
                p,
                |app, size, cx| {
                    app.settings.subtitle_font_size = size.round() as i32;
                    if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                        p.set_double("sub-font-size", size);
                    }
                    app.persist_settings(cx);
                },
                cx,
            ));
            rows.push(value_label(
                p,
                "Background",
                &format!(
                    "{}%",
                    (this.settings.subtitle_bg_opacity * 100.0).round() as i32
                ),
            ));
            rows.push(slider(
                "subtitle-background",
                this.settings.subtitle_bg_opacity,
                0.0,
                1.0,
                p,
                |app, opacity, cx| {
                    app.settings.subtitle_bg_opacity = opacity;
                    if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                        p.set_string(
                            "sub-back-color",
                            &format!("#{:02X}000000", (opacity * 255.0) as u8),
                        );
                    }
                    app.persist_settings(cx);
                },
                cx,
            ));
            rows.push(value_label(
                p,
                "Vertical position",
                &format!("{}%", v.subtitle_position),
            ));
            rows.push(slider(
                "subtitle-position",
                v.subtitle_position as f64,
                0.0,
                100.0,
                p,
                |app, position, cx| {
                    if let Some(v) = &mut app.active_video {
                        v.subtitle_position = position.round() as i32;
                        if let Some(p) = &v.player {
                            p.set_double("sub-pos", position);
                        }
                    }
                    cx.notify();
                },
                cx,
            ));
            for (color, label) in [
                ("#FFFFFF", "White"),
                ("#FFE066", "Yellow"),
                ("#A7F3D0", "Mint"),
            ] {
                rows.push(popover_row(
                    format!("sub-color-{label}"),
                    label.into(),
                    None,
                    this.settings.subtitle_color_hex == color,
                    p,
                    move |app, _, cx| {
                        app.settings.subtitle_color_hex = color.into();
                        if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                            p.set_string("sub-color", color);
                        }
                        app.persist_settings(cx);
                    },
                    cx,
                ));
            }
        }
        PlayerPanel::SubtitleSearch if v.video_requests.part_changed => {
            rows.push(note(p, "Subtitle downloaded. The Plex file changed. Restart playback to load its subtitles."));
        }
        PlayerPanel::SubtitleSearch => {
            rows.push(this.subtitle_query_input.clone().into_any_element());
            rows.push(this.subtitle_language_input.clone().into_any_element());
            rows.push(small_button(
                "search-online-subtitles".into(),
                if v.subtitle_search_busy {
                    "Searching…"
                } else {
                    "Search"
                }
                .into(),
                false,
                p,
                |app, _, cx| app.video_search_subtitles(cx),
                cx,
            ));
            if let Some(error) = &v.subtitle_search_error {
                rows.push(note(p, error));
            } else if v.subtitle_search_complete
                && !v.subtitle_search_busy
                && v.online_subtitles.is_empty()
            {
                rows.push(note(
                    p,
                    "No subtitles found. Try a different query or language.",
                ));
            }
            if let Some(criteria) = &v.subtitle_criteria
                && !v.online_subtitles.is_empty()
            {
                rows.push(note(p, criteria));
            }
            for result in &v.online_subtitles {
                let result = result.clone();
                rows.push(popover_row(
                    format!("online-sub-{}", result.id),
                    if v.video_requests.needs_refresh(&result.download_key) {
                        format!("Retry refresh · {}", result.title)
                    } else {
                        result.title.clone()
                    },
                    Some(format!("{} · {}", result.language, result.codec)),
                    false,
                    p,
                    move |app, _, cx| app.video_download_subtitle(result.clone(), cx),
                    cx,
                ));
            }
            rows.push(note(p, "Searches your Plex subtitle provider. Choose a result to download it, then select the downloaded track from the Subtitles menu. Use a language code such as en or de."));
        }
        PlayerPanel::AudioOutput => {
            rows.push(section(p, "Output device"));
            for (id, label) in std::iter::once(("auto".to_string(), "System default".to_string()))
                .chain(
                    v.audio_devices
                        .clone()
                        .into_iter()
                        .filter(|(id, _)| id != "auto"),
                )
            {
                if v.player.is_none() || v.transitioning {
                    rows.push(note(p, &format!("{label} · Unavailable")));
                    continue;
                }
                rows.push(popover_row(
                    format!("audio-device-{id}"),
                    label,
                    None,
                    v.audio_device == id,
                    p,
                    move |app, _, cx| {
                        if let Some(v) = &mut app.active_video
                            && !v.transitioning
                            && let Some(p) = &v.player
                        {
                            match p.try_set_string("audio-device", &id) {
                                Ok(()) => v.audio_device = id.clone(),
                                Err(error) => CinlumApp::set_video_toast(
                                    v,
                                    format!("Could not change audio device: {error}"),
                                ),
                            }
                        }
                        cx.notify();
                    },
                    cx,
                ));
            }
            rows.push(section(p, "Channels"));
            for (limit, label, value) in [
                (AudioChannelLimit::Auto, "Automatic", "auto"),
                (AudioChannelLimit::Surround51, "5.1 surround", "5.1"),
                (AudioChannelLimit::Stereo, "Stereo", "stereo"),
            ] {
                rows.push(popover_row(
                    format!("channels-{label}"),
                    label.into(),
                    None,
                    this.settings.audio_channel_limit == limit,
                    p,
                    move |app, _, cx| {
                        app.settings.audio_channel_limit = limit;
                        if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                            p.set_string("audio-channels", value);
                        }
                        app.persist_settings(cx);
                    },
                    cx,
                ));
            }
        }
        PlayerPanel::Queue => {
            if v.queue.is_empty() {
                rows.push(note(p, "No episode queue for this video."));
            }
            let can_launch = this.can_advance_video();
            if !can_launch && !v.queue.is_empty() {
                rows.push(note(
                    p,
                    "Only the Watch Together host can start another episode.",
                ));
            }
            for item in &v.queue {
                if !can_launch {
                    rows.push(value_label(
                        p,
                        &item.title,
                        &crate::theme::media_subtitle_line(item),
                    ));
                    continue;
                }
                let item = item.clone();
                rows.push(popover_row(
                    format!("queue-{}", item.id),
                    item.title.clone(),
                    Some(crate::theme::media_subtitle_line(&item)),
                    item.id == v.item.id,
                    p,
                    move |app, window, cx| {
                        if app.can_advance_video() {
                            app.play_item(item.clone(), None, window, cx);
                        }
                    },
                    cx,
                ));
            }
        }
        PlayerPanel::Video => {
            rows.push(section(p, "Shaders"));
            if v.player.as_ref().is_some_and(|p| p.supports_shaders()) {
                for (id, label) in [
                    ("none", "Off"),
                    ("anime4k_fast", "Anime4K Fast"),
                    ("anime4k_hq", "Anime4K High Quality"),
                    ("artcnn", "ArtCNN"),
                    ("nvscaler", "NVIDIA Image Scaling"),
                ] {
                    if !v
                        .player
                        .as_ref()
                        .is_some_and(|p| p.supports_shader_preset(id))
                    {
                        continue;
                    }
                    rows.push(popover_row(
                        format!("shader-{id}"),
                        label.into(),
                        None,
                        this.settings.shader_preset == id,
                        p,
                        move |app, _, cx| app.video_apply_shader(id, cx),
                        cx,
                    ));
                }
            } else {
                rows.push(note(
                    p,
                    "GPU shaders are unavailable with the software video renderer.",
                ));
            }
            rows.push(section(p, "Picture adjustments"));
            for (property, label, range) in [
                ("brightness", "Brightness", 100.0),
                ("contrast", "Contrast", 100.0),
                ("saturation", "Saturation", 100.0),
                ("gamma", "Gamma", 100.0),
            ] {
                let value = v
                    .player
                    .as_ref()
                    .and_then(|p| p.get_double(property))
                    .unwrap_or(0.0);
                rows.push(value_label(p, label, &format!("{value:+.0}")));
                rows.push(slider(
                    property,
                    value,
                    -range,
                    range,
                    p,
                    move |app, value, cx| {
                        if let Some(v) = &mut app.active_video
                            && let Some(p) = &v.player
                        {
                            p.set_double(property, value.round());
                        }
                        cx.notify();
                    },
                    cx,
                ));
            }
            rows.push(small_button(
                "picture-reset".into(),
                "Reset picture adjustments".into(),
                false,
                p,
                |app, _, cx| {
                    if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                        for prop in ["brightness", "contrast", "saturation", "gamma"] {
                            p.set_double(prop, 0.0);
                        }
                    }
                    cx.notify();
                },
                cx,
            ));
            rows.push(popover_row(
                "player-ambient".into(),
                "Ambient lighting".into(),
                None,
                this.settings.ambient_lighting,
                p,
                |app, _, cx| {
                    app.settings.ambient_lighting = !app.settings.ambient_lighting;
                    app.persist_settings(cx);
                },
                cx,
            ));
            rows.push(popover_row(
                "player-normalization".into(),
                "Loudness normalization".into(),
                None,
                this.settings.loudness_normalization,
                p,
                |app, _, cx| {
                    app.settings.loudness_normalization = !app.settings.loudness_normalization;
                    if let Some(p) = app.active_video.as_ref().and_then(|v| v.player.as_ref()) {
                        p.set_normalization(app.settings.loudness_normalization);
                    }
                    app.persist_settings(cx);
                },
                cx,
            ));
        }
        PlayerPanel::Shortcuts => {
            for (action, keys) in crate::playback::player_shortcuts(&this.settings.hotkeys) {
                rows.push(value_label(p, &action, &keys));
            }
            rows.push(note(p, "Esc closes menus before exiting playback."));
        }
    }
    let height: f32 = super::content_bounds(window).size.height.into();
    let panel = player_menu_surface(this, "player-settings-panel", p, cx)
        .w(px(360.0))
        .max_h(px((height - 110.0).max(200.0)))
        .child(
            div()
                .flex_none()
                .px(px(4.0))
                .py(px(3.0))
                .flex()
                .items_center()
                .gap_2()
                .when(panel != PlayerPanel::Settings, |el| {
                    el.child(panel_icon_button(
                        "player-panel-back",
                        "icons/chevron-left.svg",
                        p,
                        |app, _, cx| {
                            if let Some(v) = &mut app.active_video {
                                v.panel = Some(PlayerPanel::Settings);
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(title),
                )
                .child(panel_icon_button(
                    "player-panel-close",
                    "icons/x.svg",
                    p,
                    |app, _, cx| app.close_player_menus(cx),
                    cx,
                )),
        )
        .child(
            div()
                .id(SharedString::from(format!("player-panel-scroll-{panel:?}")))
                .w_full()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(rows),
        )
        .into_any_element();
    Some(place_player_menu(this, panel))
}

fn navigation_row(
    id: String,
    title: String,
    value: Option<String>,
    panel: PlayerPanel,
    p: Palette,
    f: impl Fn(&mut CinlumApp, &mut Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let icon = match panel {
        PlayerPanel::Zoom => "icons/zoom-in.svg",
        PlayerPanel::Speed => "icons/gauge.svg",
        PlayerPanel::Quality => "icons/layers.svg",
        PlayerPanel::Sync => "icons/sliders.svg",
        PlayerPanel::SubtitleStyle => "icons/subtitles.svg",
        PlayerPanel::SubtitleSearch => "icons/search.svg",
        PlayerPanel::Sleep => "icons/stop-circle.svg",
        PlayerPanel::AudioOutput => "icons/audio-lines.svg",
        PlayerPanel::Video => "icons/film.svg",
        PlayerPanel::Queue => "icons/list-music.svg",
        PlayerPanel::Shortcuts => "icons/keyboard.svg",
        PlayerPanel::Settings => "icons/settings.svg",
    };
    div()
        .id(SharedString::from(id))
        .w_full()
        .flex_none()
        .px(px(10.0))
        .py(px(9.0))
        .rounded(px(6.0))
        .hover(|s| s.bg(p.surface_hover))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(icon_svg(icon, 16.0, p.text_muted))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .text_color(p.text)
                .child(SharedString::from(title)),
        )
        .when_some(value, |el, value| {
            el.child(
                div()
                    .max_w(px(110.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child(SharedString::from(value)),
            )
        })
        .child(icon_svg("icons/chevron-right.svg", 13.0, p.text_subtle))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            f(app, window, cx);
        }))
        .into_any_element()
}

fn section(p: Palette, label: &str) -> AnyElement {
    div()
        .pt(px(9.0))
        .pb(px(3.0))
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .px(px(10.0))
        .child(SharedString::from(label.to_string()))
        .into_any_element()
}
fn note(p: Palette, text: &str) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .px(px(10.0))
        .py(px(6.0))
        .text_size(px(11.5))
        .line_height(px(17.0))
        .text_color(p.text_muted)
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}
fn value_label(p: Palette, title: &str, value: &str) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(px(10.0))
        .py(px(7.0))
        .text_size(px(12.5))
        .text_color(p.text)
        .child(SharedString::from(title.to_string()))
        .child(
            div()
                .flex_none()
                .text_color(p.text_muted)
                .child(SharedString::from(value.to_string())),
        )
        .into_any_element()
}
pub fn small_button(
    id: String,
    label: String,
    active: bool,
    p: Palette,
    f: impl Fn(&mut CinlumApp, &mut Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .h(px(30.0))
        .flex_none()
        .px(px(10.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .bg(if active { p.accent_soft() } else { p.surface })
        .hover(|s| s.bg(p.surface_hover))
        .text_color(if active { p.accent } else { p.text })
        .text_size(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .child(SharedString::from(label))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            f(app, window, cx);
        }))
        .into_any_element()
}
fn slider(
    id: &'static str,
    value: f64,
    min: f64,
    max: f64,
    p: Palette,
    f: impl Fn(&mut CinlumApp, f64, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    let owner = cx.entity().downgrade();
    let f = Arc::new(f);
    velorra::Slider::new(id, value, min, max)
        .palette(p)
        .on_change(move |val, _, cx| {
            let f = f.clone();
            let _ = owner.update(cx, |app, cx| f(app, val, cx));
        })
        .into_any_element()
}

fn panel_icon_button(
    id: &'static str,
    icon: &'static str,
    p: Palette,
    f: impl Fn(&mut CinlumApp, &mut Window, &mut Context<CinlumApp>) + 'static,
    cx: &mut Context<CinlumApp>,
) -> AnyElement {
    div()
        .id(id)
        .size(px(30.0))
        .flex_none()
        .rounded(px(7.0))
        .hover(|s| s.bg(p.surface_hover))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .child(icon_svg(icon, 14.0, p.text))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            f(app, window, cx);
        }))
        .into_any_element()
}
