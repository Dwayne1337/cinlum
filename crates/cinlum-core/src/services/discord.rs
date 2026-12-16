#[cfg(target_os = "macos")]
mod imp {
    use serde_json::json;
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    const MONITOR_INTERVAL: Duration = Duration::from_millis(250);
    const INITIAL_RETRY: Duration = Duration::from_millis(250);

    pub struct DiscordRpc {
        latest: Arc<Mutex<Option<serde_json::Value>>>,
        wake: mpsc::SyncSender<()>,
    }

    impl DiscordRpc {
        pub fn new() -> Self {
            Self::with_connector(connect)
        }

        fn with_connector(
            mut connect: impl FnMut() -> Option<UnixStream> + Send + 'static,
        ) -> Self {
            let (wake, rx) = mpsc::sync_channel(1);
            let latest = Arc::new(Mutex::new(None::<serde_json::Value>));
            let pending = latest.clone();
            // The UI replaces pending activity without waiting on IPC. One
            // worker owns all I/O, so a clear supersedes any delayed update.
            let _ = std::thread::Builder::new()
                .name("cinlum-presence".into())
                .spawn(move || {
                    let mut socket = None;
                    let mut incoming = Vec::new();
                    let mut activity = serde_json::Value::Null;
                    let mut delay = INITIAL_RETRY;
                    loop {
                        // Only an active presence needs monitoring or retries.
                        // A new submission wakes either wait immediately.
                        let wake = if activity.is_null() {
                            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                        } else if socket.is_some() {
                            rx.recv_timeout(MONITOR_INTERVAL)
                        } else {
                            rx.recv_timeout(delay)
                        };
                        match wake {
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if let Some(stream) = socket.as_mut() {
                                    if monitor(stream, &mut incoming).is_err() {
                                        socket = None;
                                    }
                                    continue;
                                }
                                delay = (delay * 2).min(Duration::from_secs(30));
                            }
                            Ok(()) => {
                                let Some(latest) = pending.lock().unwrap().take() else {
                                    continue;
                                };
                                activity = latest;
                                delay = INITIAL_RETRY;
                            }
                        }
                        if socket.is_none() {
                            if activity.is_null() {
                                continue;
                            }
                            incoming.clear();
                            socket = connect();
                        }
                        // A title or clear may have arrived during the handshake.
                        if pending.lock().unwrap().is_some() {
                            continue;
                        }
                        if let Some(stream) = socket.as_mut() {
                            let payload = json!({
                                "cmd":"SET_ACTIVITY",
                                "args":{"pid":std::process::id(),"activity":activity},
                                "nonce":uuid::Uuid::new_v4().to_string(),
                            });
                            if write_frame(stream, 1, &payload.to_string()).is_ok() {
                                delay = INITIAL_RETRY;
                            } else {
                                socket = None;
                            }
                        }
                    }
                });
            Self { latest, wake }
        }

        fn publish(&self, activity: serde_json::Value) {
            *self.latest.lock().unwrap() = Some(activity);
            let _ = self.wake.try_send(());
        }

        pub fn update_presence(
            &self,
            title: &str,
            subtitle: Option<&str>,
            is_playing: bool,
            remaining_secs: Option<i64>,
        ) {
            // Preserve the episode context without letting it hide a pause.
            let state = match (is_playing, subtitle.filter(|s| !s.trim().is_empty())) {
                (true, subtitle) => subtitle.unwrap_or("Watching on Cinlum").to_owned(),
                (false, Some(subtitle)) => format!("Paused · {subtitle}"),
                (false, None) => "Paused".into(),
            };
            let mut activity = json!({
                "details":title,
                "state":state,
                "type":3,
                "assets":{"large_image":"cinlum_icon","large_text":"Cinlum for macOS"}
            });
            if is_playing
                && let Some(rem) = remaining_secs
                && rem > 0
            {
                activity["timestamps"] = json!({"end":crate::services::library_cache::now_seconds().saturating_add(rem)});
            }
            self.publish(activity);
        }

        pub fn clear_presence(&self) {
            self.publish(serde_json::Value::Null);
        }
    }

    impl Drop for DiscordRpc {
        fn drop(&mut self) {
            self.clear_presence();
        }
    }

    const CINLUM_APP_ID: &str = "1582751370354757754";

    fn application_id(override_id: Option<&str>) -> &str {
        override_id
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(CINLUM_APP_ID)
    }

    fn private_runtime_dir() -> Option<PathBuf> {
        // Ask macOS directly. TMPDIR may be overridden or point to shared /tmp.
        let mut buf = [0u8; libc::PATH_MAX as usize];
        // SAFETY: confstr receives a writable buffer and its exact byte capacity.
        let len = unsafe {
            libc::confstr(
                libc::_CS_DARWIN_USER_TEMP_DIR,
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        if len <= 1 || len > buf.len() {
            return None;
        }
        let dir = PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..len - 1]));
        let meta = dir.symlink_metadata().ok()?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        (dir.is_absolute() && meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0)
            .then_some(dir)
    }

    fn is_local_socket(path: &Path) -> bool {
        path.symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
    }

    fn connect() -> Option<UnixStream> {
        let override_id = std::env::var("CINLUM_DISCORD_APP_ID").ok();
        let id = application_id(override_id.as_deref());
        let tmp = private_runtime_dir()?;
        (0..10).find_map(|i| {
            let path = tmp.join(format!("discord-ipc-{i}"));
            if !is_local_socket(&path) {
                return None;
            }
            let stream = UnixStream::connect(path).ok()?;
            handshake(stream, id).ok()
        })
    }

    fn handshake(mut stream: UnixStream, id: &str) -> std::io::Result<UnixStream> {
        let timeout = Some(std::time::Duration::from_millis(500));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        write_frame(&mut stream, 0, &json!({"v":1,"client_id":id}).to_string())?;
        let reply = read_frame(&mut stream)?;
        if reply["evt"] != "READY" || reply["cmd"] != "DISPATCH" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Discord handshake rejected",
            ));
        }
        Ok(stream)
    }

    impl Default for DiscordRpc {
        fn default() -> Self {
            Self::new()
        }
    }

    fn write_frame(stream: &mut UnixStream, opcode: u32, payload: &str) -> std::io::Result<()> {
        let bytes = payload.as_bytes();
        let mut header = [0u8; 8];
        header[0..4].copy_from_slice(&opcode.to_le_bytes());
        header[4..8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        stream.write_all(&header)?;
        stream.write_all(bytes)?;
        stream.flush()
    }

    // Drain replies without delaying UI updates on an idle or partial frame.
    // Discord can send CLOSE before the transport itself reaches EOF.
    fn monitor(stream: &mut UnixStream, incoming: &mut Vec<u8>) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        let mut buf = [0; 4096];
        stream.set_nonblocking(true)?;
        let read = stream.read(&mut buf);
        stream.set_nonblocking(false)?;
        match read {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => incoming.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        }
        while incoming.len() >= 8 {
            let opcode = u32::from_le_bytes(incoming[..4].try_into().unwrap());
            let len = u32::from_le_bytes(incoming[4..8].try_into().unwrap()) as usize;
            if opcode == 2 || len > 65536 {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "Discord IPC closed or invalid",
                ));
            }
            if incoming.len() < 8 + len {
                break;
            }
            if opcode == 3 {
                let ping = std::str::from_utf8(&incoming[8..8 + len])
                    .map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
                write_frame(stream, 4, ping)?;
            }
            incoming.drain(..8 + len);
        }
        Ok(())
    }

    fn read_frame(stream: &mut UnixStream) -> std::io::Result<serde_json::Value> {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header)?;
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if header[..4] != 1u32.to_le_bytes() || len > 65536 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid Discord frame",
            ));
        }
        let mut buf = vec![0u8; len];
        stream.read_exact(&mut buf)?;
        Ok(serde_json::from_slice(&buf)?)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn discovery_uses_private_macos_directory_and_skips_redirected_sockets() {
            let dir = private_runtime_dir().unwrap();
            assert_ne!(
                dir.canonicalize().unwrap(),
                Path::new("/tmp").canonicalize().unwrap()
            );
            let test_dir = tempfile::tempdir_in(dir).unwrap();
            let socket = test_dir.path().join("socket");
            let link = test_dir.path().join("link");
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            std::os::unix::fs::symlink(&socket, &link).unwrap();
            assert!(is_local_socket(&socket));
            assert!(!is_local_socket(&link));
        }

        #[test]
        fn application_id_defaults_to_cinlum_unless_overridden() {
            for value in [None, Some(""), Some("not-an-id")] {
                assert_eq!(application_id(value), CINLUM_APP_ID);
            }
            assert_eq!(application_id(Some("123")), "123");
        }

        #[test]
        fn handshake_requires_ready_dispatch() {
            for (event, accepted) in [("READY", true), ("ERROR", false)] {
                let (client, mut peer) = UnixStream::pair().unwrap();
                write_frame(
                    &mut peer,
                    1,
                    &json!({"cmd":"DISPATCH","evt":event}).to_string(),
                )
                .unwrap();
                assert_eq!(handshake(client, "123").is_ok(), accepted);
            }
            let (client, peer) = UnixStream::pair().unwrap();
            drop(peer);
            assert!(handshake(client, "123").is_err());
        }

        #[test]
        fn unavailable_discord_retries_without_another_submission() {
            let (client, mut peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut first = true;
            let mut client = Some(client);
            let start = std::time::Instant::now();
            let rpc = DiscordRpc::with_connector(move || {
                if std::mem::take(&mut first) {
                    None
                } else {
                    client.take()
                }
            });
            rpc.update_presence("Film", None, true, None);
            let frame = read_frame(&mut peer).unwrap();
            assert!(start.elapsed() >= INITIAL_RETRY);
            assert_eq!(frame["args"]["activity"]["details"], "Film");
        }

        #[test]
        fn newer_title_or_clear_replaces_an_unavailable_activity() {
            for clear in [false, true] {
                let (client, mut peer) = UnixStream::pair().unwrap();
                let timeout = Duration::from_secs(2);
                peer.set_read_timeout(Some(timeout)).unwrap();
                let (attempt, attempts) = mpsc::channel();
                let mut first = true;
                let mut client = Some(client);
                let rpc = DiscordRpc::with_connector(move || {
                    attempt.send(()).unwrap();
                    if std::mem::take(&mut first) {
                        None
                    } else {
                        client.take()
                    }
                });
                rpc.update_presence("Old", None, true, None);
                attempts.recv_timeout(timeout).unwrap();
                if clear {
                    rpc.clear_presence();
                    assert!(matches!(
                        attempts.recv_timeout(INITIAL_RETRY * 2),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ));
                }
                rpc.update_presence("New", None, true, None);
                let frame = read_frame(&mut peer).unwrap();
                assert_eq!(frame["args"]["activity"]["details"], "New");
            }
        }

        #[test]
        fn monitor_preserves_fragmented_frames_and_replies_to_ping() {
            let (mut client, mut peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut incoming = Vec::new();
            // A partial header, an idle poll and then a partial payload.
            peer.write_all(&3u32.to_le_bytes()).unwrap();
            monitor(&mut client, &mut incoming).unwrap();
            monitor(&mut client, &mut incoming).unwrap();
            peer.write_all(&2u32.to_le_bytes()).unwrap();
            peer.write_all(b"{").unwrap();
            monitor(&mut client, &mut incoming).unwrap();
            peer.write_all(b"}").unwrap();
            monitor(&mut client, &mut incoming).unwrap();
            let mut pong = [0; 10];
            peer.read_exact(&mut pong).unwrap();
            assert_eq!(pong, [4, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
            assert!(incoming.is_empty());
        }

        #[test]
        fn active_disconnect_replays_only_the_latest_presence() {
            let (first, mut old) = UnixStream::pair().unwrap();
            let (next, mut fresh) = UnixStream::pair().unwrap();
            let timeout = Duration::from_secs(3);
            old.set_read_timeout(Some(timeout)).unwrap();
            fresh.set_read_timeout(Some(timeout)).unwrap();
            let mut sockets = [first, next].into_iter();
            let rpc = DiscordRpc::with_connector(move || sockets.next());
            for title in ["Old", "New"] {
                rpc.update_presence(title, None, true, None);
                assert_eq!(
                    read_frame(&mut old).unwrap()["args"]["activity"]["details"],
                    title
                );
            }
            write_frame(&mut old, 1, r#"{"cmd":"SET_ACTIVITY"}"#).unwrap();
            let disconnected = std::time::Instant::now();
            drop(old);
            assert_eq!(
                read_frame(&mut fresh).unwrap()["args"]["activity"]["details"],
                "New"
            );
            assert!(disconnected.elapsed() >= INITIAL_RETRY);
        }

        #[test]
        fn pause_supersedes_reconnect_and_resume_uses_the_new_remaining_time() {
            let (first, mut old) = UnixStream::pair().unwrap();
            let (next, mut fresh) = UnixStream::pair().unwrap();
            let timeout = Duration::from_secs(3);
            old.set_read_timeout(Some(timeout)).unwrap();
            fresh.set_read_timeout(Some(timeout)).unwrap();
            let (started, waiting) = mpsc::channel();
            let (resume, delay) = mpsc::channel();
            let mut first = Some(first);
            let mut next = Some(next);
            let rpc = DiscordRpc::with_connector(move || {
                if let Some(stream) = first.take() {
                    return Some(stream);
                }
                started.send(()).unwrap();
                delay.recv_timeout(timeout).unwrap();
                next.take()
            });
            rpc.update_presence("Pilot", Some("Series"), true, Some(3600));
            let original = read_frame(&mut old).unwrap();
            assert!(original["args"]["activity"]["timestamps"]["end"].is_number());
            write_frame(&mut old, 2, "{}").unwrap();
            waiting.recv_timeout(timeout).unwrap();
            rpc.update_presence("Pilot", Some("Series"), false, Some(3600));
            resume.send(()).unwrap();
            let paused = read_frame(&mut fresh).unwrap();
            assert_eq!(paused["args"]["activity"]["state"], "Paused · Series");
            assert!(paused["args"]["activity"].get("timestamps").is_none());

            let before = crate::services::library_cache::now_seconds();
            rpc.update_presence("Pilot", Some("Series"), true, Some(90));
            let playing = read_frame(&mut fresh).unwrap();
            let after = crate::services::library_cache::now_seconds();
            assert_eq!(playing["args"]["activity"]["state"], "Series");
            let end = playing["args"]["activity"]["timestamps"]["end"]
                .as_i64()
                .unwrap();
            assert!((before + 90..=after + 90).contains(&end));
            rpc.clear_presence();
            assert!(read_frame(&mut fresh).unwrap()["args"]["activity"].is_null());
        }

        #[test]
        fn active_close_allows_a_new_title_or_clear_to_supersede_reconnect() {
            for clear in [false, true] {
                let (first, mut old) = UnixStream::pair().unwrap();
                let (next, mut fresh) = UnixStream::pair().unwrap();
                let timeout = Duration::from_secs(3);
                old.set_read_timeout(Some(timeout)).unwrap();
                fresh.set_read_timeout(Some(timeout)).unwrap();
                let (started, waiting) = mpsc::channel();
                let (resume, delay) = mpsc::channel();
                let mut first = Some(first);
                let mut next = Some(next);
                let rpc = DiscordRpc::with_connector(move || {
                    if let Some(stream) = first.take() {
                        return Some(stream);
                    }
                    started.send(()).unwrap();
                    delay.recv_timeout(timeout).unwrap();
                    next.take()
                });
                rpc.update_presence("Old", None, true, None);
                assert_eq!(
                    read_frame(&mut old).unwrap()["args"]["activity"]["details"],
                    "Old"
                );
                write_frame(&mut old, 2, "{}").unwrap();
                waiting.recv_timeout(timeout).unwrap();
                if clear {
                    rpc.clear_presence();
                } else {
                    rpc.update_presence("New", None, true, None);
                }
                resume.send(()).unwrap();
                let frame = read_frame(&mut fresh).unwrap();
                if clear {
                    assert!(frame["args"]["activity"].is_null());
                } else {
                    assert_eq!(frame["args"]["activity"]["details"], "New");
                }
            }
        }

        #[test]
        fn retries_current_title_after_a_broken_socket_unless_superseded() {
            for clear in [false, true] {
                let (stale, closed) = UnixStream::pair().unwrap();
                drop(closed);
                let (fresh, mut peer) = UnixStream::pair().unwrap();
                let timeout = std::time::Duration::from_secs(2);
                peer.set_read_timeout(Some(timeout)).unwrap();
                let (started, waiting) = mpsc::channel();
                let (resume, delay) = mpsc::channel();
                let mut stale = Some(stale);
                let mut fresh = Some(fresh);
                let rpc = DiscordRpc::with_connector(move || {
                    if let Some(stream) = stale.take() {
                        return Some(stream);
                    }
                    started.send(()).unwrap();
                    delay.recv_timeout(timeout).unwrap();
                    fresh.take()
                });
                rpc.update_presence("Film", None, true, None);
                waiting.recv_timeout(timeout).unwrap();
                if clear {
                    rpc.clear_presence();
                }
                resume.send(()).unwrap();
                let frame = read_frame(&mut peer).unwrap();
                if clear {
                    assert!(frame["args"]["activity"].is_null());
                } else {
                    assert_eq!(frame["args"]["activity"]["details"], "Film");
                }
            }
        }

        #[test]
        fn clear_supersedes_a_delayed_connection_without_blocking_caller() {
            let (client, mut peer) = UnixStream::pair().unwrap();
            peer.set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let (started, waiting) = mpsc::channel();
            let (resume, delay) = mpsc::channel();
            let mut client = Some(client);
            let rpc = DiscordRpc::with_connector(move || {
                started.send(()).unwrap();
                delay
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
                client.take()
            });
            rpc.update_presence("Film", None, true, None);
            waiting
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            rpc.clear_presence();
            resume.send(()).unwrap();
            let frame = read_frame(&mut peer).unwrap();
            assert_eq!(frame["cmd"], "SET_ACTIVITY");
            assert!(frame["args"]["activity"].is_null());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    #[derive(Default)]
    pub struct DiscordRpc;

    impl DiscordRpc {
        pub fn new() -> Self {
            Self
        }

        pub fn update_presence(
            &self,
            _title: &str,
            _subtitle: Option<&str>,
            _is_playing: bool,
            _remaining_secs: Option<i64>,
        ) {
        }

        pub fn clear_presence(&self) {}
    }
}

pub use imp::DiscordRpc;
