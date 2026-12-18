use super::*;

#[test]
#[ignore = "requires local ffmpeg and libmpv; validates idle video rendering and resize"]
fn idle_callbacks_skip_readback_but_resize_and_invalidation_redraw() {
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    let fixture = tempfile::tempdir().unwrap();
    let clip = fixture.path().join("paused.mp4");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x64:r=10:d=1[r];color=c=lime:s=64x64:r=10:d=3[g];[r][g]concat=n=2:v=1:a=0",
                "-t",
                "4",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );
    let session = PlaybackSessionInfo {
        progress_owner: None,
        stream_url: clip.to_string_lossy().into_owned(),
        hls_stream_url: None,
        container: Some("mp4".into()),
        is_direct_play: true,
        is_offline: true,
        headers: vec![],
        version_id: "idle-test".into(),
        audio_streams: vec![],
        subtitle_streams: vec![],
        chapters: vec![],
        markers: vec![],
        resume_position_ms: 0,
        next_item: None,
        scrub_bif_url: None,
    };
    let settings = AppSettings {
        hardware_decoding: false,
        audio_passthrough: false,
        ..Default::default()
    };
    let player = MpvPlayer::start_video(&session, &settings, None, None, None, false).unwrap();
    assert!(
        player
            .get_string("options/clipboard-backends")
            .is_none_or(|value| value.is_empty())
    );
    player.set_render_size(1280, 720);

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let stats = player.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        if player.render_next_frame().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "video did not produce its first frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(player.get_double("video-out-params/aspect"), Some(1.0));
    // Genuine playback frames must still arrive at the old resolution during a drag.
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut frames = 0;
    let mut step = 0;
    while frames < 2 {
        step += 1;
        player.set_render_size(1280 + step * 2, 720);
        if let Some(frame) = player.render_next_frame() {
            assert_eq!(frame.size(0).width.0, 1280);
            frames += 1;
        }
        assert!(Instant::now() < deadline, "resize stalled video");
        std::thread::sleep(Duration::from_millis(10));
    }
    player.set_render_size(1280, 720);
    player.set_flag("pause", true);
    // Drain genuine pause/renderer updates before delivering callbacks with no new pixels.
    for _ in 0..30 {
        player.poll_stats();
        player.render_next_frame();
        std::thread::sleep(Duration::from_millis(10));
    }

    let started = Instant::now();
    let mut readbacks = 0;
    for _ in 0..120 {
        // The native callback signals that update() must run, not that a new frame exists.
        unsafe {
            mpv_sw_update_cb(
                (&*player.render.signal as *const RenderSignal)
                    .cast_mut()
                    .cast(),
            )
        };
        readbacks += usize::from(player.render_next_frame().is_some());
    }
    eprintln!(
        "idle-render: 120 callbacks, {readbacks} readbacks at 1280x720, {:.6} seconds, gpu={}",
        started.elapsed().as_secs_f64(),
        player.supports_shaders(),
    );
    assert_eq!(
        readbacks, 0,
        "idle notifications must not allocate or upload a duplicate frame"
    );

    player.invalidate_frame();
    assert!(
        player.render_next_frame().is_some(),
        "explicit invalidation must still redraw a paused frame"
    );
    let mut now = Instant::now();
    for step in 1..=40 {
        now += Duration::from_millis(16);
        player.set_render_size_at(1280 - 16 * step, 720 - 9 * step, now);
        assert!(
            player.render_next_frame().is_none(),
            "drag forced a duplicate readback"
        );
    }
    player.set_render_size_at(640, 360, now + RenderSize::SETTLE);
    let resized = player
        .render_next_frame()
        .expect("resizing a paused video must redraw");
    assert_eq!(resized.size(0).width.0, 640);
    assert_eq!(resized.size(0).height.0, 360);

    let center = |frame: &gpui::RenderImage| {
        let size = frame.size(0);
        let index = ((size.height.0 / 2 * size.width.0 + size.width.0 / 2) * 4) as usize;
        let bytes = frame.as_bytes(0).unwrap();
        (bytes[index + 2], bytes[index + 1]) // BGRA
    };
    let (red, green) = center(&resized);
    assert!(red.saturating_sub(green) > 60, "expected red before seek");
    player.command(&["seek", "1.5", "absolute+exact"]);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let stats = player.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        if stats.current_time_ms >= 1400
            && let Some(frame) = player.render_next_frame()
        {
            let (red, green) = center(&frame);
            if green.saturating_sub(red) > 60 {
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "seeking while paused must deliver the green frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires local ffmpeg and libmpv; validates macOS zero-copy IOSurface orientation and resize"]
fn iosurface_playback_renders_right_side_up_and_settles_resize() {
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    let fixture = tempfile::tempdir().unwrap();
    let clip = fixture.path().join("split.mp4");
    // Top half red, bottom half blue so any vertical flip is immediately caught.
    assert!(
        Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=128x64:r=15:d=3[top];color=c=blue:s=128x64:r=15:d=3[bot];[top][bot]vstack",
                "-t",
                "3",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );
    let session = PlaybackSessionInfo {
        progress_owner: None,
        stream_url: clip.to_string_lossy().into_owned(),
        hls_stream_url: None,
        container: Some("mp4".into()),
        is_direct_play: true,
        is_offline: true,
        headers: vec![],
        version_id: "iosurface-test".into(),
        audio_streams: vec![],
        subtitle_streams: vec![],
        chapters: vec![],
        markers: vec![],
        resume_position_ms: 0,
        next_item: None,
        scrub_bif_url: None,
    };
    let settings = AppSettings {
        hardware_decoding: false,
        audio_passthrough: false,
        ambient_lighting: true,
        ..Default::default()
    };
    let player = MpvPlayer::start_video(&session, &settings, None, None, None, false).unwrap();
    assert!(player.uses_native_surface());
    player.set_render_size(640, 360);

    let deadline = Instant::now() + Duration::from_secs(8);
    let surface = loop {
        let stats = player.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        if let Some(surface) = player.render_next_iosurface_for_test() {
            break surface;
        }
        assert!(
            Instant::now() < deadline,
            "IOSurface never produced a frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    // Wait briefly for the flushed GPU render to retire before reading IOSurface memory.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((surface.width(), surface.height()), (640, 360));
    let top = surface.pixel_bgra(320, 90).unwrap();
    let bot = surface.pixel_bgra(320, 270).unwrap();
    // BGRA: red is high byte 2, blue is high byte 0.
    assert!(
        top[2].saturating_sub(top[0]) > 100,
        "expected top half red in IOSurface, got BGRA {top:?} (bottom={bot:?})"
    );
    assert!(
        bot[0].saturating_sub(bot[2]) > 100,
        "expected bottom half blue in IOSurface, got BGRA {bot:?} (top={top:?})"
    );

    // Pause, drag resize across 20 steps ending at `now`, then verify commit_if_settled snaps to final size.
    player.set_flag("pause", true);
    let now = Instant::now();
    for step in 1..=20 {
        player.set_render_size_at(
            640 + step * 16,
            360 + step * 9,
            now - Duration::from_millis((20 - step) as u64 * 10),
        );
    }
    let final_w = 640 + 20 * 16;
    let final_h = 360 + 20 * 9;
    std::thread::sleep(RenderSize::SETTLE + Duration::from_millis(30));
    let settled = player
        .render_next_iosurface_for_test()
        .expect("settled IOSurface resize must redraw paused frame");
    assert_eq!((settled.width(), settled.height()), (final_w, final_h));
}

#[test]
#[ignore = "requires local ffmpeg and libmpv; validates external subtitle loading"]
fn external_subtitles_are_selected_after_initial_load_and_media_replacement() {
    use std::{
        process::Command,
        time::{Duration, Instant},
    };
    let fixture = tempfile::tempdir().unwrap();
    let clip = fixture.path().join("clip.mp4");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x64:r=10",
                "-t",
                "8",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y"
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success()
    );
    let first = fixture.path().join("first.srt");
    let second = fixture.path().join("second.srt");
    std::fs::write(&first, "1\n00:00:00,000 --> 00:00:07,500\nFIRST SUBTITLE\n").unwrap();
    std::fs::write(
        &second,
        "1\n00:00:00,000 --> 00:00:07,500\nREPLACEMENT SUBTITLE\n",
    )
    .unwrap();
    let session = PlaybackSessionInfo {
        progress_owner: None,
        stream_url: clip.to_string_lossy().into_owned(),
        hls_stream_url: None,
        container: Some("mp4".into()),
        is_direct_play: true,
        is_offline: true,
        headers: vec![],
        version_id: "subtitle".into(),
        audio_streams: vec![],
        subtitle_streams: vec![],
        chapters: vec![],
        markers: vec![],
        resume_position_ms: 0,
        next_item: None,
        scrub_bif_url: None,
    };
    let settings = AppSettings {
        hardware_decoding: false,
        audio_passthrough: false,
        ..Default::default()
    };
    let player =
        MpvPlayer::start_video(&session, &settings, None, None, first.to_str(), false).unwrap();
    let wait = |expected: &str| {
        let mut confirmed = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let stats = player.poll_stats();
            assert!(stats.error.is_none(), "{stats:?}");
            player.render_next_frame();
            // The subtitle can become visible before its command reply is drained.
            if let Some(success) = player.take_subtitle_result() {
                assert!(success, "failed to add {expected}");
                confirmed = true;
            }
            if confirmed
                && player
                    .get_string("sub-text")
                    .is_some_and(|text| text.contains(expected))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "missing {expected}: tracks={:?}",
                player.get_string("track-list")
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait("FIRST SUBTITLE");

    // Queue a replacement before draining the first sub-add reply. Failure
    // of the latest request must leave both mpv and the UI on the original.
    let confirmed = player.get_string("sid").unwrap();
    let missing = fixture.path().join("missing.srt");
    player.select_subtitle_track(None, second.to_str()).unwrap();
    player
        .select_subtitle_track(None, missing.to_str())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stats = player.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        assert_eq!(
            player.get_string("sid").as_deref(),
            Some(confirmed.as_str())
        );
        if let Some(success) = player.take_subtitle_result() {
            assert!(!success);
            assert_eq!(player.active_external_subtitle().as_deref(), first.to_str());
            break;
        }
        assert!(Instant::now() < deadline, "missing queued subtitle reply");
        std::thread::sleep(Duration::from_millis(10));
    }
    player
        .load_video(&session, &settings, None, None, second.to_str(), false)
        .unwrap();
    wait("REPLACEMENT SUBTITLE");
    player
        .load_video(&session, &settings, None, None, first.to_str(), false)
        .unwrap();
    assert!(player.subtitles.lock().unwrap().queued.is_some());
    player.select_subtitle_track(None, None).unwrap();
    assert!(player.subtitles.lock().unwrap().queued.is_none());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stats = player.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        if !player.is_loading() && player.render_next_frame().is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "replacement did not produce a frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    {
        let commands = player.subtitles.lock().unwrap();
        assert!(commands.queued.is_none() && commands.waiting.is_none());
        assert!(commands.result.is_none() && commands.active.is_none());
    }
    assert_eq!(
        player.get_string("sid").as_deref(),
        Some("no"),
        "Off must cancel a queued sidecar"
    );
    for during_open in [false, true] {
        if during_open {
            player
                .load_video(&session, &settings, None, None, missing.to_str(), false)
                .unwrap();
        } else {
            player
                .select_subtitle_track(None, missing.to_str())
                .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let stats = player.poll_stats();
            assert!(stats.error.is_none(), "{stats:?}");
            if let Some(result) = player.take_subtitle_result() {
                assert!(!result, "missing subtitle reported success");
                break;
            }
            assert!(Instant::now() < deadline, "missing subtitle reply");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
