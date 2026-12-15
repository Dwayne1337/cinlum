use cinlum_core::{AppSettings, MediaItem, MediaType, SkipMode, ThemeMode};
pub use velorra::{Palette, SIDEBAR_WIDTH, parse_hex_color};

// Keep the native system face on macOS. Register the same four cuts used
// by Android once per application, before GPUI shapes any window text.
pub struct Inter;
impl gpui::Global for Inter {}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn register_inter(cx: &mut gpui::App) {
    use std::borrow::Cow;
    let fonts: [&[u8]; 4] = [
        include_bytes!("../../../assets/typography/res/font/inter_regular.ttf"),
        include_bytes!("../../../assets/typography/res/font/inter_medium.ttf"),
        include_bytes!("../../../assets/typography/res/font/inter_semibold.ttf"),
        include_bytes!("../../../assets/typography/res/font/inter_bold.ttf"),
    ];
    match cx
        .text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
    {
        Ok(()) => cx.set_global(Inter),
        Err(error) => eprintln!("Using the system font because Inter could not load: {error}"),
    }
}

pub fn to_kit_theme_mode(mode: ThemeMode) -> velorra::ThemeMode {
    match mode {
        ThemeMode::System => velorra::ThemeMode::System,
        ThemeMode::Dark => velorra::ThemeMode::Dark,
        ThemeMode::Oled => velorra::ThemeMode::Oled,
        ThemeMode::Light => velorra::ThemeMode::Light,
    }
}

pub fn palette_from_settings(settings: &AppSettings) -> Palette {
    Palette::from_hex(to_kit_theme_mode(settings.theme_mode), &settings.accent_hex)
}

pub fn palette_for_window(settings: &AppSettings, window: &gpui::Window) -> Palette {
    Palette::for_window(
        to_kit_theme_mode(settings.theme_mode),
        &settings.accent_hex,
        window,
    )
}

fn luminance(color: gpui::Rgba) -> f32 {
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// Pick the higher-contrast edge on a solid accent, including custom colors.
pub fn focus_ring(p: Palette, accent_fill: bool) -> gpui::Rgba {
    if !accent_fill {
        return p.text;
    }
    let lightness = luminance(p.accent) + 0.05;
    if lightness / 0.05 >= 1.05 / lightness {
        gpui::rgb(0x000000)
    } else {
        gpui::rgb(0xffffff)
    }
}

/// Keep the chosen accent for fills. Small text and icons also have to
/// contrast against the tinted background of a selected tab or sidebar row.
pub fn accent_ink(p: Palette) -> gpui::Rgba {
    let surface = if p.is_light() {
        p.sidebar
    } else {
        p.surface_hover
    };
    // The sidebar uses the original tint. Velorra tabs derive theirs
    // from the label color, so test both backgrounds.
    let background = luminance(surface.blend(p.accent_soft())) + 0.05;
    for step in 0..10 {
        let color = p.accent.blend(p.text.alpha(step as f32 / 10.0));
        let ink = luminance(color) + 0.05;
        let tab = luminance(surface.blend(p.with_accent(color).accent_soft())) + 0.05;
        if [background, tab]
            .into_iter()
            .all(|bg| ink.max(bg) / ink.min(bg) >= 4.5)
        {
            return color;
        }
    }
    p.text
}

pub fn format_duration_ms(ms: i64) -> String {
    let total_secs = (ms.max(0)) / 1000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_runtime_short(ms: i64) -> String {
    let mins = (ms.max(0)) / 60_000;
    let h = mins / 60;
    let m = mins % 60;
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        String::new()
    }
}

/// Episode context string matching "Dexter · S05 E05" (or fallback year/subtitle).
pub fn media_subtitle_line(item: &MediaItem) -> String {
    if item.media_type == MediaType::Episode {
        let show = item
            .grandparent_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| item.parent_title.as_deref().filter(|s| !s.is_empty()));
        let code = match (item.parent_index_number, item.index_number) {
            (Some(s), Some(e)) => Some(format!("S{s:02} E{e:02}")),
            (None, Some(e)) => Some(format!("E{e:02}")),
            (Some(s), None) => Some(format!("S{s:02}")),
            _ => None,
        };
        match (show, code) {
            (Some(sh), Some(cd)) => format!("{sh} · {cd}"),
            (Some(sh), None) => sh.to_string(),
            (None, Some(cd)) => cd,
            (None, None) => item.subtitle.clone().unwrap_or_default(),
        }
    } else if let Some(y) = item.year {
        format!("{y}")
    } else {
        item.subtitle
            .clone()
            .or_else(|| item.grandparent_title.clone())
            .unwrap_or_default()
    }
}

pub fn effective_skip_intro(settings: &AppSettings) -> SkipMode {
    settings
        .skip_intro_mode
        .unwrap_or(if settings.auto_skip_intro {
            SkipMode::AutoSkip
        } else {
            SkipMode::ShowButton
        })
}

pub fn effective_skip_recap(settings: &AppSettings) -> SkipMode {
    settings.skip_recap_mode.unwrap_or(SkipMode::ShowButton)
}

pub fn effective_skip_credits(settings: &AppSettings) -> SkipMode {
    settings
        .skip_credits_mode
        .unwrap_or(if settings.auto_skip_credits {
            SkipMode::AutoSkip
        } else {
            SkipMode::ShowButton
        })
}

pub fn skip_mode_label(mode: SkipMode) -> &'static str {
    match mode {
        SkipMode::Disabled => "Disabled",
        SkipMode::ShowButton => "Show Skip Button",
        SkipMode::AutoSkip => "Auto Skip",
    }
}

pub fn relative_time_label(epoch_secs: i64) -> String {
    relative_time_label_at(epoch_secs, jiff::Timestamp::now().as_second())
}

fn relative_time_label_at(epoch_secs: i64, now: i64) -> String {
    if epoch_secs <= 0 {
        return String::new();
    }
    let Ok(timestamp) = jiff::Timestamp::from_second(epoch_secs) else {
        return String::new();
    };
    let diff = now.saturating_sub(epoch_secs).max(0);
    if diff < 60 {
        "Just now".into()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86400 * 30 {
        format!("{}d ago", diff / 86400)
    } else {
        timestamp.strftime("%Y-%m-%d").to_string()
    }
}

pub fn playback_end_time_label(
    duration_ms: i64,
    position_ms: i64,
    speed: f64,
    playing: bool,
) -> Option<String> {
    if !playing {
        return None;
    }
    playback_end_time_label_at(&jiff::ZonedDateTime::now(), duration_ms, position_ms, speed)
}

fn playback_end_time_label_at(
    now: &jiff::ZonedDateTime,
    duration_ms: i64,
    position_ms: i64,
    speed: f64,
) -> Option<String> {
    let remaining_ms = duration_ms.checked_sub(position_ms)?;
    if remaining_ms <= 0 || !speed.is_finite() {
        return None;
    }
    let elapsed_ms = (remaining_ms as f64 / speed.max(0.25)) as i64;
    // Playback is elapsed time, not a calendar span; preserve the local time zone
    // while allowing a daylight-saving transition during a movie.
    let end = now
        .checked_add(jiff::SignedDuration::from_millis(elapsed_ms))
        .ok()?;
    Some(format!("Ends at {}", end.strftime("%H:%M")))
}

pub fn screenshot_file_name(now: &jiff::ZonedDateTime) -> String {
    format!("Cinlum-{}.png", now.strftime("%Y%m%d-%H%M%S-%3f"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cinlum_core::{ExternalIds, MediaBadges, ServerType};

    #[test]
    fn focus_ring_contrasts_with_selected_and_unselected_controls() {
        for palette in [Palette::light(), Palette::dark(), Palette::oled()] {
            for accent in [0xe5a00d, 0x6366f1, 0xffffff, 0x000000, 0x757575] {
                let p = palette.with_accent(gpui::rgb(accent));
                for (active, fill) in [
                    (true, p.accent),
                    (false, p.surface),
                    (false, p.bg),
                    (false, p.surface_hover),
                ] {
                    let a = luminance(focus_ring(p, active)) + 0.05;
                    let b = luminance(fill) + 0.05;
                    assert!(a.max(b) / a.min(b) >= 3.0);
                }
            }
        }
    }

    #[test]
    fn selected_labels_contrast_with_light_and_dark_surfaces() {
        for palette in [Palette::light(), Palette::dark(), Palette::oled()] {
            for accent in [0xe5a00d, 0x6366f1, 0xffffff, 0x000000] {
                let p = palette.with_accent(gpui::rgb(accent));
                let ink = accent_ink(p);
                for surface in [p.bg, p.sidebar, p.surface_hover, p.surface] {
                    for tint in [p.accent_soft(), p.with_accent(ink).accent_soft()] {
                        let a = luminance(ink) + 0.05;
                        let b = luminance(surface.blend(tint)) + 0.05;
                        assert!(a.max(b) / a.min(b) >= 4.5, "{ink:?} on {surface:?}");
                    }
                }
            }
        }
        assert_eq!(accent_ink(Palette::dark()), Palette::dark().accent);
    }

    #[test]
    fn system_theme_tracks_window_appearance_and_respects_overrides() {
        use gpui::WindowAppearance::*;
        for appearance in [Light, VibrantLight, Dark, VibrantDark] {
            let is_light = |mode| {
                Palette::resolve(to_kit_theme_mode(mode), gpui::rgb(0xe5a00d), appearance)
                    .is_light()
            };
            assert_eq!(
                is_light(ThemeMode::System),
                matches!(appearance, Light | VibrantLight)
            );
            assert!(is_light(ThemeMode::Light));
            assert!(!is_light(ThemeMode::Dark));
            assert!(!is_light(ThemeMode::Oled));
        }
    }

    #[test]
    fn relative_dates_remain_utc_and_reject_out_of_range_timestamps() {
        let timestamp: jiff::Timestamp = "2026-10-28T23:30:00Z".parse().unwrap();
        let now: jiff::Timestamp = "2026-12-10T01:00:00Z".parse().unwrap();
        assert_eq!(
            relative_time_label_at(timestamp.as_second(), now.as_second()),
            "2026-10-28"
        );
        assert_eq!(
            relative_time_label_at(now.as_second() - 90, now.as_second()),
            "1m ago"
        );
        assert_eq!(
            relative_time_label_at(now.as_second() + 60, now.as_second()),
            "Just now"
        );
        assert_eq!(relative_time_label_at(i64::MAX, now.as_second()), "");
        assert_eq!(relative_time_label_at(i64::MIN, now.as_second()), "");
    }

    #[test]
    fn local_finish_time_handles_speed_midnight_dst_and_overflow() {
        let now: jiff::ZonedDateTime = "2026-12-10T23:30:00+01:00[Europe/Berlin]".parse().unwrap();
        assert_eq!(
            playback_end_time_label_at(&now, 3_600_000, 0, 1.0).as_deref(),
            Some("Ends at 00:30")
        );
        assert_eq!(
            playback_end_time_label_at(&now, 3_600_000, 0, 2.0).as_deref(),
            Some("Ends at 00:00")
        );
        let spring: jiff::ZonedDateTime =
            "2026-03-29T01:30:00+01:00[Europe/Berlin]".parse().unwrap();
        assert_eq!(
            playback_end_time_label_at(&spring, 3_600_000, 0, 1.0).as_deref(),
            Some("Ends at 03:30")
        );
        assert!(playback_end_time_label_at(&now, i64::MAX, i64::MIN, 1.0).is_none());
        assert!(playback_end_time_label_at(&now, i64::MAX, 0, 0.25).is_none());
        assert!(playback_end_time_label_at(&now, 10, 10, 1.0).is_none());
        assert!(playback_end_time_label(3_600_000, 0, 1.0, false).is_none());
    }

    #[test]
    fn screenshot_names_keep_local_date_and_three_millisecond_digits() {
        let now: jiff::ZonedDateTime = "2026-12-10T00:04:05.007999+01:00[Europe/Berlin]"
            .parse()
            .unwrap();
        assert_eq!(screenshot_file_name(&now), "Cinlum-20261210-000405-007.png");
    }

    #[test]
    fn episode_subtitle_includes_season_and_episode() {
        let ep = MediaItem {
            library_title: None,
            sort_title: None,
            id: "1".into(),
            server_id: "s".into(),
            server_name: "Streaming".into(),
            server_type: ServerType::Plex,
            media_type: MediaType::Episode,
            title: "First Blood".into(),
            subtitle: None,
            summary: None,
            tagline: None,
            year: Some(2010),
            rating: None,
            audience_rating: None,
            content_rating: None,
            duration_ms: 3_000_000,
            view_offset_ms: 0,
            is_watched: false,
            is_favorite: false,
            thumb_url: None,
            art_url: None,
            clear_logo_url: None,
            parent_id: None,
            parent_title: Some("Season 5".into()),
            grandparent_id: None,
            grandparent_title: Some("Dexter".into()),
            index_number: Some(5),
            parent_index_number: Some(5),
            child_count: None,
            leaf_count: None,
            viewed_leaf_count: None,
            studio: None,
            genres: vec![],
            badges: MediaBadges {
                resolution: None,
                audio_codec: None,
                audio_channels: None,
                is_hdr: false,
                is_dolby_vision: false,
                is_atmos: false,
            },
            external_ids: ExternalIds {
                imdb: None,
                tmdb: None,
                tvdb: None,
                plex_guid: None,
            },
            added_at: None,
            alternate_copies: vec![],
        };
        assert_eq!(media_subtitle_line(&ep), "Dexter · S05 E05");
    }
}
