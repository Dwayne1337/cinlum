use super::*;
use std::io::{BufRead, BufReader, Write};

#[test]
#[ignore = "requires local ffmpeg and libmpv"]
fn stalled_open_can_be_replaced_before_the_first_request_finishes() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("clip.mp4");
    let clip = std::process::Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=s=64x64:r=10:d=6",
            "-c:v",
            "libx264",
            "-g",
            "10",
            "-movflags",
            "+faststart",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(clip.status.success());
    let bytes = std::fs::read(path).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = cinlum_core::PlaybackSessionInfo {
        progress_owner: None,
        stream_url: format!("http://{}/clip.mp4", listener.local_addr().unwrap()),
        hls_stream_url: None,
        container: None,
        is_direct_play: true,
        is_offline: false,
        headers: vec![],
        version_id: "stall".into(),
        audio_streams: vec![],
        subtitle_streams: vec![],
        chapters: vec![],
        markers: vec![],
        resume_position_ms: 2000,
        next_item: None,
        scrub_bif_url: None,
    };
    let settings = AppSettings {
        hardware_decoding: false,
        ..Default::default()
    };
    let open = || MpvPlayer::start_video(&session, &settings, None, None, None, true).unwrap();
    let start = Instant::now();
    let accept = || loop {
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            for line in BufReader::new(&mut stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            break stream;
        }
        assert!(start.elapsed() < Duration::from_secs(8));
        std::thread::sleep(Duration::from_millis(10));
    };
    let old = open();
    let _unanswered = accept();
    let mut stall = VideoStall::default();
    for (seconds, expected) in [(0, StallAction::Wait), (25, StallAction::Reconnect)] {
        let stats = old.poll_stats();
        assert!(old.is_loading());
        assert_eq!(
            stall.observe(start + Duration::from_secs(seconds), true, &stats, 2000),
            expected
        );
    }
    old.stop_immediately();
    let replacement = open();
    replacement.set_flag("pause", false);
    drop(old);
    let mut stream = accept();
    // Advertise byte ranges so mpv can seek to the confirmed position.
    let length = bytes.len();
    write!(
        stream,
        "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\n\
         Content-Range: bytes 0-{}/{length}\r\nContent-Type: video/mp4\r\n\
         Content-Length: {length}\r\nConnection: close\r\n\r\n",
        length - 1
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
    drop(stream);
    loop {
        let stats = replacement.poll_stats();
        assert!(stats.error.is_none(), "{stats:?}");
        if replacement.render_next_frame().is_some() && stats.running {
            assert!(stats.current_time_ms >= 1900, "{stats:?}");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{stats:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
