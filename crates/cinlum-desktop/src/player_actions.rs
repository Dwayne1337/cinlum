use crate::{
    app::CinlumApp,
    state::{PlayerPanel, SubtitleRefresh, VideoFit, fill_episode_season},
};
use cinlum_core::{MediaType, ScopedTrackPref, SkipMode, SubtitleSearchResult, TranscodeQuality};
use gpui::{Context, Window, prelude::*};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

// A replacement may reuse the active renderer, while a queued item opens
// on its own player. Apply native changes once per distinct player.
pub(crate) fn update_video_options(
    active: Option<&Arc<crate::mpv::MpvPlayer>>,
    opening: Option<&Arc<crate::mpv::MpvPlayer>>,
    old: &cinlum_core::AppSettings,
    new: &cinlum_core::AppSettings,
) {
    if let Some(player) = active {
        player.update_playback_options(old, new, true);
    }
    if let Some(player) = opening
        && !active.is_some_and(|current| Arc::ptr_eq(current, player))
    {
        player.update_playback_options(old, new, true);
    }
}

struct ThumbnailRequest {
    session: u64,
    bif: Arc<crate::playback::BifIndex>,
    position: i64,
    index: usize,
}

#[derive(Default)]
pub(crate) struct ThumbnailWorker {
    busy: bool,
    pending: Option<ThumbnailRequest>,
}

impl ThumbnailWorker {
    fn submit(&mut self, request: ThumbnailRequest) -> Option<ThumbnailRequest> {
        if self.busy {
            self.pending = Some(request);
            None
        } else {
            self.busy = true;
            Some(request)
        }
    }

    fn next(&mut self, session: Option<u64>) -> Option<ThumbnailRequest> {
        let next = self.pending.take().filter(|r| Some(r.session) == session);
        self.busy = next.is_some();
        next
    }
}

#[test]
fn rapid_scrubbing_replaces_the_pending_decode() {
    let mut bytes = vec![0; 90];
    bytes[..8].copy_from_slice(b"\x89BIF\r\n\x1a\n");
    bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
    bytes[68..72].copy_from_slice(&80u32.to_le_bytes());
    bytes[76..80].copy_from_slice(&90u32.to_le_bytes());
    let bif = Arc::new(crate::playback::BifIndex::parse(bytes).unwrap());
    let request = |index| ThumbnailRequest {
        session: 1,
        bif: bif.clone(),
        position: 0,
        index,
    };
    let mut worker = ThumbnailWorker::default();
    assert!(worker.submit(request(0)).is_some());
    for i in 1..100 {
        assert!(worker.submit(request(i)).is_none());
    }
    assert_eq!(worker.next(Some(1)).unwrap().index, 99);
    assert!(worker.submit(request(100)).is_none());
    assert!(worker.next(Some(2)).is_none());
    assert!(worker.submit(request(101)).is_some());
    assert!(worker.submit(request(102)).is_none());
    assert!(worker.next(None).is_none());
    assert!(worker.submit(request(103)).is_some());
}

const SCREENSHOT_ERROR: &str = "Couldn't save screenshot";

fn clear_screenshot_error(banner: &mut Option<String>) {
    if banner.as_deref() == Some(SCREENSHOT_ERROR) {
        *banner = None;
    }
}

#[test]
fn successful_screenshot_clears_only_the_screenshot_error() {
    let mut banner = Some(SCREENSHOT_ERROR.to_owned());
    clear_screenshot_error(&mut banner);
    assert_eq!(banner, None);
    banner = Some("Playback failed".into());
    clear_screenshot_error(&mut banner);
    assert_eq!(banner.as_deref(), Some("Playback failed"));
}

fn create_screenshot(
    path: &std::path::Path,
) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut candidate = path.to_owned();
    for suffix in 1u64.. {
        match std::fs::File::create_new(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = path.with_file_name(format!("{stem}-{suffix}.png"));
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn encode_screenshot(
    file: impl std::io::Write,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> anyhow::Result<()> {
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(())
}

#[test]
fn screenshot_finalization_failure_removes_incomplete_file() {
    use std::io::{self, Write};
    struct RejectEnd<'a>(&'a mut std::fs::File, bool);
    impl Write for RejectEnd<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data == b"IEND" {
                assert!(self.1);
                return Err(io::Error::other("IEND rejected"));
            }
            self.1 |= data == b"IDAT";
            self.0.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("frame.png");
    let error = write_screenshot(&path, |file| {
        encode_screenshot(RejectEnd(file, false), &[255; 4], 1, 1)
    })
    .unwrap_err();
    assert!(error.to_string().contains("IEND rejected"));
    assert!(!path.exists());
    write_screenshot(&path, |file| encode_screenshot(file, &[255; 4], 1, 1)).unwrap();
    assert_eq!(image::open(path).unwrap().to_rgba8().as_raw(), &[255; 4]);
}

fn write_screenshot(
    destination: &std::path::Path,
    encode: impl FnOnce(&mut std::fs::File) -> anyhow::Result<()>,
) -> anyhow::Result<std::path::PathBuf> {
    let (path, mut file) = create_screenshot(destination)?;
    if let Err(error) = encode(&mut file) {
        drop(file);
        if let Err(cleanup) = std::fs::remove_file(&path) {
            tracing::warn!("Could not remove incomplete screenshot: {cleanup}");
        }
        return Err(error);
    }
    Ok(path)
}

#[test]
fn failed_screenshot_removes_only_its_own_reservation() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("frame.png");
    std::fs::write(&path, b"saved").unwrap();
    assert!(
        write_screenshot(&path, |file| {
            file.write_all(b"partial")?;
            Err(std::io::Error::other("write failed").into())
        })
        .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"saved");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn screenshots_reserve_distinct_files_for_the_same_timestamp() {
    let dir = std::env::temp_dir().join(format!("cinlum-screenshots-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("Cinlum-20261210-000405-007.png");
    let (a, first) = create_screenshot(&path).unwrap();
    let (b, second) = create_screenshot(&path).unwrap();
    assert_eq!(a, path);
    assert_eq!(b, dir.join("Cinlum-20261210-000405-007-1.png"));
    drop((first, second));
    std::fs::remove_file(a).unwrap();
    std::fs::remove_file(b).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn next_subtitle<'a>(
    streams: &'a [cinlum_core::MediaStream],
    confirmed: Option<&str>,
    pending: Option<&(String, bool)>,
) -> Option<&'a cinlum_core::MediaStream> {
    let current = pending.map(|(id, _)| id.as_str()).or(confirmed);
    let next = streams
        .iter()
        .position(|s| Some(s.id.as_str()) == current)
        .map_or(0, |i| i + 1);
    streams.get(next)
}

fn edition_subtitles(
    versions: &[cinlum_core::MediaVersion],
    playing: &str,
) -> Result<Vec<cinlum_core::MediaStream>, cinlum_core::CinlumError> {
    let edition = versions.iter().find(|v| v.id == playing)
        .ok_or_else(|| cinlum_core::CinlumError::Protocol {
            message: "Subtitle downloaded, but the subtitle list for the playing edition could not be refreshed.".into()
        })?;
    Ok(edition
        .streams
        .iter()
        .filter(|s| s.kind == cinlum_core::StreamKind::Subtitle)
        .cloned()
        .collect())
}

#[test]
fn subtitles_never_fall_back_to_another_edition() {
    let versions = serde_json::from_value::<Vec<cinlum_core::MediaVersion>>(serde_json::json!([
        {"id":"a", "part_id":"a", "title":"First", "streams":[]},
        {"id":"b", "part_id":"b", "title":"Second", "streams":[
            {"id":"new", "index":1, "kind":"Subtitle", "codec":"srt", "display_title":"English",
             "is_default":false, "is_selected":false, "is_forced":false, "is_external":true}
        ]}
    ]))
    .unwrap();
    assert!(edition_subtitles(&versions, "missing").is_err());
    assert!(edition_subtitles(&versions, "a").unwrap().is_empty());
    let mut tracks = edition_subtitles(&versions, "b").unwrap();
    assert_eq!(tracks[0].id, "new");
    let mut second = tracks[0].clone();
    second.id = "second".into();
    tracks.push(second);
    assert_eq!(next_subtitle(&tracks, None, None).unwrap().id, "new");
    let pending = ("new".into(), true);
    assert_eq!(
        next_subtitle(&tracks, None, Some(&pending)).unwrap().id,
        "second"
    );
    assert!(next_subtitle(&tracks, Some("new"), Some(&("second".into(), true))).is_none());
}

pub struct PlaybackRestore {
    pub server_id: String,
    pub item_id: String,
    pub position_ms: Option<i64>,
    pub requested_quality: Option<TranscodeQuality>,
    pub playing: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub zoom: f64,
    pub fit: VideoFit,
    pub audio_delay_ms: i32,
    pub subtitle_delay_ms: i32,
    pub subtitle_position: i32,
}

impl PlaybackRestore {
    pub fn replacement_quality(&self, server: &str, item: &str) -> Option<TranscodeQuality> {
        self.requested_quality
            .filter(|_| self.server_id == server && self.item_id == item)
    }

    pub fn refresh_transport(
        &mut self,
        transport: crate::state::TransitionTransport,
        playing: bool,
        volume: f64,
        muted: bool,
    ) {
        self.playing = transport.playing(playing, self.position_ms.is_none());
        self.volume = volume;
        self.muted = muted;
    }
}

#[test]
fn stream_replacement_keeps_controls_changed_during_preparation() {
    let mut restore = PlaybackRestore {
        server_id: "s".into(),
        item_id: "i".into(),
        position_ms: Some(1250),
        requested_quality: Some(TranscodeQuality::P720Mbps4),
        playing: true,
        volume: 0.8,
        muted: false,
        speed: 1.0,
        zoom: 1.0,
        fit: VideoFit::Fit,
        audio_delay_ms: 0,
        subtitle_delay_ms: 0,
        subtitle_position: 100,
    };
    let saved = TranscodeQuality::Original;
    assert_eq!(
        restore.replacement_quality("s", "i").unwrap_or(saved),
        TranscodeQuality::P720Mbps4
    );
    assert_eq!(
        restore.replacement_quality("s", "other").unwrap_or(saved),
        saved
    );
    assert!(restore.replacement_quality("other", "i").is_none());
    let mut transport = crate::state::TransitionTransport::default();
    transport.set(false);
    restore.refresh_transport(transport, true, 0.25, true);
    assert!(!restore.playing && restore.muted && restore.volume == 0.25);
    restore.position_ms = None;
    transport.set(true);
    restore.refresh_transport(transport, false, 0.5, false);
    assert!(restore.playing && !restore.muted && restore.volume == 0.5);
}

impl CinlumApp {
    pub fn close_player_menus(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            v.panel = None;
            v.show_audio_menu = false;
            v.show_sub_menu = false;
            v.show_chapters_menu = false;
            v.seek_preview_ms = None;
        }
        cx.notify();
    }

    pub fn open_player_panel(&mut self, panel: PlayerPanel, cx: &mut Context<Self>) {
        let open = self
            .active_video
            .as_ref()
            .is_some_and(|v| v.panel == Some(panel));
        self.close_player_menus(cx);
        if let Some(v) = &mut self.active_video {
            v.panel = (!open).then_some(panel);
        }
        self.video_touch_hud(cx);
    }

    pub fn initialize_player_controls(
        &mut self,
        restore: Option<PlaybackRestore>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = &mut self.active_video else {
            return;
        };
        let defaults = self.settings.playback_defaults.normalized();
        v.zoom = defaults.zoom;
        v.fit_mode = defaults.fit;
        v.speed = defaults.speed;
        v.volume = defaults.volume;
        v.audio_delay_ms = defaults.audio_delay_ms;
        v.subtitle_delay_ms = defaults.subtitle_delay_ms;
        v.subtitle_position = defaults.subtitle_position;
        if self.settings.remember_tracks_per_title {
            let key = format!(
                "{}::{}",
                v.item.server_id,
                v.item.grandparent_id.as_deref().unwrap_or(&v.item.id)
            );
            if let Ok(Some(pref)) = self.engine.get_scoped_track_pref(key) {
                v.audio_delay_ms = pref.audio_delay_ms;
                v.subtitle_delay_ms = pref.subtitle_delay_ms;
                if let Some(id) = pref.audio_stream_id
                    && let Some(idx) = v.session.audio_streams.iter().position(|s| s.id == id)
                {
                    if let Some(p) = &v.player {
                        p.set_string("aid", &(idx + 1).to_string());
                    }
                    v.selected_audio_id = Some(id);
                }
                if v.subtitle_revision == 0
                    && let Some(id) = pref.subtitle_stream_id
                {
                    let stream = v
                        .session
                        .subtitle_streams
                        .iter()
                        .find(|s| s.id == id)
                        .cloned();
                    if (id == "off" || stream.is_some())
                        && v.pending_subtitle
                            .as_ref()
                            .is_none_or(|(pending, _)| pending != &id)
                        && v.select_subtitle(stream.as_ref(), false).is_err()
                    {
                        Self::set_video_toast(v, "Could not restore subtitles.");
                    }
                }
            }
        }
        if let Some(r) = &restore {
            v.is_playing = r.playing;
            v.volume = r.volume;
            v.is_muted = r.muted;
            v.speed = r.speed;
            v.zoom = r.zoom;
            v.fit_mode = r.fit;
            // A continuation has no position. Keep the new title's saved delays.
            if r.position_ms.is_some() {
                v.audio_delay_ms = r.audio_delay_ms;
                v.subtitle_delay_ms = r.subtitle_delay_ms;
            }
            v.subtitle_position = r.subtitle_position;
        }
        if let Some(p) = &v.player {
            p.set_double("volume", v.volume * 100.0);
            if restore.is_some() {
                p.set_flag("mute", v.is_muted);
            }
            p.set_double("speed", v.speed);
            p.set_video_fit(
                v.fit_mode,
                self.mini_player.is_some() || self.pip_window.is_some(),
            );
            for (property, value) in [
                ("brightness", defaults.brightness),
                ("contrast", defaults.contrast),
                ("saturation", defaults.saturation),
                ("gamma", defaults.gamma),
            ] {
                p.set_double(property, value);
            }
            p.set_double("audio-delay", v.audio_delay_ms as f64 / 1000.0);
            p.set_double("sub-delay", v.subtitle_delay_ms as f64 / 1000.0);
            p.set_double("sub-pos", v.subtitle_position as f64);
            // Room playback is released only after the authoritative seek.
            if v.room_media.is_none() && (restore.is_some() || !p.is_loading()) {
                p.set_flag("pause", !v.is_playing);
            }
            v.audio_device = p
                .get_string("audio-device")
                .unwrap_or_else(|| "auto".into());
            v.audio_devices = p
                .get_string("audio-device-list")
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|d| d.as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|d| {
                    Some((
                        d["name"].as_str()?.to_string(),
                        d["description"]
                            .as_str()
                            .unwrap_or("Audio output")
                            .to_string(),
                    ))
                })
                .collect();
        }
        let sid = v.item.server_id.clone();
        let parent = v.item.parent_id.clone();
        let show = v.item.grandparent_id.clone();
        let playing = (v.item.media_type == MediaType::Episode).then(|| v.item.clone());
        let current_season = v.item.parent_index_number.or_else(|| {
            v.session
                .next_item
                .as_ref()
                .and_then(|next| next.parent_index_number)
        });
        let bif_url = v.session.scrub_bif_url.clone();
        let session = v.video_requests.session();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let task = tk.spawn(async move {
                let mut queue = Vec::new();
                if let Some(playing) = playing
                    && let Some(parent) = parent
                    && let Ok(season) = engine.get_media_overview(sid.clone(), parent.clone()).await
                {
                    queue = season.children;
                    if !queue.iter().any(|row| row.id == playing.id) {
                        queue.push(playing);
                    }
                    fill_episode_season(&mut queue, season.item.index_number.or(current_season));
                    if let Some(show) = show
                        && let Ok(mut series) = engine.get_media_overview(sid.clone(), show).await
                    {
                        series.children.sort_by_key(|s| s.index_number);
                        let Some(idx) = series.children.iter().position(|s| s.id == parent) else {
                            return queue;
                        };
                        fill_episode_season(&mut queue, series.children[idx].index_number);
                        if idx > 0
                            && let Ok(previous) = engine
                                .get_media_overview(
                                    sid.clone(),
                                    series.children[idx - 1].id.clone(),
                                )
                                .await
                        {
                            let mut items = previous.children;
                            fill_episode_season(
                                &mut items,
                                previous
                                    .item
                                    .index_number
                                    .or(series.children[idx - 1].index_number),
                            );
                            items.extend(queue);
                            queue = items;
                        }
                        if let Some(entry) = series.children.get(idx + 1)
                            && let Ok(mut next) =
                                engine.get_media_overview(sid, entry.id.clone()).await
                        {
                            fill_episode_season(
                                &mut next.children,
                                next.item.index_number.or(entry.index_number),
                            );
                            queue.extend(next.children);
                        }
                    }
                }
                queue
            });
            if let Ok(mut queue) = task.await {
                let _ = weak.update(cx, |app, cx| {
                    if let Some(v) = &mut app.active_video
                        && v.video_requests.is_current(session)
                    {
                        crate::state::order_episode_queue(
                            &mut queue,
                            &v.item,
                            &mut v.session.next_item,
                        );
                        v.queue = queue;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        if self.settings.shader_preset != "none" {
            let preset = self.settings.shader_preset.clone();
            self.video_apply_shader(&preset, cx);
        }
        if let Some(url) = bif_url {
            let tk = self.tokio.clone();
            cx.spawn(async move |weak, cx| {
                let index = tk
                    .spawn(async move {
                        let client = reqwest::Client::builder()
                            .referer(false)
                            .redirect(reqwest::redirect::Policy::none())
                            .timeout(Duration::from_secs(12))
                            .build()
                            .ok()?;
                        let mut response =
                            client.get(url).send().await.ok()?.error_for_status().ok()?;
                        if response
                            .content_length()
                            .is_some_and(|n| n > 32 * 1024 * 1024)
                        {
                            return None;
                        }
                        let mut bytes = Vec::new();
                        while let Some(chunk) = response.chunk().await.ok()? {
                            if bytes.len() + chunk.len() > 32 * 1024 * 1024 {
                                return None;
                            }
                            bytes.extend_from_slice(&chunk);
                        }
                        crate::playback::BifIndex::parse(bytes).map(Arc::new)
                    })
                    .await;
                let _ = weak.update(cx, |app, _| {
                    if let Some(v) = &mut app.active_video
                        && v.video_requests.is_current(session)
                    {
                        v.bif = index.ok().flatten();
                    }
                });
            })
            .detach();
        }
    }

    pub fn remember_video_tracks(&self) {
        if !self.settings.remember_tracks_per_title {
            return;
        }
        if let Some(v) = &self.active_video {
            let key = format!(
                "{}::{}",
                v.item.server_id,
                v.item.grandparent_id.as_deref().unwrap_or(&v.item.id)
            );
            let _ = self.engine.save_scoped_track_pref(ScopedTrackPref {
                item_key: key,
                audio_stream_id: v.selected_audio_id.clone(),
                subtitle_stream_id: Some(
                    v.selected_subtitle_id
                        .clone()
                        .unwrap_or_else(|| "off".into()),
                ),
                audio_delay_ms: v.audio_delay_ms,
                subtitle_delay_ms: v.subtitle_delay_ms,
            });
        }
    }

    // Compare preferences, not player state. Changing one default must leave
    // session overrides (including remembered title sync) alone.
    pub fn playback_settings_changed(
        &mut self,
        old: &cinlum_core::AppSettings,
        cx: &mut Context<Self>,
    ) {
        self.persist_settings(cx);
        if let Some(p) = self.active_audio.as_ref().and_then(|a| a.player.as_ref()) {
            p.update_playback_options(old, &self.settings, false);
        }
        update_video_options(
            self.active_video.as_ref().and_then(|v| v.player.as_ref()),
            self.opening_player(),
            old,
            &self.settings,
        );
        let Some(v) = &mut self.active_video else {
            return;
        };
        let a = old.playback_defaults.normalized();
        let b = self.settings.playback_defaults.normalized();
        if let Some(p) = &v.player {
            if a.volume != b.volume {
                v.volume = b.volume;
                p.set_double("volume", b.volume * 100.0);
            }
            if a.subtitle_position != b.subtitle_position {
                v.subtitle_position = b.subtitle_position;
                p.set_double("sub-pos", b.subtitle_position as f64);
            }
            if a.audio_delay_ms != b.audio_delay_ms {
                v.audio_delay_ms = b.audio_delay_ms;
                p.set_double("audio-delay", b.audio_delay_ms as f64 / 1000.0);
            }
            if a.subtitle_delay_ms != b.subtitle_delay_ms {
                v.subtitle_delay_ms = b.subtitle_delay_ms;
                p.set_double("sub-delay", b.subtitle_delay_ms as f64 / 1000.0);
            }
        }
        if a.zoom != b.zoom {
            self.video_set_zoom(b.zoom, cx);
        }
        if a.fit != b.fit {
            self.video_set_fit(b.fit, cx);
        }
        if a.speed != b.speed {
            self.video_set_speed(b.speed, cx);
        }
        if old.shader_preset != self.settings.shader_preset {
            self.video_apply_shader(&self.settings.shader_preset.clone(), cx);
        }
    }

    pub fn video_set_zoom(&mut self, scale: f64, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            v.zoom = scale.clamp(0.5, 3.0);
            Self::set_video_toast(v, format!("Zoom {}%", (v.zoom * 100.0).round() as i32));
            cx.notify();
        }
    }
    pub fn video_set_fit(&mut self, fit: VideoFit, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            v.fit_mode = fit;
            if let Some(p) = &v.player {
                p.set_video_fit(fit, self.mini_player.is_some() || self.pip_window.is_some());
            }
            cx.notify();
        }
    }
    pub fn video_set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        if !self.can_control_video() {
            return;
        }
        if let Some(v) = &mut self.active_video {
            v.speed = speed.clamp(0.25, 3.0);
            if let Some(p) = &v.player {
                p.set_double("speed", v.speed);
            }
            Self::set_video_toast(v, format!("Speed {}x", v.speed));
            if self
                .secondary
                .wt_state
                .as_ref()
                .is_some_and(|r| r.is_connected && r.can_control)
            {
                self.engine.wt_set_rate(v.speed);
            }
            cx.notify();
        }
    }
    pub fn video_set_sync(&mut self, subtitle: bool, value: i32, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            let value = value.clamp(-10_000, 10_000);
            if subtitle {
                v.subtitle_delay_ms = value;
            } else {
                v.audio_delay_ms = value;
            }
            if let Some(p) = &v.player {
                p.set_double(
                    if subtitle { "sub-delay" } else { "audio-delay" },
                    value as f64 / 1000.0,
                );
            }
            self.remember_video_tracks();
            cx.notify();
        }
    }
    pub fn video_sleep_timer(&mut self, minutes: Option<u64>, end: bool, cx: &mut Context<Self>) {
        if minutes.is_some() && !self.can_control_video() {
            return;
        }
        if let Some(v) = &mut self.active_video {
            v.sleep_deadline = minutes.map(|m| Instant::now() + Duration::from_secs(m * 60));
            v.sleep_at_end = end;
            Self::set_video_toast(
                v,
                if end {
                    "Sleep at end of video".into()
                } else {
                    minutes
                        .map(|m| format!("Sleep in {m} minutes"))
                        .unwrap_or("Sleep timer off".into())
                },
            );
            cx.notify();
        }
    }
    pub fn video_cancel_auto_skip(&mut self, dismiss: bool, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.active_video {
            if let Some(key) = &v.active_skip_key {
                v.cancelled_auto_skip.insert(key.clone());
                if dismiss {
                    v.dismissed_skips.insert(key.clone());
                    v.active_skip = None;
                }
            }
            v.auto_skip_started_epoch_ms = None;
            if let Some(prompt) = &mut v.active_skip {
                prompt.mode = SkipMode::ShowButton;
                prompt.auto_skip_countdown = None;
            }
            cx.notify();
        }
    }
    pub fn video_step_chapter(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(v) = &self.active_video {
            let target =
                crate::playback::chapter_target(&v.session.chapters, v.current_time_ms, delta);
            if let Some(target) = target {
                self.video_seek_to_ms(target, cx);
            }
        }
    }
    pub fn video_step_episode(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_advance_video() {
            return;
        }
        if delta > 0
            && let Some(next) = self.video_queue.next()
        {
            self.play_queued(next.id, true, window, cx);
            return;
        }
        if let Some(v) = &self.active_video {
            let next = v
                .queue
                .iter()
                .position(|i| i.id == v.item.id)
                .and_then(|i| i.checked_add_signed(delta))
                .and_then(|i| v.queue.get(i))
                .cloned()
                .or_else(|| {
                    if delta > 0 {
                        v.session.next_item.clone()
                    } else {
                        None
                    }
                });
            if let Some(next) = next {
                self.play_item(next, None, window, cx);
            }
        }
    }
    pub fn video_change_quality(
        &mut self,
        quality: TranscodeQuality,
        version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = &self.active_video else {
            return;
        };
        if v.session.is_offline || v.item.media_type == MediaType::Channel {
            return;
        }
        let edition = version.as_deref().unwrap_or(&v.session.version_id);
        let room_media = v
            .room_media
            .as_ref()
            .filter(|_| edition == v.session.version_id);
        if !crate::state::RoomMedia::permits_launch(room_media, self.engine.wt_state().as_ref()) {
            self.error_banner = Some("The host controls room playback.".into());
            cx.notify();
            return;
        }
        self.playback_restore = Some(PlaybackRestore {
            server_id: v.item.server_id.clone(),
            item_id: v.item.id.clone(),
            position_ms: Some(v.current_time_ms),
            requested_quality: Some(quality),
            playing: v.is_playing,
            volume: v.volume,
            muted: v.is_muted,
            speed: v.speed,
            zoom: v.zoom,
            fit: v.fit_mode,
            audio_delay_ms: v.audio_delay_ms,
            subtitle_delay_ms: v.subtitle_delay_ms,
            subtitle_position: v.subtitle_position,
        });
        let item = v.item.clone();
        let version = version.or_else(|| Some(v.session.version_id.clone()));
        self.play_item(item, version, window, cx);
    }

    pub fn video_hover_seek(
        &mut self,
        x: gpui::Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = self.active_video.as_mut().filter(|v| v.show_controls) else {
            return;
        };
        let Some(position) = v.timeline_position_ms(x) else {
            return;
        };
        v.seek_preview_ms = Some(position);
        v.seek_preview_x = x.into();
        let Some(bif) = v.bif.clone() else {
            cx.notify();
            return;
        };
        let (index, _) = bif.frame(position);
        if v.bif_preview_index == Some(index) {
            cx.notify();
            return;
        }
        if let Some(old) = v.bif_preview.take() {
            let _ = window.drop_image(old);
        }
        v.bif_preview_index = Some(index);
        cx.notify();
        let Some(mut request) = self.thumbnail_worker.submit(ThumbnailRequest {
            session: v.video_requests.session(),
            bif,
            position,
            index,
        }) else {
            return;
        };
        let tk = self.tokio.clone();
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                let ThumbnailRequest {
                    session,
                    bif,
                    position,
                    index,
                } = request;
                let image = tk
                    .spawn_blocking(move || {
                        let (_, jpeg) = bif.frame(position);
                        velorra::decode_to_bgra_render_image(jpeg)
                    })
                    .await
                    .ok()
                    .flatten();
                let Ok(Some(next)) = weak.update_in(cx, |app, window, cx| {
                    if let Some(v) = &mut app.active_video
                        && v.video_requests.is_current(session)
                        && v.bif_preview_index == Some(index)
                    {
                        if let Some(old) = v.bif_preview.take() {
                            let _ = window.drop_image(old);
                        }
                        v.bif_preview = image;
                        cx.notify();
                    }
                    app.thumbnail_worker.next(
                        app.active_video
                            .as_ref()
                            .map(|v| v.video_requests.session()),
                    )
                }) else {
                    break;
                };
                request = next;
            }
        })
        .detach();
    }

    pub fn video_surface_click(
        &mut self,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if count >= 2 {
            if let Some(v) = &mut self.active_video {
                v.pending_surface_click = None;
            }
            window.toggle_fullscreen();
            self.video_touch_hud(cx);
            return;
        }
        if self.active_video.as_ref().is_some_and(|v| {
            v.panel.is_some() || v.show_audio_menu || v.show_sub_menu || v.show_chapters_menu
        }) {
            self.close_player_menus(cx);
            return;
        }
        let token = Instant::now();
        let generation = self.playback_generation;
        if let Some(v) = &mut self.active_video {
            v.pending_surface_click = Some(token);
        }
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.playback_generation == generation
                    && app
                        .active_video
                        .as_ref()
                        .is_some_and(|v| v.pending_surface_click == Some(token))
                {
                    app.video_toggle_play_pause(cx);
                    if let Some(v) = &mut app.active_video {
                        v.pending_surface_click = None;
                    }
                }
            });
        })
        .detach();
    }

    pub fn tick_player_controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(video) = &mut self.active_video
            && let Some(feedback) = video.playback_feedback
        {
            if feedback.started.elapsed() >= Duration::from_millis(650) {
                video.playback_feedback = None;
            }
            // Animate even when the paused video is not producing frames.
            cx.notify();
        }
        if self
            .active_video
            .as_ref()
            .is_some_and(|v| v.sleep_deadline.is_some())
            && !self.can_control_video()
            && let Some(v) = &mut self.active_video
        {
            v.sleep_deadline = None;
            Self::set_video_toast(v, "Sleep timer canceled because room control changed");
            cx.notify();
        }
        let expired = self.active_video.as_ref().is_some_and(|v| {
            v.sleep_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
        });
        if expired {
            let playing = self.active_video.as_ref().is_some_and(|v| v.is_playing);
            if playing {
                self.video_toggle_play_pause(cx);
            }
            if let Some(v) = &mut self.active_video {
                v.sleep_deadline = None;
                if v.transitioning {
                    v.transition_transport.set(false);
                }
                Self::set_video_toast(v, "Sleep timer finished");
            }
            cx.notify();
        }
    }

    pub fn video_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(video) = self.active_video.as_ref() else {
            return;
        };
        let frame = video.current_frame.clone();
        #[cfg(target_os = "macos")]
        let frame = match &video.player {
            Some(player) => player.screenshot_frame(frame),
            None => frame,
        };
        let Some(frame) = frame else {
            self.error_banner = Some(SCREENSHOT_ERROR.into());
            cx.notify();
            return;
        };
        let pictures = if std::env::var_os("CINLUM_DATA_DIR").is_none() {
            directories::UserDirs::new().and_then(|d| d.picture_dir().map(|p| p.join("Cinlum")))
        } else {
            None
        };
        let Some(directory) =
            pictures.or_else(|| crate::resolve_data_dir().map(|dir| dir.join("screenshots")))
        else {
            self.error_banner = Some(SCREENSHOT_ERROR.into());
            cx.notify();
            return;
        };
        let path = directory.join(crate::theme::screenshot_file_name(
            &jiff::ZonedDateTime::now(),
        ));
        let tk = self.tokio.clone();
        cx.spawn(async move |weak, cx| {
            let result = tk
                .spawn_blocking(move || -> anyhow::Result<_> {
                    std::fs::create_dir_all(&directory)?;
                    let size = frame.size(0);
                    let mut pixels = frame
                        .as_bytes(0)
                        .ok_or_else(|| anyhow::anyhow!("No frame available"))?
                        .to_vec();
                    for p in pixels.as_chunks_mut::<4>().0 {
                        p.swap(0, 2);
                    }
                    write_screenshot(&path, |file| {
                        encode_screenshot(file, &pixels, size.width.0 as u32, size.height.0 as u32)
                    })
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                match result {
                    Ok(Ok(path)) => {
                        clear_screenshot_error(&mut app.error_banner);
                        app.toast = Some(format!("Screenshot saved: {}", path.display()))
                    }
                    _ => app.error_banner = Some(SCREENSHOT_ERROR.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn video_search_subtitles(&mut self, cx: &mut Context<Self>) {
        let Some(v) = &mut self.active_video else {
            return;
        };
        if v.video_requests.part_changed
            || v.subtitle_search_busy
            || v.transitioning
            || !v.supports_subtitle_search()
        {
            return;
        }
        v.online_subtitles.clear();
        v.subtitle_search_complete = false;
        v.subtitle_search_busy = true;
        v.subtitle_search_error = None;
        let sid = v.item.server_id.clone();
        let iid = v.item.id.clone();
        let language = self
            .subtitle_language_input
            .read(cx)
            .text()
            .trim()
            .to_string();
        let query = self.subtitle_query_input.read(cx).text().trim().to_string();
        v.subtitle_criteria = Some(format!(
            "Results for {} · {}",
            if query.is_empty() {
                "current title"
            } else {
                &query
            },
            if language.is_empty() {
                "any language"
            } else {
                &language
            }
        ));
        let session = v.video_requests.session();
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = tk
                .spawn(async move {
                    engine
                        .search_online_subtitles(
                            sid,
                            iid,
                            language,
                            (!query.is_empty()).then_some(query),
                        )
                        .await
                })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if let Some(v) = &mut app.active_video
                    && v.video_requests.is_current(session)
                {
                    v.subtitle_search_busy = false;
                    match result {
                        Ok(Ok(rows)) => {
                            v.subtitle_search_complete = true;
                            v.online_subtitles = rows;
                        }
                        Ok(Err(e)) => v.subtitle_search_error = Some(e.to_string()),
                        Err(e) => v.subtitle_search_error = Some(e.to_string()),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn video_download_subtitle(
        &mut self,
        subtitle: SubtitleSearchResult,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = &mut self.active_video else {
            return;
        };
        if v.video_requests.part_changed
            || v.subtitle_search_busy
            || v.transitioning
            || !v.supports_subtitle_search()
        {
            return;
        }
        v.subtitle_search_busy = true;
        v.subtitle_search_error = None;
        let sid = v.item.server_id.clone();
        let iid = v.item.id.clone();
        let playback = v.session.clone();
        let plex_part = v.plex_part.clone();
        let key = subtitle.download_key;
        let refresh_only = v.video_requests.needs_refresh(&key);
        let engine = Arc::clone(&self.engine);
        let tk = self.tokio.clone();
        let session = v.video_requests.session();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            if !refresh_only {
                let download = engine.clone();
                let (server,item,request) = (sid.clone(),iid.clone(),key.clone());
                let result = tk.spawn(async move {
                    download.download_online_subtitle(server,item,request).await
                }).await;
                let accepted = weak.update(cx, |app,cx| {
                    let Some(v) = &mut app.active_video else {return false;};
                    if !v.video_requests.is_current(session) {return false;}
                    match result {
                        Ok(Ok(_)) => {
                            v.video_requests.accepted(key);
                            return true;
                        }
                        Ok(Err(e)) => v.subtitle_search_error = Some(e.to_string()),
                        Err(e) => v.subtitle_search_error = Some(e.to_string()),
                    }
                    v.subtitle_search_busy = false;
                    cx.notify();
                    false
                });
                if !accepted.unwrap_or(false) { return; }
            }
            let result = tk.spawn(async move {
                let detail = engine.refresh_playback_detail(sid,iid,&playback,plex_part.as_ref()).await?;
                edition_subtitles(&detail.versions,&playback.version_id).map_err(cinlum_core::engine::PlaybackRefreshError::from)
            }).await;
            let _ = weak.update(cx, |app,cx| {
                let Some(v) = &mut app.active_video else { return; };
                if !v.video_requests.is_current(session) { return; }
                v.subtitle_search_busy = false;
                if matches!(result, Ok(Err(cinlum_core::engine::PlaybackRefreshError::PartChanged))) {
                    v.video_requests.part_changed = true;
                    cx.notify();
                    return;
                }
                if v.transitioning {
                    v.subtitle_search_error = Some("Subtitle downloaded. Retry refresh when playback resumes.".into());
                    cx.notify();
                    return;
                }
                let outcome = match result {
                    Ok(Ok(streams)) => SubtitleRefresh::install(&mut v.session.subtitle_streams, streams),
                    _ => SubtitleRefresh::Unchanged,
                };
                match outcome {
                    SubtitleRefresh::NewTracks => {
                        v.subtitle_search_error = Some("New tracks are available. Choose one in Subtitles or retry the refresh if yours is missing.".into());
                    }
                    SubtitleRefresh::Unchanged => {
                        v.subtitle_search_error = Some("Could not identify the requested subtitle. Check Subtitles or choose Retry refresh.".into());
                    }
                }
                cx.notify();
            });
        }).detach();
    }
}

impl CinlumApp {
    pub fn video_return_from_pip(&mut self, cx: &mut Context<Self>) {
        self.pip_generation = self.pip_generation.wrapping_add(1);
        self.pip_opening = false;
        let Some(pip) = self.pip_window.take() else {
            return;
        };
        self.pip_closed_subscription = None;
        #[cfg(target_os = "macos")]
        {
            self.attached_video_player = None;
        }
        if let Some(video) = &mut self.active_video {
            video.show_controls = true;
            video.last_interaction = Instant::now();
            video.pending_surface_click = None;
            if let Some(player) = &video.player {
                player.set_video_fit(video.fit_mode, false);
            }
        }
        let main = self.main_window;
        cx.defer(move |cx| {
            let _ = pip.update(cx, |view, window, _| {
                view.release_frame(window);
                window.remove_window();
            });
            let _ = main.update(cx, |_, window, _| {
                crate::views::floating_player::show_main_window(window);
            });
        });
        cx.notify();
    }

    pub fn video_toggle_pip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip_window.is_some() {
            self.video_return_from_pip(cx);
            return;
        }
        if self.pip_opening {
            return;
        }
        self.close_player_menus(cx);
        let was_mini = self.mini_player.take().is_some();
        let Some(video) = &mut self.active_video else {
            return;
        };
        let item_key = (video.item.server_id.clone(), video.item.id.clone());
        let frame = video.current_frame.clone();
        let playing = video.is_playing;
        video.pending_surface_click = None;
        video.seek_dragging = false;
        video.volume_dragging = false;
        if let Some(player) = &video.player {
            if was_mini {
                player.set_video_fit(video.fit_mode, false);
            } else {
                player.invalidate_frame();
            }
        }
        let entity = cx.entity();
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                window.display(cx).map(|display| display.id()),
                gpui::size(gpui::px(480.0), gpui::px(270.0)),
                cx,
            ))),
            window_min_size: Some(gpui::size(gpui::px(320.0), gpui::px(180.0))),
            display_id: window.display(cx).map(|display| display.id()),
            ..velorra::floating_window_options()
        };
        self.pip_opening = true;
        let generation = self.pip_generation;
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                crate::views::player::FloatingPlayer::new(entity, frame, playing, window, cx)
            })
        });
        // The floating view also reads CinlumApp. After its first render, update_in
        // can resolve to PiP itself, making the handle below appear to be closed.
        let main = self
            .main_window
            .downcast::<Self>()
            .expect("Cinlum main window");
        cx.spawn(async move |_, cx| {
            let result = opening.await;
            let opened = result.as_ref().ok().copied();
            let updated = main.update(cx, |app, window, cx| {
                let current = generation == app.pip_generation;
                if current {
                    app.pip_opening = false;
                }
                match result {
                    Ok(handle) => {
                        if !current
                            || app
                                .active_video
                                .as_ref()
                                .map(|video| (&video.item.server_id, &video.item.id))
                                != Some((&item_key.0, &item_key.1))
                        {
                            cx.defer(move |cx| {
                                let _ = handle.update(cx, |view, window, _| {
                                    view.release_frame(window);
                                    window.remove_window();
                                });
                            });
                            return;
                        }
                        app.pip_window = Some(handle);
                        if let Some(video) = &app.active_video
                            && let Some(player) = &video.player
                        {
                            player.set_video_fit(video.fit_mode, true);
                        }
                        let entity = cx.entity().downgrade();
                        app.pip_closed_subscription =
                            Some(cx.on_window_closed(move |cx, closed| {
                                if closed == handle.window_id() {
                                    let entity = entity.clone();
                                    cx.defer(move |cx| {
                                        let _ = entity.update(cx, |app, cx| {
                                            if app.pip_window == Some(handle) {
                                                app.video_return_from_pip(cx);
                                            }
                                        });
                                    });
                                }
                            }));
                        // Closure can precede observer installation while open_window awaits.
                        if handle.read(cx).is_err() {
                            app.video_return_from_pip(cx);
                            return;
                        }
                        if let Some(frame) = app
                            .active_video
                            .as_ref()
                            .and_then(|video| video.current_frame.clone())
                        {
                            let _ = window.drop_image(frame);
                        }
                        crate::views::floating_player::hide_main_window(window);
                        // The PiP window is created without focus so opening it does not
                        // interrupt playback. Once the main window is hidden, explicitly
                        // activate the floating window so macOS cannot leave it behind the
                        // window that was previously active.
                        let _ = handle.update(cx, |_, pip_window, _| {
                            pip_window.activate_window();
                        });
                    }
                    Err(_) if !current => return,
                    Err(error) => {
                        app.error_banner = Some(format!("Couldn't open mini player: {error}"))
                    }
                }
                cx.notify();
            });
            if updated.is_err()
                && let Some(handle) = opened
            {
                let _ = handle.update(cx, |view, window, _| {
                    view.release_frame(window);
                    window.remove_window();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl CinlumApp {
    pub(crate) fn video_permissions(&self) -> (bool, bool) {
        let room = self.engine.wt_state();
        let active = self
            .active_video
            .as_ref()
            .and_then(|v| v.room_media.as_ref());
        let transport = crate::state::RoomMedia::permits_transport(active, room.as_ref());
        (
            transport,
            transport && crate::state::RoomMedia::permits_launch(None, room.as_ref()),
        )
    }

    pub fn can_control_video(&self) -> bool {
        self.video_permissions().0
    }

    pub fn can_advance_video(&self) -> bool {
        self.video_permissions().1
    }
    pub fn run_player_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            "play_pause" => self.video_toggle_play_pause(cx),
            "seek_forward" => self.video_seek_relative(10.0, cx),
            "seek_backward" => self.video_seek_relative(-10.0, cx),
            "volume_up" => self.video_adjust_volume(0.1, cx),
            "volume_down" => self.video_adjust_volume(-0.1, cx),
            "mute" => self.video_toggle_mute(cx),
            "fullscreen" => {
                if self.mini_player.is_some() {
                    self.video_toggle_mini_player(window, cx);
                }
                window.toggle_fullscreen();
            }
            "skip_marker" => self.video_skip_active_marker(cx),
            "zoom_in" | "zoom_out" | "zoom_reset" => {
                let old = self.active_video.as_ref().map(|v| v.zoom).unwrap_or(1.0);
                self.video_set_zoom(
                    match action {
                        "zoom_in" => old + 0.1,
                        "zoom_out" => old - 0.1,
                        _ => 1.0,
                    },
                    cx,
                );
            }
            "speed_up" | "speed_down" => {
                let speed = self.active_video.as_ref().map(|v| v.speed).unwrap_or(1.0);
                self.video_set_speed(speed + if action == "speed_up" { 0.25 } else { -0.25 }, cx);
            }
            "cycle_audio" => {
                if let Some(v) = &self.active_video
                    && !v.session.audio_streams.is_empty()
                {
                    let idx = v
                        .session
                        .audio_streams
                        .iter()
                        .position(|s| Some(&s.id) == v.selected_audio_id.as_ref())
                        .map(|i| (i + 1) % v.session.audio_streams.len())
                        .unwrap_or(0);
                    let stream = v.session.audio_streams[idx].clone();
                    self.video_select_audio(stream.id, idx, stream.display_title, cx);
                }
            }
            "cycle_subtitles" => {
                if let Some(v) = &self.active_video {
                    let next = next_subtitle(
                        &v.session.subtitle_streams,
                        v.selected_subtitle_id.as_deref(),
                        v.pending_subtitle.as_ref(),
                    )
                    .cloned();
                    self.video_select_subtitle(next, cx);
                }
            }
            "pip" => self.video_toggle_pip(window, cx),
            "screenshot" => self.video_screenshot(cx),
            "next_episode" => self.video_step_episode(1, window, cx),
            "previous_episode" => self.video_step_episode(-1, window, cx),
            "next_chapter" => self.video_step_chapter(1, cx),
            "previous_chapter" => self.video_step_chapter(-1, cx),
            _ => return false,
        }
        self.video_touch_hud(cx);
        true
    }
}

impl CinlumApp {
    pub fn video_apply_shader(&mut self, preset: &str, cx: &mut Context<Self>) {
        let Some(v) = &mut self.active_video else {
            return;
        };
        let Some(player) = &v.player else {
            return;
        };
        if !player.supports_shader_preset(preset) {
            Self::set_video_toast(v, "GPU shaders are unavailable on this renderer");
            cx.notify();
            return;
        }
        let files = shader_files(preset);
        let root = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()));
        let candidates: Vec<_> = root
            .iter()
            .flat_map(|p| [p.join("../Resources/shaders"), p.join("shaders")])
            .chain(std::iter::once(
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/shaders"),
            ))
            .collect();
        let root = candidates
            .into_iter()
            .find(|p| files.iter().all(|f| p.join(f).is_file()));
        let Some(root) = root else {
            Self::set_video_toast(v, "Shader resources could not be found");
            cx.notify();
            return;
        };
        let paths = files
            .iter()
            .map(|f| root.join(f).to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        if let Err(error) = player.set_shader_paths(&paths) {
            Self::set_video_toast(v, error.to_string());
            cx.notify();
            return;
        }
        player.invalidate_frame();
        if self.settings.shader_preset != preset {
            self.settings.shader_preset = preset.to_string();
            self.persist_settings(cx);
        }
    }
}

fn shader_files(preset: &str) -> &'static [&'static str] {
    match preset {
        "anime4k_fast" => &[
            "anime4k/Anime4K_Compute_Statistics.glsl",
            "anime4k/Anime4K_Restore_CNN_M.glsl",
            "anime4k/Anime4K_Upscale_CNN_x2_M.glsl",
            "anime4k/Anime4K_Clamp_Highlights.glsl",
        ],
        "anime4k_hq" => &[
            "anime4k/Anime4K_Compute_Statistics.glsl",
            "anime4k/Anime4K_Restore_CNN_VL.glsl",
            "anime4k/Anime4K_Upscale_CNN_x2_VL.glsl",
            "anime4k/Anime4K_Clamp_Highlights.glsl",
        ],
        "artcnn" => &["artcnn/ArtCNN_C4F16.glsl"],
        "nvscaler" => &["nvscaler/NVScaler.glsl"],
        _ => &[],
    }
}

#[test]
fn anime4k_computes_statistics_before_restoration_and_clamps_last() {
    for preset in ["anime4k_fast", "anime4k_hq"] {
        let files = shader_files(preset);
        assert_eq!(files.len(), 4);
        assert!(files[0].ends_with("Anime4K_Compute_Statistics.glsl"));
        assert!(files[1].contains("Restore"));
        assert!(files[2].contains("Upscale"));
        assert!(files[3].ends_with("Anime4K_Clamp_Highlights.glsl"));
    }
}
