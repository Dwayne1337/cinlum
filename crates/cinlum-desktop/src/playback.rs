//! Pure playback rules shared by the GPUI controls and their regression checks.
use cinlum_core::{Chapter, MarkerKind, MediaMarker};

pub fn album_tracks(children: &[cinlum_core::MediaItem]) -> Vec<cinlum_core::MediaItem> {
    children
        .iter()
        .filter(|item| item.media_type == cinlum_core::MediaType::Track)
        .cloned()
        .collect()
}

pub fn download_targets(
    item: cinlum_core::MediaItem,
    version: Option<String>,
    children: &[cinlum_core::MediaItem],
) -> Vec<(cinlum_core::MediaItem, Option<String>)> {
    if item.media_type == cinlum_core::MediaType::Album {
        album_tracks(children)
            .into_iter()
            .map(|track| (track, None))
            .collect()
    } else {
        vec![(item, version)]
    }
}

pub fn download_session(
    row: cinlum_core::DownloadItem,
    server: Option<&cinlum_core::ServerConnection>,
    resume: impl FnOnce(cinlum_core::ProgressOwner, String) -> i64,
) -> Option<(cinlum_core::MediaItem, cinlum_core::PlaybackSessionInfo)> {
    if row.status != cinlum_core::DownloadStatus::Completed {
        return None;
    }
    let path = std::fs::canonicalize(row.local_path?).ok()?;
    if !path.is_file() {
        return None;
    }
    let position = row
        .progress_owner
        .clone()
        .map_or(0, |owner| resume(owner, row.item_id.clone()));
    // A provider can be removed while a completed file still belongs to this
    // profile. The server type is display metadata only for local sessions.
    let item = cinlum_core::MediaItem {
        id: row.item_id,
        title: row.title,
        subtitle: row.subtitle,
        thumb_url: row.thumb_url,
        server_id: row.server_id,
        server_name: server.map_or_else(|| "Downloads".into(), |s| s.name.clone()),
        server_type: server.map_or(cinlum_core::ServerType::Plex, |s| s.server_type),
        media_type: row.media_type,
        library_title: None,
        sort_title: None,
        duration_ms: row.duration_ms.max(0),
        view_offset_ms: position,
        is_watched: false,
        is_favorite: false,
        genres: vec![],
        badges: cinlum_core::MediaBadges {
            resolution: None,
            is_hdr: false,
            is_dolby_vision: false,
            audio_codec: None,
            audio_channels: None,
            is_atmos: false,
        },
        external_ids: cinlum_core::ExternalIds {
            tmdb: None,
            tvdb: None,
            imdb: None,
            plex_guid: None,
        },
        summary: None,
        tagline: None,
        year: None,
        content_rating: None,
        rating: None,
        audience_rating: None,
        art_url: None,
        square_art_url: None,
        clear_logo_url: None,
        parent_id: None,
        parent_title: None,
        grandparent_id: None,
        grandparent_title: None,
        index_number: None,
        parent_index_number: None,
        child_count: None,
        leaf_count: None,
        viewed_leaf_count: None,
        studio: None,
        added_at: None,
        alternate_copies: vec![],
    };
    let session = cinlum_core::PlaybackSessionInfo {
        stream_url: path.to_str()?.into(),
        hls_stream_url: None,
        container: None,
        is_direct_play: true,
        is_offline: true,
        headers: vec![],
        version_id: row.version_id.unwrap_or_else(|| "offline".into()),
        progress_owner: row.progress_owner,
        audio_streams: vec![],
        subtitle_streams: vec![],
        chapters: vec![],
        markers: vec![],
        resume_position_ms: position,
        next_item: None,
        scrub_bif_url: None,
    };
    Some((item, session))
}

fn binding_modifiers(binding: &cinlum_core::HotkeyBinding) -> gpui::Modifiers {
    let has = |labels: &[&str]| {
        binding
            .modifiers
            .iter()
            .any(|m| labels.contains(&m.to_lowercase().as_str()))
    };
    gpui::Modifiers {
        shift: has(&["shift"]),
        alt: has(&["alt", "option"]),
        control: has(&["ctrl", "control"]),
        platform: has(&["cmd", "command", "meta", "super"]),
        ..Default::default()
    }
}

fn configured_binding<'a>(
    bindings: &'a [cinlum_core::HotkeyBinding],
    key: &str,
    modifiers: gpui::Modifiers,
) -> Option<&'a cinlum_core::HotkeyBinding> {
    let key = key.to_lowercase();
    bindings.iter().find(|binding| {
        let expected = binding.key.to_lowercase();
        let wanted = binding_modifiers(binding);
        binding.action != "file_info"
            && (expected == key || (expected == "=" && key == "+"))
            && wanted.shift == modifiers.shift
            && wanted.alt == modifiers.alt
            && wanted.control == modifiers.control
            && wanted.platform == modifiers.platform
    })
}

pub fn active_binding(
    bindings: &[cinlum_core::HotkeyBinding],
    binding: &cinlum_core::HotkeyBinding,
) -> bool {
    !binding.key.eq_ignore_ascii_case("escape")
        && configured_binding(bindings, &binding.key, binding_modifiers(binding))
            .is_some_and(|first| std::ptr::eq(first, binding))
}

pub const PLAYER_FALLBACKS: &[(&str, bool, &str, &str)] = &[
    ("left", true, "previous_chapter", "Shift + ←"),
    ("right", true, "next_chapter", "Shift + →"),
    ("n", false, "next_episode", "N"),
    ("b", false, "previous_episode", "B"),
    ("s", true, "screenshot", "Shift + S"),
];

pub fn player_action<'a>(
    bindings: &'a [cinlum_core::HotkeyBinding],
    key: &str,
    modifiers: gpui::Modifiers,
) -> Option<&'a str> {
    if let Some(binding) = configured_binding(bindings, key, modifiers) {
        return Some(&binding.action);
    }
    if modifiers.control || modifiers.alt || modifiers.platform {
        return None;
    }
    if key == "+" {
        return Some("zoom_in");
    }
    PLAYER_FALLBACKS
        .iter()
        .find(|(k, shift, _, _)| *k == key && *shift == modifiers.shift)
        .map(|(_, _, action, _)| *action)
}

pub fn fallback_hint(
    bindings: &[cinlum_core::HotkeyBinding],
    action: &str,
) -> Option<&'static str> {
    let &(key, shift, _, label) = PLAYER_FALLBACKS
        .iter()
        .find(|(_, _, name, _)| *name == action)?;
    configured_binding(
        bindings,
        key,
        gpui::Modifiers {
            shift,
            ..Default::default()
        },
    )
    .is_none()
    .then_some(label)
}

pub fn player_shortcuts(
    bindings: &[cinlum_core::HotkeyBinding],
) -> impl Iterator<Item = (String, String)> {
    let custom = bindings
        .iter()
        .filter(|binding| active_binding(bindings, binding))
        .map(|binding| {
            let keys = binding
                .modifiers
                .iter()
                .chain(std::iter::once(&binding.key))
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" + ");
            (binding.action.replace('_', " "), keys)
        });
    custom.chain(PLAYER_FALLBACKS.iter().filter_map(|&(_, _, action, _)| {
        fallback_hint(bindings, action).map(|label| (action.replace('_', " "), label.to_owned()))
    }))
}

pub fn zoom_help(bindings: &[cinlum_core::HotkeyBinding]) -> String {
    let action = |key, shift| {
        player_action(
            bindings,
            key,
            gpui::Modifiers {
                shift,
                ..Default::default()
            },
        )
    };
    let mut hints = vec![];
    if action("+", false) == Some("zoom_in") && action("+", true) == Some("zoom_in") {
        hints.push("+ to zoom in");
    }
    if action("-", false) == Some("zoom_out") {
        hints.push("− to zoom out");
    }
    if action("0", false) == Some("zoom_reset") {
        hints.push("0 to reset");
    }
    let mut help = String::from("Zoom changes the picture without restarting playback.");
    if !hints.is_empty() {
        help.push_str(&format!(" Use {}.", hints.join(", ")));
    }
    help
}

pub fn chapter_active(chapters: &[Chapter], index: usize, position: i64, duration: i64) -> bool {
    let chapter = &chapters[index];
    let end = if chapter.end_ms != 0 {
        Some(chapter.end_ms)
    } else {
        chapters
            .get(index + 1)
            .map(|next| next.start_ms)
            .or_else(|| (duration > 0).then_some(duration))
    };
    position >= chapter.start_ms && end.is_none_or(|end| position < end)
}

pub fn order_chapters(chapters: &mut [Chapter]) {
    chapters.sort_by_key(|chapter| chapter.start_ms);
}

pub fn chapter_target(chapters: &[Chapter], position: i64, delta: isize) -> Option<i64> {
    let insertion = chapters.partition_point(|c| c.start_ms <= position);
    if delta < 0 && insertion == 0 {
        return None;
    }
    let current = insertion.saturating_sub(1);
    let target = if delta > 0 {
        insertion.saturating_add(delta as usize - 1)
    } else if position.saturating_sub(chapters.get(current)?.start_ms) > 3000 {
        current
    } else {
        current.saturating_add_signed(delta)
    };
    chapters.get(target).map(|c| c.start_ms)
}

pub struct SkipInterval {
    pub kind: MarkerKind,
    pub start_ms: i64,
    pub end_ms: i64,
    pub source_end_ms: i64,
}

pub fn skip_markers(
    chapters: &[Chapter],
    markers: &[MediaMarker],
    duration: i64,
    episode: bool,
) -> Vec<SkipInterval> {
    let mut chapters: Vec<_> = chapters
        .iter()
        .filter(|c| c.start_ms >= 0 && (c.end_ms == 0 || c.end_ms > c.start_ms))
        .collect();
    chapters.sort_by_key(|c| c.start_ms);
    let runtime = if duration > 0 {
        duration
    } else {
        chapters.iter().map(|c| c.end_ms).max().unwrap_or(0)
    };
    let mut result: Vec<_> = markers
        .iter()
        .map(|m| SkipInterval {
            kind: m.kind,
            start_ms: m.start_ms,
            end_ms: bounded_seek(m.end_ms, duration),
            source_end_ms: m.end_ms,
        })
        .filter(|m| m.start_ms >= 0 && m.end_ms > m.start_ms)
        .collect();
    let server_kinds = result
        .iter()
        .fold(0u32, |bits, m| bits | (1 << m.kind as u32));
    for (i, c) in chapters.iter().enumerate() {
        let source_end_ms = if c.end_ms > c.start_ms {
            c.end_ms
        } else {
            chapters.get(i + 1).map(|c| c.start_ms).unwrap_or(0)
        };
        let end = if source_end_ms == 0 {
            runtime
        } else {
            source_end_ms.min(runtime)
        };
        if end <= c.start_ms {
            continue;
        }
        let length = end - c.start_ms;
        if length < 5_000 {
            continue;
        }
        let title = c.title.trim().to_lowercase();
        let words: Vec<_> = title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has = |labels: &[&str]| words.iter().any(|w| labels.contains(w));
        let kind = if title == "recap" || title == "rückblick" || title.starts_with("previously on")
        {
            (length <= 300_000 && c.start_ms < runtime / 4).then_some(MarkerKind::Recap)
        } else if matches!(
            words.as_slice(),
            ["intro" | "introduction" | "opening" | "vorspann"]
                | ["opening", "credits" | "theme" | "sequence"]
        ) || title == "op"
            || title
                .strip_prefix("op ")
                .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            (length <= 180_000 && c.start_ms < runtime / 2).then_some(MarkerKind::Intro)
        } else if has(&["outro", "credits", "credit", "ending", "abspann"])
            || title == "ed"
            || title
                .strip_prefix("ed ")
                .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            (i128::from(c.start_ms) >= i128::from(runtime) * 3 / 4).then_some(MarkerKind::Credits)
        } else {
            None
        };
        if let Some(kind) = kind
            && server_kinds & (1 << kind as u32) == 0
        {
            result.push(SkipInterval {
                source_end_ms,
                kind,
                start_ms: c.start_ms,
                end_ms: end,
            });
        }
    }
    if result
        .iter()
        .any(|m| matches!(m.kind, MarkerKind::Intro | MarkerKind::Recap))
    {
        result.retain(|m| m.kind != MarkerKind::OpeningChapter);
    } else if episode && runtime >= 900_000 && chapters.len() >= 2 {
        let first = chapters[0];
        let end = if first.end_ms > 0 {
            first.end_ms
        } else {
            chapters[1].start_ms
        };
        let title = first.title.trim().to_lowercase();
        let generic = title.is_empty()
            || title
                .chars()
                .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
            || ["chapter", "kapitel"].iter().any(|prefix| {
                title
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()))
            });
        if first.start_ms == 0
            && generic
            && (5_000..=300_000).contains(&end)
            && end < runtime / 4
            && !result.iter().any(|m| m.kind == MarkerKind::OpeningChapter)
        {
            result.push(SkipInterval {
                source_end_ms: end,
                kind: MarkerKind::OpeningChapter,
                start_ms: 0,
                end_ms: end,
            });
        }
    }
    result.sort_by_key(|m| m.start_ms);
    result
}

/// Validated BIF index. Decode only the hovered JPEG, not hundreds of video thumbnails at startup.
pub struct BifIndex {
    bytes: Vec<u8>,
    frames: Vec<(i64, usize, usize)>,
}
impl BifIndex {
    pub fn parse(bytes: Vec<u8>) -> Option<Self> {
        if bytes.get(..8)? != b"\x89BIF\r\n\x1a\n" {
            return None;
        }
        let word = |offset: usize| {
            Some(u32::from_le_bytes(
                bytes.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        if word(8)? != 0 {
            return None;
        }
        let count = word(12)? as usize;
        if count == 0 || count > 100_000 {
            return None;
        }
        let multiplier = match word(16)? {
            0 => 1000,
            n => n,
        } as i64;
        let table_end = 64usize.checked_add((count + 1).checked_mul(8)?)?;
        if table_end > bytes.len() {
            return None;
        }
        let mut frames = Vec::with_capacity(count);
        for i in 0..count {
            let time = (word(64 + i * 8)? as i64).checked_mul(multiplier)?;
            let start = word(68 + i * 8)? as usize;
            let end = word(76 + i * 8)? as usize;
            if start < table_end
                || end <= start
                || end > bytes.len()
                || frames.last().is_some_and(|(t, _, _)| *t > time)
            {
                return None;
            }
            frames.push((time, start, end));
        }
        Some(Self { bytes, frames })
    }
    pub fn frame(&self, ms: i64) -> (usize, &[u8]) {
        let i = self
            .frames
            .partition_point(|(time, _, _)| *time <= ms)
            .saturating_sub(1);
        let (_, start, end) = self.frames[i];
        (i, &self.bytes[start..end])
    }
}

pub fn accept_seek(
    permitted: bool,
    transitioning: bool,
    failed: bool,
    submit: impl FnOnce() -> bool,
) -> bool {
    permitted && !transitioning && !failed && submit()
}

#[test]
fn rejected_seeks_do_not_acknowledge_skip() {
    for flags in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        assert!(!accept_seek(flags.0, flags.1, flags.2, || panic!(
            "blocked seek submitted"
        )));
    }
    assert!(!accept_seek(true, false, false, || false));
    assert!(accept_seek(true, false, false, || true));
}

pub fn bounded_seek(target: i64, duration: i64) -> i64 {
    if duration > 0 {
        target.clamp(0, duration)
    } else {
        target.max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chapter(title: &str, start_ms: i64, end_ms: i64) -> Chapter {
        Chapter {
            id: title.into(),
            title: title.into(),
            start_ms,
            end_ms,
            thumb_url: None,
        }
    }
    #[test]
    fn modified_fallbacks_require_an_explicit_binding() {
        for modifier in ["ctrl", "alt", "cmd"] {
            let binding = cinlum_core::HotkeyBinding {
                key: "n".into(),
                modifiers: vec![modifier.into()],
                action: "mute".into(),
            };
            let mut mods = binding_modifiers(&binding);
            assert_eq!(player_action(&[], "+", mods), None);
            assert_eq!(player_action(&[], "n", mods), None);
            assert_eq!(player_action(&[binding], "n", mods), Some("mute"));
            mods.shift = true;
            assert_eq!(player_action(&[], "left", mods), None);
            assert_eq!(player_action(&[], "+", mods), None);
        }
        let shifted = gpui::Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(player_action(&[], "+", shifted), Some("zoom_in"));
        assert_eq!(player_action(&[], "n", shifted), None);
        assert_eq!(
            player_action(&[], "left", shifted),
            Some("previous_chapter")
        );
    }

    #[test]
    fn shortcut_hints_follow_custom_binding_precedence_and_modifiers() {
        let mut bindings = cinlum_core::AppSettings::default().hotkeys;
        assert!(zoom_help(&bindings).contains("0 to reset"));
        assert_eq!(fallback_hint(&bindings, "next_episode"), Some("N"));
        for (key, shift) in [
            ("N", false),
            ("b", true),
            ("Left", true),
            ("S", true),
            ("=", false),
            ("0", false),
        ] {
            bindings.insert(
                0,
                cinlum_core::HotkeyBinding {
                    key: key.into(),
                    modifiers: if shift { vec!["Shift".into()] } else { vec![] },
                    action: "mute".into(),
                },
            );
        }
        assert_eq!(
            player_action(&bindings, "n", Default::default()),
            Some("mute")
        );
        assert_eq!(fallback_hint(&bindings, "next_episode"), None);
        assert_eq!(fallback_hint(&bindings, "previous_episode"), Some("B"));
        assert_eq!(fallback_hint(&bindings, "previous_chapter"), None);
        assert_eq!(fallback_hint(&bindings, "next_chapter"), Some("Shift + →"));
        assert_eq!(fallback_hint(&bindings, "screenshot"), None);
        assert!(!zoom_help(&bindings).contains("+ to zoom"));
        assert!(!zoom_help(&bindings).contains("0 to reset"));
        assert!(zoom_help(&bindings).contains("− to zoom"));
        let rows: Vec<_> = player_shortcuts(&bindings).collect();
        assert!(rows.contains(&("mute".into(), "Shift + Left".into())));
        assert!(rows.contains(&("next chapter".into(), "Shift + →".into())));
        assert!(!rows.contains(&("next episode".into(), "N".into())));
        assert!(!rows.contains(&("screenshot".into(), "Shift + S".into())));
        let reset = bindings.iter().find(|b| b.action == "zoom_reset").unwrap();
        assert!(!active_binding(&bindings, reset));
    }

    #[test]
    fn chapter_highlight_infers_only_missing_ends() {
        let chapters = [
            chapter("first", 0, 0),
            chapter("second", 100, 150),
            chapter("last", 200, 0),
        ];
        assert!(chapter_active(&chapters, 0, 99, 0));
        assert!(!chapter_active(&chapters, 0, 100, 0));
        assert!(chapter_active(&chapters, 1, 100, 0));
        assert!(!chapter_active(&chapters, 1, 150, 0));
        assert!(!chapter_active(&chapters, 2, 199, 300));
        assert!(chapter_active(&chapters, 2, 299, 300));
        assert!(!chapter_active(&chapters, 2, 300, 300));
        assert!(chapter_active(&chapters, 2, 500, 0));
    }

    #[test]
    fn opening_words_are_not_intro_labels_and_next_uses_first_future_chapter() {
        let mut chapters = [
            chapter("Scene", 35000, 60000),
            chapter("Opening the case", 5000, 35000),
        ];
        order_chapters(&mut chapters);
        assert!(skip_markers(&chapters, &[], 900000, true).is_empty());
        assert_eq!(chapter_target(&chapters, 0, -1), None);
        assert_eq!(chapter_target(&chapters, 4999, -1), None);
        assert_eq!(chapter_target(&chapters, 0, 1), Some(5000));
        assert_eq!(chapter_target(&chapters, 5000, 1), Some(35000));
        assert_eq!(chapter_target(&chapters, 37000, -1), Some(5000));
        assert_eq!(chapter_target(&chapters, 40000, -1), Some(35000));
        assert_eq!(
            skip_markers(&[chapter("Opening", 0, 30000)], &[], 900000, true)[0].kind,
            MarkerKind::Intro
        );
    }

    #[test]
    fn dexter_long_opening_is_offered_manually_but_never_for_a_movie() {
        let chapters = [
            chapter("Chapter 1", 0, 213_213),
            chapter("Chapter 2", 213_213, 656_239),
        ];
        let markers = skip_markers(&chapters, &[], 3_064_096, true);
        assert_eq!(markers[0].kind, MarkerKind::OpeningChapter);
        assert_eq!(markers[0].end_ms, 213_213);
        assert!(skip_markers(&chapters, &[], 3_064_096, false).is_empty());
    }
    #[test]
    fn explicit_markers_win_and_unrelated_chapters_do_not_become_intros() {
        let chapters = [
            chapter("Chapter 1", 0, 213_213),
            chapter("Opening the case", 213_213, 656_239),
            chapter("Credits", 2_999_620, 0),
        ];
        let intro = MediaMarker {
            kind: MarkerKind::Intro,
            start_ms: 120_000,
            end_ms: 213_213,
        };
        let markers = skip_markers(&chapters, &[intro], 3_064_096, true);
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].kind, MarkerKind::Intro);
        assert_eq!(markers[1].kind, MarkerKind::Credits);
        assert_eq!(markers[1].end_ms, 3_064_096);
    }
    #[test]
    fn repeated_server_kinds_keep_all_intervals_and_suppress_only_matching_chapters() {
        let intros: Vec<_> = (0..100)
            .rev()
            .map(|i| MediaMarker {
                kind: MarkerKind::Intro,
                start_ms: i * 100,
                end_ms: i * 100 + 50,
            })
            .collect();
        let intervals = skip_markers(
            &[
                chapter("Intro", 20_000, 30_000),
                chapter("Credits", 90_000, 0),
            ],
            &intros,
            100_000,
            true,
        );
        assert_eq!(intervals.len(), 101);
        assert_eq!(intervals[0].start_ms, 0);
        assert_eq!(intervals[99].start_ms, 9900);
        assert_eq!(intervals[100].kind, MarkerKind::Credits);
    }

    #[test]
    fn skip_intervals_respect_duration_and_extreme_chapter_offsets() {
        let marker = MediaMarker {
            kind: MarkerKind::Intro,
            start_ms: 10_000,
            end_ms: 40_000,
        };
        let markers = std::slice::from_ref(&marker);
        assert_eq!(skip_markers(&[], markers, 30_000, false)[0].end_ms, 30_000);
        assert!(skip_markers(&[], markers, 10_000, false).is_empty());
        assert_eq!(skip_markers(&[], markers, 0, false)[0].end_ms, 40_000);
        let chapters = [
            chapter("Intro", i64::MIN, 5_000),
            chapter("Opening", 10_000, 1_000),
            chapter("Credits", 20_000, i64::MAX),
        ];
        assert!(skip_markers(&chapters, &[], 0, false).is_empty());
        assert_eq!(
            skip_markers(&[chapter("Credits", 25_000, i64::MAX)], &[], 30_000, false)[0].end_ms,
            30_000
        );
    }
    #[test]
    fn completed_row_uses_exact_local_file_and_track_queue_resets_timeline() {
        let path = std::env::current_exe().unwrap();
        let mut row = cinlum_core::DownloadItem {
            id: "private-download-id".into(),
            version_id: Some("edition-b".into()),
            duration_ms: 5000,
            progress_owner: Some(cinlum_core::ProgressOwner {
                profile_id: "p".into(),
                server_id: "s".into(),
                account: "first".into(),
            }),
            item_id: "track".into(),
            server_id: "s".into(),
            profile_id: "p".into(),
            media_type: cinlum_core::MediaType::Track,
            title: "song".into(),
            subtitle: None,
            thumb_url: None,
            status: cinlum_core::DownloadStatus::Paused,
            progress: 1.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            local_path: Some(path.to_string_lossy().into_owned()),
            error_message: None,
        };
        assert!(download_session(row.clone(), None, |_, _| unreachable!()).is_none());
        row.status = cinlum_core::DownloadStatus::Completed;
        let mut data = crate::state::SecondaryData::default();
        data.refresh_downloads(Ok::<_, &str>(vec![row.clone()]));
        data.refresh_downloads(Err("busy"));
        assert_eq!(data.downloads[0].id, row.id);
        assert!(data.download_error.is_some());
        data.refresh_downloads(Ok::<_, &str>(vec![]));
        assert!(data.downloads.is_empty() && data.download_error.is_none());
        let (song, session) = download_session(row.clone(), None, |owner, item| {
            assert_eq!(owner.account, "first");
            assert_eq!(item, "track");
            3500
        })
        .unwrap();
        assert_eq!(session.resume_position_ms, 3500);
        assert_eq!(song.duration_ms, 5000);
        assert_eq!(session.progress_owner, row.progress_owner);
        row.version_id = None;
        row.progress_owner = None;
        row.duration_ms = 0;
        let (legacy, old) = download_session(row, None, |_, _| unreachable!()).unwrap();
        assert_eq!(old.resume_position_ms, 0);
        assert_eq!(legacy.duration_ms, 0);
        assert_eq!(old.version_id, "offline");
        assert!(old.progress_owner.is_none());
        assert_eq!(
            std::path::Path::new(&session.stream_url),
            path.canonicalize().unwrap()
        );
        assert_eq!(session.version_id, "edition-b");
        assert!(session.is_offline && session.headers.is_empty());
        let mut album = song.clone();
        album.media_type = cinlum_core::MediaType::Album;
        let mut other = song.clone();
        other.id = "next".into();
        let targets = download_targets(
            album.clone(),
            Some("album".into()),
            &[song.clone(), album.clone(), other.clone()],
        );
        assert_eq!(
            targets
                .iter()
                .map(|(item, edition)| (item.id.as_str(), edition.as_deref()))
                .collect::<Vec<_>>(),
            [("track", None), ("next", None)]
        );
        assert!(download_targets(album.clone(), None, &[]).is_empty());
        for kind in [
            cinlum_core::MediaType::Movie,
            cinlum_core::MediaType::Episode,
        ] {
            let video = cinlum_core::MediaItem {
                media_type: kind,
                ..song.clone()
            };
            let single =
                download_targets(video, Some("edition".into()), std::slice::from_ref(&song));
            assert_eq!(single.len(), 1);
            assert_eq!(single[0].0.media_type, kind);
            assert_eq!(single[0].1.as_deref(), Some("edition"));
        }
        let mut audio = crate::state::ActiveAudioState {
            offline_session: Some(session.clone()),
            progress_owner: session.progress_owner,
            queue: album_tracks(&[song, album, other]),
            current_index: 0,
            player: None,
            current_time_ms: 1234,
            duration_ms: 5000,
            is_playing: true,
            lyrics: vec![],
            show_lyrics: true,
            confirmed_ms: Some(1234),
            last_reported_ms: 500,
            error: None,
        };
        assert_eq!(audio.current_track().unwrap().id, "track");
        let song = audio.current_track().unwrap().clone();
        assert!(audio.matches_track(3, 3, &song));
        assert!(!audio.matches_track(4, 3, &song));
        assert!(!audio.retry_failed_track());
        audio.error = Some("start failed".into());
        assert!(audio.retry_failed_track());
        assert!(!audio.retry_failed_track(), "retry already in flight");
        assert_eq!(
            audio.offline_session.as_ref().unwrap().stream_url,
            session.stream_url
        );
        assert!(audio.confirmed_ms.is_none());
        assert_eq!(audio.current_index, 0);
        audio.select_track(1);
        assert!(audio.offline_session.is_none());
        audio.error = Some("provider failed".into());
        assert!(audio.retry_failed_track());
        assert!(audio.offline_session.is_none());
        assert!(!audio.matches_track(3, 3, &song));
        assert!(audio.progress_owner.is_none());
        assert!(audio.confirmed_ms.is_none());
        assert_eq!(audio.current_track().unwrap().id, "next");
        assert_eq!(
            (
                audio.current_time_ms,
                audio.duration_ms,
                audio.last_reported_ms
            ),
            (0, 0, -1)
        );
        assert!(!audio.is_playing);
    }
    #[test]
    fn seek_never_goes_past_the_end() {
        assert_eq!(bounded_seek(120_000, 30_000), 30_000);
        assert_eq!(bounded_seek(-1, 30_000), 0);
        assert_eq!(bounded_seek(15_000, 0), 15_000);
    }
    #[test]
    fn bif_rejects_truncated_or_malicious_offsets() {
        assert!(BifIndex::parse(vec![0; 64]).is_none());
        let mut bytes = vec![0; 90];
        bytes[..8].copy_from_slice(b"\x89BIF\r\n\x1a\n");
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[68..72].copy_from_slice(&80u32.to_le_bytes());
        bytes[76..80].copy_from_slice(&90u32.to_le_bytes());
        let index = BifIndex::parse(bytes.clone()).unwrap();
        assert_eq!(index.frame(1000).1.len(), 10);
        bytes[76..80].copy_from_slice(&999u32.to_le_bytes());
        assert!(BifIndex::parse(bytes).is_none());
    }
}
