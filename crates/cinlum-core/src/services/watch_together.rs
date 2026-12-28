use crate::error::{CinlumError, Result};
use crate::models::{
    ExternalIds, MediaItem, MediaType, WatchTogetherEvent, WatchTogetherParticipant,
    WatchTogetherRoomState,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, mpsc as blocking};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

const CODE_ALPHABET: &str = "23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const CLIENT_TAG: &str = concat!("Cinlum/", env!("CARGO_PKG_VERSION"));
const PUBLIC_RELAYS_URL: &str = "https://openwatch.party/relays.json";
const MAX_OUTBOUND_MESSAGES: usize = 64;
const MAX_PENDING_EVENTS: usize = 128;
const MAX_OUTSTANDING_PINGS: usize = 16;

/// Validate before replacing the host's current player and again at publication.
/// Jellyfin and Emby store SeriesName in the download subtitle. Plex stores
/// the season there, so it cannot supply a missing series title.
#[uniffi::export]
pub fn room_episode_series(item: &MediaItem) -> Result<String> {
    item.grandparent_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| match item.server_type {
            crate::ServerType::Jellyfin | crate::ServerType::Emby => item
                .subtitle
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty()),
            _ => None,
        })
        .map(str::to_owned)
        .ok_or_else(|| CinlumError::InvalidInput {
            message: "Cannot share this episode without a series title.".into(),
        })
}

#[derive(Debug, Clone)]
pub struct RelayEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub prefixes: String,
}

pub fn default_public_relays() -> Vec<RelayEntry> {
    vec![
        RelayEntry {
            id: "na".into(),
            name: "North America".into(),
            url: "wss://na.relay.openwatch.party/v1/ws".into(),
            prefixes: "2345678".into(),
        },
        RelayEntry {
            id: "eu".into(),
            name: "Europe".into(),
            url: "wss://eu.relay.openwatch.party/v1/ws".into(),
            prefixes: "9ABCDEF".into(),
        },
        RelayEntry {
            id: "asia".into(),
            name: "Asia".into(),
            url: "wss://asia.relay.openwatch.party/v1/ws".into(),
            prefixes: "GHJKMNP".into(),
        },
    ]
}

pub fn normalize_owp_code(input: &str) -> Option<String> {
    let mut out = String::with_capacity(6);
    for ch in input.chars() {
        if matches!(
            ch,
            ' ' | '\t'
                | '\n'
                | '\r'
                | '\u{00A0}'
                | '\u{2007}'
                | '\u{202F}'
                | '-'
                | '\u{2010}'
                | '\u{2011}'
                | '\u{2012}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2212}'
        ) {
            continue;
        }
        let up = ch.to_ascii_uppercase();
        if !CODE_ALPHABET.contains(up) {
            return None;
        }
        out.push(up);
    }
    if out.len() == 6 { Some(out) } else { None }
}

pub fn format_owp_code(code: &str) -> String {
    if let Some(norm) = normalize_owp_code(code) {
        format!("{}-{}", &norm[..3], &norm[3..])
    } else {
        code.to_uppercase()
    }
}

pub fn resolve_custom_relay_ws_url(custom_base: &str) -> Option<RelayEntry> {
    let trimmed = custom_base.trim();
    let mut url = url::Url::parse(trimmed).ok()?;
    let scheme = match url.scheme() {
        "http" | "ws" => "ws",
        "https" | "wss" => "wss",
        _ => return None,
    };
    if !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.set_scheme(scheme).ok()?;
    let path = url.path().trim_end_matches('/');
    let path = if path.ends_with("/v1/ws") {
        path.to_string()
    } else {
        format!("{path}/v1/ws")
    };
    url.set_path(&path);
    let ws_url = url.to_string();
    Some(RelayEntry {
        id: "custom".into(),
        name: url[url::Position::BeforeHost..url::Position::AfterPort].to_owned(),
        url: ws_url,
        prefixes: CODE_ALPHABET.into(),
    })
}

pub(crate) fn validate_room_request(relay: &str, code: Option<&str>) -> Result<()> {
    if !relay.trim().is_empty() && resolve_custom_relay_ws_url(relay).is_none() {
        return Err(CinlumError::InvalidInput {
            message: "Enter a valid Watch Together relay URL.".into(),
        });
    }
    if code.is_some_and(|code| normalize_owp_code(code).is_none()) {
        return Err(CinlumError::InvalidInput {
            message: "Enter a six-character Watch Together room code.".into(),
        });
    }
    Ok(())
}

#[derive(Default)]
struct ClockTracker {
    origin: Option<Instant>,
    sent: HashMap<u64, i64>,
    best_rtt_ms: Option<i64>,
    offset_ms: Option<i64>,
}

// OWP numbers must round-trip through relay clients that use JSON numbers.
const MAX_SAFE_MS: i64 = (1_i64 << 53) - 1;

fn valid_timeline(room: &Value) -> bool {
    ["atMs", "positionMs"].iter().all(|field| {
        room.get(field).is_none_or(|value| {
            value.is_null()
                || value
                    .as_i64()
                    .is_some_and(|ms| (0..=MAX_SAFE_MS).contains(&ms))
        })
    }) && room.get("rate").is_none_or(|value| {
        value.is_null()
            || value
                .as_f64()
                .is_some_and(|rate| (0.5..=2.0).contains(&rate))
    })
}

impl ClockTracker {
    fn now_local_ms(&mut self) -> i64 {
        let orig = *self.origin.get_or_insert_with(Instant::now);
        orig.elapsed().as_millis() as i64
    }

    fn record_ping(&mut self, id: u64) {
        let now = self.now_local_ms();
        if self.sent.len() == MAX_OUTSTANDING_PINGS
            && let Some(oldest) = self.sent.keys().min().copied()
        {
            self.sent.remove(&oldest);
        }
        self.sent.insert(id, now);
    }

    fn record_pong(&mut self, id: u64, server_time_ms: i64) {
        let now = self.now_local_ms();
        if let Some(t0) = self.sent.remove(&id)
            && (0..=MAX_SAFE_MS).contains(&server_time_ms)
        {
            let rtt = (now - t0).max(0);
            let est_offset = server_time_ms.saturating_sub(t0.saturating_add(rtt / 2));
            self.record_sample(rtt, est_offset);
        }
    }

    fn record_sample(&mut self, rtt: i64, offset: i64) {
        // Refresh from a near-best sample without raising the tolerance floor.
        let best = self.best_rtt_ms.map_or(rtt, |old| old.min(rtt));
        self.best_rtt_ms = Some(best);
        if rtt <= best.saturating_add(20) {
            self.offset_ms = Some(offset);
        }
    }

    fn relay_now_ms(&mut self) -> Option<i64> {
        let local = self.now_local_ms();
        self.offset_ms.map(|off| local.saturating_add(off))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PublicationTarget<'a> {
    pub code: &'a str,
    pub relay: &'a str,
    pub peer: &'a str,
    pub epoch: i64,
}

impl PublicationTarget<'_> {
    fn matches(self, room: &WatchTogetherRoomState, epoch: i64) -> bool {
        room.is_connected
            && room.room_code == self.code
            && room.relay_url == self.relay
            && room.self_peer_id == self.peer
            && epoch == self.epoch
    }
}

const JOIN_HISTORY_WARNING: &str = "Connected, but could not save this room to history.";
const TITLE_HISTORY_WARNING: &str = "Could not save this title to room history.";

type SaveRoomHistory = dyn Fn(Option<&str>) -> Result<()> + Send + Sync;

struct HistoryUpdate {
    generation: u64,
    title: Option<String>,
    warning: &'static str,
    save: Arc<SaveRoomHistory>,
}

struct RoomHistory {
    save: Arc<SaveRoomHistory>,
    writer: HistoryWriter,
}

#[derive(Clone)]
struct HistoryWriter {
    signal: blocking::SyncSender<HistorySignal>,
    pending: Arc<Mutex<VecDeque<HistoryUpdate>>>,
}

enum HistorySignal {
    Changed,
    Flush(blocking::Sender<()>),
}

impl RoomHistory {
    // Stage under the room lock in confirmation order. The writer owns the
    // pending data independently of leave, reconnect and profile changes.
    fn stage(&self, generation: u64, title: Option<String>, warning: &'static str) {
        let mut pending = self.writer.pending.lock().unwrap();
        if pending
            .back()
            .is_some_and(|last| last.generation == generation)
        {
            pending.pop_back();
        }
        pending.push_back(HistoryUpdate {
            generation,
            title,
            warning,
            save: self.save.clone(),
        });
    }
}

fn wake_history(
    writer: &HistoryWriter,
    internals: &Mutex<SessionInternals>,
    events: &Mutex<VecDeque<WatchTogetherEvent>>,
) {
    // A full channel already has a wake-up or flush waiting to drain the queue.
    if let Err(blocking::TrySendError::Disconnected(_)) =
        writer.signal.try_send(HistorySignal::Changed)
    {
        let state = internals.lock().unwrap();
        let updates = std::mem::take(&mut *writer.pending.lock().unwrap());
        if let Some(update) = updates.back().filter(|u| u.generation == state.generation) {
            push_event(
                &mut events.lock().unwrap(),
                notice("warning", update.warning),
            );
        }
    }
}

struct SessionInternals {
    history: Option<RoomHistory>,
    generation: u64,
    state: Option<WatchTogetherRoomState>,
    epoch: i64,
    rev: i64,
    at_ms: i64,
    base_position_ms: i64,
    clock: ClockTracker,
    player_state: String,
    status_pending: bool,
    match_state: &'static str,
    local_offset_ms: i64,
}

impl Default for SessionInternals {
    fn default() -> Self {
        Self {
            history: None,
            generation: 0,
            state: None,
            epoch: 0,
            rev: 0,
            at_ms: 0,
            base_position_ms: 0,
            clock: ClockTracker::default(),
            player_state: "idle".into(),
            status_pending: false,
            match_state: "unavailable",
            local_offset_ms: 0,
        }
    }
}

impl SessionInternals {
    // The fields above already hold the latest status. A full queue needs
    // just one retry flag, reset with the room or on a new media epoch.
    fn enqueue_status(&mut self, outbound: Option<&mpsc::Sender<String>>) -> bool {
        self.status_pending = false;
        let Some(outbound) = outbound else {
            return false;
        };
        let permit = match outbound.try_reserve() {
            Ok(permit) => permit,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.status_pending = self.state.as_ref().is_some_and(|room| room.is_connected);
                return false;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
        };
        let mut msg = json!({
            "type": "status",
            "epoch": self.epoch,
            "player": self.player_state,
            "offsetMs": self.local_offset_ms,
            "match": {"state": self.match_state},
        });
        if let Some(rtt) = self.clock.best_rtt_ms {
            msg["rttMs"] = json!(rtt);
        }
        permit.send(msg.to_string());
        true
    }
}

pub struct WatchTogetherService {
    history_writer: OnceLock<HistoryWriter>,
    internals: Arc<Mutex<SessionInternals>>,
    events: Arc<Mutex<VecDeque<WatchTogetherEvent>>>,
    session: Mutex<Option<RoomSession>>,
    relays_cache: Arc<Mutex<Vec<RelayEntry>>>,
}

enum HandshakeReply {
    Joined,
    Full(String),
}

// Retire an in-flight handshake even if its caller times out or is cancelled
// concurrently with a joined frame. A later generation owns its own socket.
struct PendingJoin<'a> {
    service: &'a WatchTogetherService,
    generation: u64,
    completed: bool,
}
impl PendingJoin<'_> {
    fn finish(mut self, result: Result<()>) -> Result<WatchTogetherRoomState> {
        let mut state = self.service.internals.lock().unwrap();
        if state.generation != self.generation {
            return Err(CinlumError::Auth {
                message: "The room request was cancelled.".into(),
            });
        }
        result?;
        let room = projected_state(&mut state)
            .filter(|room| room.is_connected)
            .ok_or_else(|| CinlumError::Network {
                message: "Connection closed while joining the room.".into(),
            })?;
        self.completed = true;
        Ok(room)
    }
}

impl Drop for PendingJoin<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut session = self.service.session.lock().unwrap();
        let mut state = self.service.internals.lock().unwrap();
        if state.generation == self.generation {
            *state = SessionInternals {
                generation: self.generation.wrapping_add(1),
                ..Default::default()
            };
            self.service.events.lock().unwrap().clear();
            session.take();
        }
    }
}

fn handshake_timeout() -> CinlumError {
    CinlumError::Network {
        message: "Relay did not answer handshake in time".into(),
    }
}

struct RoomSession {
    generation: u64,
    outbound: mpsc::Sender<String>,
    shutdown: Option<oneshot::Sender<String>>,
    task: Option<JoinHandle<()>>,
    runtime: tokio::runtime::Handle,
}

impl RoomSession {
    fn close(mut self, action: &str) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(action.to_owned());
        }
        // Give the final protocol message a short chance to reach the relay.
        // Dropping the service itself aborts immediately through Drop instead.
        let mut task = self.task.take().unwrap();
        self.runtime.spawn(async move {
            if tokio::time::timeout(Duration::from_secs(1), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        });
    }
}

impl Drop for RoomSession {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl Default for WatchTogetherService {
    fn default() -> Self {
        Self::new()
    }
}

impl WatchTogetherService {
    pub fn new() -> Self {
        Self {
            history_writer: OnceLock::new(),
            internals: Arc::new(Mutex::new(SessionInternals::default())),
            events: Arc::new(Mutex::new(VecDeque::new())),
            session: Mutex::new(None),
            relays_cache: Arc::new(Mutex::new(default_public_relays())),
        }
    }

    async fn get_relays(&self, custom_relay_url: &str) -> Vec<RelayEntry> {
        if let Some(custom) = resolve_custom_relay_ws_url(custom_relay_url) {
            return vec![custom];
        }
        if !custom_relay_url.trim().is_empty() {
            return vec![];
        }
        // Try refreshing public relays quickly (best-effort, 2s timeout)
        if let Ok(Ok(v)) = tokio::time::timeout(Duration::from_secs(2), async {
            reqwest::get(PUBLIC_RELAYS_URL)
                .await?
                .error_for_status()?
                .json::<Value>()
                .await
        })
        .await
            && let Some(arr) = v["relays"].as_array()
        {
            let parsed: Vec<RelayEntry> = arr
                .iter()
                .filter_map(|item| {
                    Some(RelayEntry {
                        id: item["id"].as_str()?.to_string(),
                        name: item["name"].as_str()?.to_string(),
                        url: item["url"].as_str()?.to_string(),
                        prefixes: item["prefixes"].as_str()?.to_string(),
                    })
                })
                .collect();
            if !parsed.is_empty() {
                *self.relays_cache.lock().unwrap() = parsed.clone();
                return parsed;
            }
        }
        self.relays_cache.lock().unwrap().clone()
    }

    pub async fn create_room(
        &self,
        custom_relay_url: String,
        display_name: String,
        shared_control: bool,
    ) -> Result<WatchTogetherRoomState> {
        validate_room_request(&custom_relay_url, None)?;
        let generation = self.begin_room();
        self.create_room_for_generation(custom_relay_url, display_name, shared_control, generation)
            .await
    }

    pub(crate) fn is_current_generation(&self, generation: u64) -> bool {
        self.internals.lock().unwrap().generation == generation
    }

    // One blocking consumer across room generations. It holds no room or
    // event lock while saving and cannot keep the service alive on shutdown.
    fn start_history_writer(&self) -> HistoryWriter {
        let (signal, receiver) = blocking::sync_channel(1);
        let writer = HistoryWriter {
            signal,
            pending: Arc::default(),
        };
        let queue = writer.pending.clone();
        let internals = Arc::downgrade(&self.internals);
        let events = Arc::downgrade(&self.events);
        let started = std::thread::Builder::new()
            .name("room-history".into())
            .spawn(move || {
                while let Ok(signal) = receiver.recv() {
                    // A flush covers every confirmation staged before its signal.
                    // Never hold the queue or the room lock while writing SQLite.
                    let batch = std::mem::take(&mut *queue.lock().unwrap());
                    for update in batch {
                        if (update.save)(update.title.as_deref()).is_err()
                            && let (Some(room), Some(events)) =
                                (internals.upgrade(), events.upgrade())
                        {
                            let state = room.lock().unwrap();
                            if state.generation == update.generation {
                                push_event(
                                    &mut events.lock().unwrap(),
                                    notice("warning", update.warning),
                                );
                            }
                        }
                    }
                    if let HistorySignal::Flush(done) = signal {
                        let _ = done.send(());
                    }
                }
            });
        if let Err(error) = started {
            // The disconnected sender also routes the usual warning to the UI.
            tracing::warn!(%error, "Could not start room history writer");
        }
        writer
    }

    // Synchronous history readers and removals must also observe a snapshot
    // whose title is staged but whose wake-up hasn't been sent yet.
    pub(crate) fn flush_history(&self) {
        if let Some(writer) = self.history_writer.get() {
            let (done, wait) = blocking::channel();
            if writer.signal.send(HistorySignal::Flush(done)).is_ok() {
                let _ = wait.recv();
            }
        }
    }

    // The relay can already have advanced since the handshake completed.
    pub(crate) fn track_history(
        &self,
        generation: u64,
        joined_title: Option<&str>,
        save: Box<SaveRoomHistory>,
    ) -> bool {
        let writer = self
            .history_writer
            .get_or_init(|| self.start_history_writer());
        let mut state = self.internals.lock().unwrap();
        if state.generation != generation {
            return false;
        }
        let title = state
            .state
            .as_ref()
            .map_or(joined_title, |room| room.current_title.as_deref())
            .map(str::to_owned);
        let history = RoomHistory {
            save: save.into(),
            writer: writer.clone(),
        };
        history.stage(generation, title, JOIN_HISTORY_WARNING);
        state.history = Some(history);
        drop(state);
        wake_history(writer, &self.internals, &self.events);
        true
    }

    pub(crate) fn begin_room(&self) -> u64 {
        self.close_room("leave")
    }

    pub(crate) async fn create_room_for_generation(
        &self,
        custom_relay_url: String,
        display_name: String,
        shared_control: bool,
        generation: u64,
    ) -> Result<WatchTogetherRoomState> {
        let relays = self.get_relays(&custom_relay_url).await;
        if relays.is_empty() {
            return Err(CinlumError::Network {
                message: "No Open Watch Party relays available".into(),
            });
        }

        let name = sanitize_display_name(&display_name);

        let handshake = json!({
            "type": "create",
            "name": name,
            "client": CLIENT_TAG,
        });

        self.connect_and_handshake(relays, handshake, generation)
            .await?;
        self.finish_creation(generation, shared_control)
    }

    fn finish_creation(
        &self,
        generation: u64,
        shared_control: bool,
    ) -> Result<WatchTogetherRoomState> {
        let session = self.session.lock().unwrap();
        let mut internals = self.internals.lock().unwrap();
        if internals.generation != generation {
            return Err(CinlumError::Auth {
                message: "The room request was cancelled.".into(),
            });
        }
        let room = projected_state(&mut internals)
            .filter(|room| room.is_connected)
            .ok_or_else(|| CinlumError::Network {
                message: "Connection closed while creating the room.".into(),
            })?;
        if shared_control
            && let Some(session) = session.as_ref()
            && session
                .outbound
                .try_send(json!({"type": "setControl", "mode": "everyone"}).to_string())
                .is_err()
        {
            self.notify("error", "Could not enable shared control. Please retry.");
        }
        Ok(room)
    }

    pub async fn join_room(
        &self,
        custom_relay_url: String,
        room_code: String,
        display_name: String,
        create_if_missing: bool,
    ) -> Result<WatchTogetherRoomState> {
        validate_room_request(&custom_relay_url, Some(&room_code))?;
        let generation = self.begin_room();
        self.join_room_for_generation(
            custom_relay_url,
            room_code,
            display_name,
            create_if_missing,
            generation,
        )
        .await
    }

    pub(crate) async fn join_room_for_generation(
        &self,
        custom_relay_url: String,
        room_code: String,
        display_name: String,
        create_if_missing: bool,
        generation: u64,
    ) -> Result<WatchTogetherRoomState> {
        let normalized = normalize_owp_code(&room_code).ok_or_else(|| CinlumError::InvalidInput {
            message: "Room code must be 6 characters from the Open Watch Party alphabet (e.g. K7M-Q2X)".into(),
        })?;

        let relays = self.get_relays(&custom_relay_url).await;
        let first_char = normalized.chars().next().unwrap();
        let relay = relays
            .into_iter()
            .find(|r| r.prefixes.contains(first_char))
            .ok_or_else(|| CinlumError::NotFound {
                message: format!("No relay owns room code {}", format_owp_code(&normalized)),
            })?;

        let name = sanitize_display_name(&display_name);
        let mut handshake = json!({
            "type": "join",
            "code": normalized,
            "name": name,
            "client": CLIENT_TAG,
        });
        if create_if_missing {
            handshake["create"] = json!(true);
        }

        self.connect_and_handshake(vec![relay], handshake, generation)
            .await
    }

    async fn connect_and_handshake(
        &self,
        mut relays: Vec<RelayEntry>,
        handshake_msg: Value,
        generation: u64,
    ) -> Result<WatchTogetherRoomState> {
        // One cancellation guard owns the entire request, including retries.
        // Join and custom relay requests have exactly one candidate.
        let pending = PendingJoin {
            service: self,
            generation,
            completed: false,
        };
        loop {
            let (winner, socket) = race_fastest_relay(&relays).await?;
            relays.retain(|candidate| candidate.url != winner.url);
            match self
                .attempt_handshake(winner, socket, &handshake_msg, generation)
                .await?
            {
                HandshakeReply::Joined => return pending.finish(Ok(())),
                HandshakeReply::Full(message) => {
                    if relays.is_empty() || handshake_msg["type"] != "create" {
                        return Err(CinlumError::Protocol { message });
                    }
                    let mut session = self.session.lock().unwrap();
                    if !self.is_current_generation(generation) {
                        return Err(CinlumError::Auth {
                            message: "The room request was cancelled.".into(),
                        });
                    }
                    session.take();
                }
            }
        }
    }

    async fn attempt_handshake(
        &self,
        relay: RelayEntry,
        ws_stream: RelaySocket,
        handshake_msg: &Value,
        generation: u64,
    ) -> Result<HandshakeReply> {
        // join_room_for_generation already normalizes the outgoing code.
        // A create request has no code until the relay assigns one.
        let expected_code = handshake_msg["code"].as_str().map(str::to_owned);
        let (mut write, mut read) = ws_stream.split();
        let (tx, mut rx) = mpsc::channel::<String>(MAX_OUTBOUND_MESSAGES);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<String>();
        let (joined_tx, joined_rx) = oneshot::channel::<Result<HandshakeReply>>();

        // The socket task and caller can wake in either order. Both must report
        // the same timeout, while an actual socket close remains distinguishable.
        let handshake_deadline = tokio::time::Instant::now() + Duration::from_secs(10);

        // Initial clock sync ping + handshake (OWP SDK §5, §7)
        {
            let mut session = self.session.lock().unwrap();
            {
                let mut lock = self.internals.lock().unwrap();
                if lock.generation != generation {
                    return Err(CinlumError::Network {
                        message: "Room connection cancelled".into(),
                    });
                }
                *lock = SessionInternals::default();
                lock.generation = generation;
                lock.clock.record_ping(1);
            }
            let _ = tx.try_send(json!({"type": "ping", "id": 1}).to_string());
            let _ = tx.try_send(handshake_msg.to_string());

            let mut joined_tx_opt = Some(joined_tx);

            let internals_ref = self.internals.clone();
            let events_ref = self.events.clone();
            let relay_clone = relay.clone();
            let retry_tx = tx.downgrade();

            // One owner for reads, writes and pings: dropping the sender closes the
            // socket task instead of a separate ping sender keeping it alive forever.
            let task = tokio::spawn(async move {
                let mut announced_close = false;
                let mut ping_id: u64 = 2;
                let mut next_ping = tokio::time::Instant::now() + Duration::from_millis(500);
                loop {
                    if joined_tx_opt.as_ref().is_some_and(|done| done.is_closed()) {
                        break;
                    }
                    tokio::select! {
                        biased;
                        shutdown = &mut shutdown_rx => {
                            if let Ok(action) = shutdown {
                                let message = json!({"type": action}).to_string();
                                let _ = tokio::time::timeout(Duration::from_secs(1), write.send(Message::Text(message.into()))).await;
                            }
                            break;
                        }
                        msg = rx.recv() => {
                            let Some(msg) = msg else { break };
                            // Receiving frees a slot. Retry at the back of the queue
                            // without keeping the session alive or reordering commands.
                            {
                                let mut state = internals_ref.lock().unwrap();
                                if state.generation == generation && state.status_pending {
                                    state.enqueue_status(retry_tx.upgrade().as_ref());
                                }
                            }
                            if !matches!(tokio::time::timeout(Duration::from_secs(1), write.send(Message::Text(msg.into()))).await, Ok(Ok(()))) {
                                break;
                            }
                        }
                        _ = tokio::time::sleep_until(next_ping) => {
                            {
                                let mut lock = internals_ref.lock().unwrap();
                                if lock.generation != generation { continue; }
                                lock.clock.record_ping(ping_id);
                            }
                            let ping = json!({"type": "ping", "id": ping_id}).to_string();
                            if !matches!(tokio::time::timeout(Duration::from_secs(1), write.send(Message::Text(ping.into()))).await, Ok(Ok(()))) {
                                break;
                            }
                            ping_id += 1;
                            next_ping = tokio::time::Instant::now() + if ping_id == 3 {
                                Duration::from_millis(500)
                            } else {
                                Duration::from_secs(5)
                            };
                        }
                        _ = tokio::time::sleep_until(handshake_deadline), if joined_tx_opt.is_some() => {
                            if let Some(done) = joined_tx_opt.take() {
                                let _ = done.send(Err(handshake_timeout()));
                            }
                            break;
                        }
                        frame = read.next() => {
                            let Some(frame) = frame else { break };
                            match frame {
                                Ok(Message::Text(text)) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                        let msg_type = v["type"].as_str().unwrap_or("");
                                        match msg_type {
                                            "pong" => {
                                                if let (Some(id), Some(st)) = (v["id"].as_u64(), v["serverTime"].as_i64()) {
                                                    let mut lock = internals_ref.lock().unwrap();
                                                    if lock.generation != generation { continue; }
                                                    lock.clock.record_pong(id, st);
                                                    let rtt = lock.clock.best_rtt_ms;
                                                    if let Some(s) = lock.state.as_mut() {
                                                        s.rtt_ms = rtt;
                                                    }
                                                }
                                            }
                                            "joined" => {
                                                let Some(done) = joined_tx_opt.take() else { continue };
                                                let reply = apply_joined_snapshot(
                                                    &internals_ref, &relay_clone, &v, generation, expected_code.as_deref(),
                                                ).map(|_| HandshakeReply::Joined);
                                                let failed = reply.is_err();
                                                if done.send(reply).is_err() || failed { break; }
                                            }
                                            "room" => {
                                                apply_room_snapshot(&internals_ref, &events_ref, &v, generation);
                                            }
                                            "error" => {
                                                let code = v["code"].as_str().unwrap_or("error");
                                                let msg = v["message"].as_str().unwrap_or(code).to_string();
                                                if let Some(done) = joined_tx_opt.take() {
                                                    let message = format!("{code}: {msg}");
                                                    let reply = if code == "relay_full" {
                                                        Ok(HandshakeReply::Full(message))
                                                    } else {
                                                        Err(CinlumError::Protocol { message })
                                                    };
                                                    // This socket can never own room state after the
                                                    // caller starts a second attempt in this generation.
                                                    let _ = done.send(reply);
                                                    return;
                                                } else {
                                                    let lock = internals_ref.lock().unwrap();
                                                    if lock.generation != generation { continue; }
                                                    push_event(&mut events_ref.lock().unwrap(), WatchTogetherEvent {
                                                        kind: "error".into(),
                                                        peer_name: None,
                                                        position_ms: None,
                                                        is_playing: None,
                                                        rate: None,
                                                        title: None,
                                                        message: Some(format!("{}: {}", code, msg)),
                                                    });
                                                }
                                            }
                                            "closed" => {
                                                announced_close = true;
                                                let reason = v["reason"].as_str().unwrap_or("ended");
                                                let lock = internals_ref.lock().unwrap();
                                                if lock.generation != generation { continue; }
                                                push_event(&mut events_ref.lock().unwrap(), WatchTogetherEvent {
                                                    kind: "closed".into(),
                                                    peer_name: None,
                                                    position_ms: None,
                                                    is_playing: Some(false),
                                                    rate: None,
                                                    title: None,
                                                    message: Some(format!("Room closed ({})", reason)),
                                                });
                                                break;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                Ok(Message::Close(_)) | Err(_) => break,
                                _ => {}
                            }
                        }
                        else => break,
                    }
                }
                if let Some(done) = joined_tx_opt.take() {
                    let _ = done.send(Err(CinlumError::Network {
                        message: "Connection closed before joining room".into(),
                    }));
                }
                let mut lock = internals_ref.lock().unwrap();
                if lock.generation == generation {
                    lock.clock.sent.clear();
                    lock.status_pending = false;
                    if let Some(s) = lock.state.as_mut() {
                        s.is_connected = false;
                        s.is_playing = false;
                        if !announced_close {
                            push_event(
                                &mut events_ref.lock().unwrap(),
                                notice("closed", "Lost connection to the Watch Together relay."),
                            );
                        }
                    }
                }
            });
            *session = Some(RoomSession {
                generation,
                outbound: tx,
                shutdown: Some(shutdown_tx),
                task: Some(task),
                runtime: tokio::runtime::Handle::current(),
            });
        }

        tokio::time::timeout_at(handshake_deadline, joined_rx)
            .await
            .map_err(|_| handshake_timeout())?
            .map_err(|_| CinlumError::Network {
                message: "Handshake cancelled".into(),
            })?
    }

    pub(crate) fn notify(&self, kind: &str, message: &str) {
        push_event(&mut self.events.lock().unwrap(), notice(kind, message));
    }

    fn send_json(&self, val: Value) -> bool {
        let session = self.session.lock().unwrap();
        self.enqueue(session.as_ref(), val)
    }

    fn enqueue(&self, session: Option<&RoomSession>, val: Value) -> bool {
        let result = session.map(|session| session.outbound.try_send(val.to_string()));
        let message = match result {
            Some(Ok(())) => return true,
            Some(Err(mpsc::error::TrySendError::Full(_))) => {
                "Room command queue is full. Please retry."
            }
            _ => "The room is disconnected. Rejoin to send commands.",
        };
        self.notify("error", message);
        false
    }

    pub fn set_media(
        &self,
        item: &MediaItem,
        version_id: Option<&str>,
        position_ms: i64,
    ) -> Option<(String, String)> {
        self.publish_media(item, version_id, position_ms, None)
            .unwrap_or_else(|error| {
                self.notify("error", &error.to_string());
                None
            })
    }

    pub(crate) fn publish_media(
        &self,
        item: &MediaItem,
        version_id: Option<&str>,
        position_ms: i64,
        expected: Option<PublicationTarget<'_>>,
    ) -> Result<Option<(String, String)>> {
        let kind = match item.media_type {
            MediaType::Movie => "movie",
            MediaType::Episode => "episode",
            _ => "video",
        };
        let mut ids = serde_json::Map::new();
        if kind != "video" {
            if let Some(tmdb) = &item.external_ids.tmdb {
                ids.insert("tmdb".into(), json!(ExternalIds::canonical_tmdb(tmdb)));
            }
            if let Some(imdb) = &item.external_ids.imdb {
                ids.insert("imdb".into(), json!(imdb));
            }
            if let Some(tvdb) = &item.external_ids.tvdb {
                ids.insert("tvdb".into(), json!(tvdb));
            }
        }
        let mut cinlum_ext = serde_json::Map::new();
        cinlum_ext.insert("server".into(), json!(item.server_id));
        cinlum_ext.insert("item".into(), json!(item.id));
        if let Some(vid) = version_id
            && !vid.is_empty()
        {
            cinlum_ext.insert("version".into(), json!(vid));
        }

        let mut media = json!({
            "kind": kind,
            "title": item.title,
            "ids": ids,
            "durationMs": item.duration_ms.max(1000),
            "ext": {
                "com.cinlum": cinlum_ext
            }
        });
        if kind != "episode" {
            if let Some(y) = item.year {
                media["year"] = json!(y);
            }
        } else {
            let series = room_episode_series(item)?;
            media["series"] = json!({ "title": series, "ids": {} });
            if let Some(s) = item.parent_index_number {
                media["season"] = json!(s);
            }
            if let Some(e) = item.index_number {
                media["episode"] = json!(e);
            }
        }

        let session = self.session.lock().unwrap();
        let state = self.internals.lock().unwrap();
        let current = session
            .as_ref()
            .filter(|s| s.generation == state.generation);
        let disconnected = || CinlumError::Network {
            message: "The room is disconnected. Rejoin to send commands.".into(),
        };
        let room = state
            .state
            .as_ref()
            .filter(|room| room.is_connected)
            .ok_or_else(disconnected)?;
        if let Some(target) = &expected
            && (!room.is_host || !target.matches(room, state.epoch))
        {
            return Err(CinlumError::InvalidInput {
                message: "Room or title changed before sharing.".into(),
            });
        }
        let command = json!({
            "type": "setMedia",
            "media": media,
            "positionMs": position_ms.saturating_sub(state.local_offset_ms).max(0),
        });
        match current
            .ok_or_else(disconnected)?
            .outbound
            .try_send(command.to_string())
        {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                if expected.is_none() {
                    self.notify("error", "Room command queue is full. Please retry.");
                }
                return Ok(None);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return Err(disconnected()),
        }
        // The relay can still decline this command. Only the player can
        // confirm a match once a snapshot announces the new media epoch.
        Ok(Some((room.room_code.clone(), room.relay_url.clone())))
    }

    pub fn clear_media(&self) {
        self.send_json(json!({ "type": "clearMedia" }));
    }

    pub fn report_player_status(&self, player_state: &str, match_state: Option<&str>) {
        self.report_status_if_current(None, player_state, match_state);
    }

    pub(crate) fn report_status_if_current(
        &self,
        expected: Option<PublicationTarget<'_>>,
        player_state: &str,
        match_state: Option<&str>,
    ) -> bool {
        // Keep the handshake/close lock order through the nonblocking send. A room
        // change cannot swap either the outbound channel or its timing state.
        let session = self.session.lock().unwrap();
        let mut state = self.internals.lock().unwrap();
        let current = session
            .as_ref()
            .filter(|s| s.generation == state.generation);
        if let Some(target) = expected
            && (current.is_none()
                || !state
                    .state
                    .as_ref()
                    .is_some_and(|room| target.matches(room, state.epoch)))
        {
            return false;
        }
        state.player_state = player_state.to_owned();
        // Older callers used "unmatched", which is not a v1 match state.
        state.match_state = match match_state {
            Some("matched") => "matched",
            Some("mismatched") => "mismatched",
            _ => "unavailable",
        };
        state.enqueue_status(current.map(|s| &s.outbound))
    }

    pub fn send_play(&self) {
        self.send_json(json!({ "type": "play" }));
    }

    pub fn send_pause(&self, position_ms: i64) {
        self.send_at_position("pause", position_ms);
    }

    pub fn send_seek(&self, position_ms: i64) {
        self.send_at_position("seek", position_ms);
    }

    pub fn send_rate(&self, rate: f64) {
        let clamped = rate.clamp(0.5, 2.0);
        self.send_json(json!({ "type": "rate", "rate": clamped }));
    }

    pub fn set_offset(&self, offset_ms: i64) {
        let clamped = offset_ms.clamp(-604_800_000, 604_800_000);
        let session = self.session.lock().unwrap();
        let mut state = self.internals.lock().unwrap();
        state.local_offset_ms = clamped;
        if let Some(s) = state.state.as_mut() {
            s.local_offset_ms = clamped;
        }
        let current = session
            .as_ref()
            .filter(|s| s.generation == state.generation);
        state.enqueue_status(current.map(|s| &s.outbound));
    }

    pub fn set_shared_control(&self, everyone: bool) {
        self.send_json(json!({
            "type": "setControl",
            "mode": if everyone { "everyone" } else { "host" }
        }));
    }

    pub fn toggle_room_lock(&self, locked: bool) {
        self.send_json(json!({ "type": "lock", "locked": locked }));
    }

    pub fn transfer_host(&self, target_peer_id: &str) {
        self.send_json(json!({ "type": "transferHost", "peerId": target_peer_id }));
    }

    pub fn kick_participant(&self, target_peer_id: &str) {
        self.send_json(json!({ "type": "kick", "peerId": target_peer_id }));
    }

    pub fn end_room(&self) {
        self.close_room("end");
    }

    pub fn leave_room(&self) {
        self.close_room("leave");
    }

    fn close_room(&self, action: &str) -> u64 {
        let mut session = self.session.lock().unwrap();
        let mut lock = self.internals.lock().unwrap();
        let generation = lock.generation.wrapping_add(1);
        *lock = SessionInternals::default();
        lock.generation = generation;
        self.events.lock().unwrap().clear();
        if let Some(session) = session.take() {
            session.close(action);
        }
        generation
    }

    fn send_at_position(&self, kind: &str, local_ms: i64) {
        let session = self.session.lock().unwrap();
        let state = self.internals.lock().unwrap();
        let room_ms = local_ms.saturating_sub(state.local_offset_ms).max(0);
        self.enqueue(
            session
                .as_ref()
                .filter(|s| s.generation == state.generation),
            json!({"type":kind,"positionMs":room_ms}),
        );
    }

    pub fn current_state(&self) -> Option<WatchTogetherRoomState> {
        let mut lock = self.internals.lock().unwrap();
        projected_state(&mut lock)
    }

    pub fn drain_events(&self) -> Vec<WatchTogetherEvent> {
        self.events.lock().unwrap().drain(..).collect()
    }
}

fn projected_state(lock: &mut SessionInternals) -> Option<WatchTogetherRoomState> {
    let now = lock.clock.relay_now_ms();
    let mut state = lock.state.clone()?;
    state.is_playing =
        state.is_connected && state.phase == "playing" && now.is_some_and(|n| n >= lock.at_ms);
    if state.is_playing
        && let Some(now) = now
    {
        let elapsed = now.saturating_sub(lock.at_ms);
        let pos = lock
            .base_position_ms
            .saturating_add((elapsed as f64 * state.playback_rate) as i64);
        state.position_ms = if state.current_duration_ms > 0 {
            pos.min(state.current_duration_ms)
        } else {
            pos
        };
    }
    Some(state)
}

fn notice(kind: &str, message: &str) -> WatchTogetherEvent {
    WatchTogetherEvent {
        kind: kind.into(),
        message: Some(message.into()),
        peer_name: None,
        position_ms: None,
        is_playing: None,
        rate: None,
        title: None,
    }
}

fn push_event(events: &mut VecDeque<WatchTogetherEvent>, event: WatchTogetherEvent) {
    if events.len() == MAX_PENDING_EVENTS {
        events.pop_front();
    }
    events.push_back(event);
}

type RelaySocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_relay(relay: &RelayEntry, timeout: Duration) -> Result<(RelayEntry, RelaySocket)> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(256 * 1024))
        .max_frame_size(Some(256 * 1024));
    let (ws_stream, _) = tokio::time::timeout(
        timeout,
        connect_async_with_config(&relay.url, Some(config), false),
    )
    .await
    .map_err(|_| CinlumError::Network {
        message: format!("Timed out connecting to relay {}", relay.name),
    })?
    .map_err(|_| CinlumError::Network {
        message: format!("Relay {} unreachable", relay.name),
    })?;

    Ok((relay.clone(), ws_stream))
}

// Race only the connections. The winner carries its open socket into the
// handshake, so no second connection can fail between selection and create.
async fn race_fastest_relay(relays: &[RelayEntry]) -> Result<(RelayEntry, RelaySocket)> {
    if let [relay] = relays {
        return connect_relay(relay, Duration::from_secs(10)).await;
    }
    let mut connections: futures_util::stream::FuturesUnordered<_> = relays
        .iter()
        .map(|relay| connect_relay(relay, Duration::from_secs(4)))
        .collect();
    while let Some(result) = connections.next().await {
        if result.is_ok() {
            return result;
        }
    }
    Err(CinlumError::Network {
        message: "Could not reach any Open Watch Party relay".into(),
    })
}

fn sanitize_display_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        "Cinlum User".into()
    } else {
        cleaned.chars().take(32).collect()
    }
}

fn apply_joined_snapshot(
    internals_ref: &Arc<Mutex<SessionInternals>>,
    relay: &RelayEntry,
    v: &Value,
    generation: u64,
    expected_code: Option<&str>,
) -> Result<WatchTogetherRoomState> {
    let mut lock = internals_ref.lock().unwrap();
    if lock.generation != generation {
        return Err(CinlumError::Auth {
            message: "The room request was cancelled.".into(),
        });
    }
    let invalid = || CinlumError::Protocol {
        message: "The relay returned an invalid joined snapshot.".into(),
    };
    let code = v["code"]
        .as_str()
        .and_then(normalize_owp_code)
        .ok_or_else(invalid)?;
    if expected_code.is_some_and(|expected| expected != code) {
        return Err(CinlumError::Protocol {
            message: "The relay joined a different room than requested.".into(),
        });
    }
    let peer_id = v["you"]["peerId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(invalid)?;
    let room = &v["room"];
    if !room.is_object() || !valid_timeline(room) {
        return Err(invalid());
    }
    let media = v
        .get("media")
        .filter(|m| m.is_object())
        .unwrap_or(&room["media"]);

    let mut st = build_state_from_room(
        room,
        if media.is_object() { Some(media) } else { None },
        &code,
        peer_id,
        &relay.name,
        &relay.url,
        lock.local_offset_ms,
        lock.clock.best_rtt_ms,
        None,
    );
    st.is_connected = true;
    lock.status_pending = false;
    lock.epoch = room["epoch"].as_i64().unwrap_or(0);
    lock.rev = room["rev"].as_i64().unwrap_or(1);
    lock.at_ms = room["atMs"].as_i64().unwrap_or(0);
    lock.base_position_ms = room["positionMs"].as_i64().unwrap_or(0).max(0);
    lock.state = Some(st);
    projected_state(&mut lock).ok_or_else(invalid)
}

fn apply_room_snapshot(
    internals_ref: &Arc<Mutex<SessionInternals>>,
    events_ref: &Arc<Mutex<VecDeque<WatchTogetherEvent>>>,
    v: &Value,
    generation: u64,
) {
    let mut lock = internals_ref.lock().unwrap();
    if lock.generation != generation {
        return;
    }
    let rev = v["rev"].as_i64().unwrap_or(0);
    if rev <= lock.rev || !valid_timeline(v) {
        return;
    }
    let epoch = v["epoch"].as_i64().unwrap_or(lock.epoch);
    let new_epoch = epoch != lock.epoch;
    lock.rev = rev;
    if new_epoch {
        lock.status_pending = false;
        lock.player_state = "idle".into();
        lock.match_state = "unavailable";
    }
    lock.epoch = epoch;
    lock.at_ms = v["atMs"].as_i64().unwrap_or(0);
    lock.base_position_ms = v["positionMs"].as_i64().unwrap_or(0).max(0);

    let prev = lock.state.clone();
    let (code, self_peer_id, relay_name, relay_url) = match &prev {
        Some(p) => (
            p.room_code.clone(),
            p.self_peer_id.clone(),
            p.relay_name.clone(),
            p.relay_url.clone(),
        ),
        None => return,
    };

    let media_opt = if new_epoch {
        if v["media"].is_object() {
            Some(&v["media"])
        } else {
            None
        }
    } else {
        None
    };

    let next_state = build_state_from_room(
        v,
        media_opt,
        &code,
        &self_peer_id,
        &relay_name,
        &relay_url,
        lock.local_offset_ms,
        lock.clock.best_rtt_ms,
        if new_epoch { None } else { prev.as_ref() },
    );

    lock.state = Some(next_state);
    let Some(next_state) = projected_state(&mut lock) else {
        return;
    };
    let writer = if new_epoch
        && let Some(title) = next_state
            .current_title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        && let Some(history) = &lock.history
    {
        history.stage(generation, Some(title.to_owned()), TITLE_HISTORY_WARNING);
        Some(history.writer.clone())
    } else {
        None
    };
    let mut events = events_ref.lock().unwrap();
    if new_epoch {
        push_event(
            &mut events,
            WatchTogetherEvent {
                kind: "media_changed".into(),
                peer_name: None,
                position_ms: Some(next_state.position_ms),
                is_playing: Some(next_state.is_playing),
                rate: Some(next_state.playback_rate),
                title: next_state.current_title.clone(),
                message: None,
            },
        );
    } else if let Some(action) = v["action"].as_object() {
        let kind = action
            .get("kind")
            .and_then(|k| k.as_str())
            .unwrap_or("sync");
        let by = action.get("by").and_then(|b| b.as_str());
        let by_me = by == Some(self_peer_id.as_str());
        if !by_me {
            let actor_name = by.and_then(|bid| {
                next_state
                    .participants
                    .iter()
                    .find(|p| p.peer_id == bid)
                    .map(|p| p.display_name.clone())
            });
            push_event(
                &mut events,
                WatchTogetherEvent {
                    kind: kind.to_string(),
                    peer_name: actor_name,
                    position_ms: Some(next_state.position_ms),
                    is_playing: Some(next_state.is_playing),
                    rate: Some(next_state.playback_rate),
                    title: next_state.current_title.clone(),
                    message: None,
                },
            );
        }
    }
    drop(events);
    drop(lock);
    if let Some(writer) = writer {
        wake_history(&writer, internals_ref, events_ref);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_state_from_room(
    room: &Value,
    media: Option<&Value>,
    code: &str,
    self_peer_id: &str,
    relay_name: &str,
    relay_url: &str,
    local_offset_ms: i64,
    rtt_ms: Option<i64>,
    keep_media_from: Option<&WatchTogetherRoomState>,
) -> WatchTogetherRoomState {
    let participants: Vec<WatchTogetherParticipant> = room["participants"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|p| {
                    let player_state = p["player"].as_str().unwrap_or("idle").to_string();
                    let match_state = p["match"]["state"].as_str().map(|s| s.to_string());
                    WatchTogetherParticipant {
                        peer_id: p["peerId"].as_str().unwrap_or("").to_string(),
                        display_name: p["name"].as_str().unwrap_or("Guest").to_string(),
                        client: p["client"].as_str().unwrap_or("").to_string(),
                        is_host: p["host"].as_bool().unwrap_or(false),
                        is_connected: p["connected"].as_bool().unwrap_or(true),
                        is_ready: player_state == "ready",
                        player_state,
                        match_state,
                        offset_ms: p["offsetMs"].as_i64().unwrap_or(0),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let is_host = participants
        .iter()
        .find(|p| p.peer_id == self_peer_id)
        .map(|p| p.is_host)
        .unwrap_or(false);
    let shared_control = room["control"].as_str() == Some("everyone");
    let phase = room["phase"].as_str().unwrap_or("idle").to_string();

    let (
        current_title,
        current_year,
        current_duration_ms,
        current_external_ids,
        cinlum_server_id,
        cinlum_item_id,
        current_kind,
        current_series_title,
        current_season,
        current_episode,
        cinlum_version_id,
    ) = if let Some(m) = media {
        let ids = &m["ids"];
        let ext_ids = ExternalIds {
            tmdb: ids["tmdb"].as_str().map(ExternalIds::canonical_tmdb),
            tvdb: ids["tvdb"].as_str().map(|s| s.to_string()),
            imdb: ids["imdb"].as_str().map(|s| s.to_string()),
            plex_guid: None,
        };
        let cinlum_ext = &m["ext"]["com.cinlum"];
        (
            m["title"].as_str().map(|s| s.to_string()),
            m["year"].as_i64().map(|y| y as i32),
            m["durationMs"].as_i64().unwrap_or(0),
            Some(ext_ids),
            cinlum_ext["server"].as_str().map(|s| s.to_string()),
            cinlum_ext["item"].as_str().map(|s| s.to_string()),
            m["kind"].as_str().map(str::to_owned),
            m["series"]["title"].as_str().map(str::to_owned),
            m["season"].as_i64().and_then(|n| i32::try_from(n).ok()),
            m["episode"].as_i64().and_then(|n| i32::try_from(n).ok()),
            cinlum_ext["version"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
        )
    } else if let Some(prev) = keep_media_from {
        (
            prev.current_title.clone(),
            prev.current_year,
            prev.current_duration_ms,
            prev.current_external_ids.clone(),
            prev.cinlum_server_id.clone(),
            prev.cinlum_item_id.clone(),
            prev.current_kind.clone(),
            prev.current_series_title.clone(),
            prev.current_season,
            prev.current_episode,
            prev.cinlum_version_id.clone(),
        )
    } else {
        (
            None, None, 0, None, None, None, None, None, None, None, None,
        )
    };

    WatchTogetherRoomState {
        media_epoch: room["epoch"]
            .as_i64()
            .or_else(|| keep_media_from.map(|s| s.media_epoch))
            .unwrap_or(0),
        current_kind,
        current_series_title,
        current_season,
        current_episode,
        cinlum_version_id,
        room_code: code.to_string(),
        formatted_code: format_owp_code(code),
        relay_name: relay_name.to_string(),
        relay_url: relay_url.to_string(),
        self_peer_id: self_peer_id.to_string(),
        is_connected: true,
        is_host,
        can_control: is_host || shared_control,
        shared_control,
        is_locked: room["locked"].as_bool().unwrap_or(false),
        is_playing: phase == "playing",
        phase,
        playback_rate: room["rate"].as_f64().unwrap_or(1.0).clamp(0.5, 2.0),
        local_offset_ms,
        rtt_ms,
        participants,
        current_title,
        current_year,
        current_duration_ms,
        current_external_ids,
        cinlum_server_id,
        cinlum_item_id,
        position_ms: room["positionMs"].as_i64().unwrap_or(0).max(0),
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn history_fixture() -> WatchTogetherService {
        let service = WatchTogetherService::new();
        apply_joined_snapshot(
            &service.internals,
            &default_public_relays()[0],
            &json!({"code":"K7MQ2X", "you":{"peerId":"self"},
                "room":{"rev":1,"epoch":1,"media":{"title":"Joined"}}}),
            0,
            None,
        )
        .unwrap();
        service
    }

    fn confirm_title(service: &WatchTogetherService, revision: i64, title: &str) {
        apply_room_snapshot(
            &service.internals,
            &service.events,
            &json!({"rev":revision,"epoch":revision,"media":{"title":title}}),
            0,
        );
    }

    #[test]
    fn history_writer_keeps_snapshots_responsive_and_coalesces_in_revision_order() {
        let service = history_fixture();
        confirm_title(&service, 2, "Already confirmed");
        let (saved, writes) = blocking::channel();
        let (release, wait) = blocking::channel();
        let wait = Mutex::new(wait);
        let caller = std::thread::current().id();
        assert!(service.track_history(
            0,
            Some("Joined"),
            Box::new(move |title| {
                assert_ne!(std::thread::current().id(), caller);
                saved.send(title.unwrap().to_owned()).unwrap();
                if title == Some("Already confirmed") {
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
                Ok(())
            })
        ));
        assert_eq!(
            writes.recv_timeout(Duration::from_secs(2)).unwrap(),
            "Already confirmed"
        );
        assert!(service.internals.try_lock().is_ok());
        for revision in 3..100 {
            confirm_title(&service, revision, "Intermediate");
        }
        confirm_title(&service, 100, "Latest");
        confirm_title(&service, 98, "Stale");
        assert_eq!(
            service.current_state().unwrap().current_title.as_deref(),
            Some("Latest")
        );
        assert!(writes.try_recv().is_err());
        release.send(()).unwrap();
        service.flush_history();
        assert_eq!(writes.try_recv().unwrap(), "Latest");
        assert!(writes.try_recv().is_err());
    }

    #[test]
    fn history_writer_serializes_confirmed_titles_and_suppresses_retired_warnings() {
        let service = history_fixture();
        let (saved, writes) = blocking::channel();
        let (started, ready) = blocking::channel();
        let (release, wait) = blocking::channel();
        let wait = Mutex::new(wait);
        let old_saved = saved.clone();
        assert!(service.track_history(
            0,
            None,
            Box::new(move |title| {
                if title == Some("Blocked") {
                    started.send(()).unwrap();
                    wait.lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
                old_saved.send(title.unwrap().to_owned()).unwrap();
                Err(CinlumError::Storage {
                    message: "fixture".into(),
                })
            })
        ));
        service.flush_history();
        assert_eq!(writes.try_recv().unwrap(), "Joined");
        assert_eq!(
            service.drain_events()[0].message.as_deref(),
            Some(JOIN_HISTORY_WARNING)
        );
        confirm_title(&service, 2, "Failed title");
        service.flush_history();
        assert_eq!(writes.try_recv().unwrap(), "Failed title");
        assert_eq!(
            service.drain_events().last().unwrap().message.as_deref(),
            Some(TITLE_HISTORY_WARNING)
        );
        confirm_title(&service, 3, "Blocked");
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        confirm_title(&service, 4, "Retired");
        let generation = service.begin_room();
        assert!(service.track_history(
            generation,
            Some("New"),
            Box::new(move |title| {
                saved.send(title.unwrap().to_owned()).unwrap();
                Ok(())
            })
        ));
        assert!(!service.track_history(0, Some("Stale"), Box::new(|_| panic!("stale join"))));
        assert!(writes.try_recv().is_err());
        release.send(()).unwrap();
        service.flush_history();
        assert_eq!(writes.try_recv().unwrap(), "Blocked");
        assert_eq!(writes.try_recv().unwrap(), "Retired");
        assert_eq!(writes.try_recv().unwrap(), "New");
        assert!(writes.try_recv().is_err());
        assert!(service.drain_events().is_empty());
    }

    #[test]
    fn leaving_preserves_confirmed_history_before_listing_or_joining_another_room() {
        for rejoin in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let storage = Arc::new(
                crate::storage::Storage::open(directory.path().join("history.db")).unwrap(),
            );
            let service = history_fixture();
            let (started, ready) = blocking::channel();
            let (release, wait) = blocking::channel();
            let wait = Mutex::new(wait);
            let first = storage.clone();
            assert!(service.track_history(
                0,
                None,
                Box::new(move |title| {
                    if title == Some("Joined") {
                        started.send(()).unwrap();
                        wait.lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(3))
                            .unwrap();
                    }
                    first.upsert_recent_watch_room("default", "K7MQ2X", title, "first")
                })
            ));
            ready.recv_timeout(Duration::from_secs(2)).unwrap();
            confirm_title(&service, 2, "Confirmed before leaving");
            service.leave_room();
            if rejoin {
                let second = storage.clone();
                assert!(service.track_history(
                    service.begin_room(),
                    Some("Successor"),
                    Box::new(move |title| {
                        second.upsert_recent_watch_room("default", "ABCD23", title, "next")
                    })
                ));
            }
            release.send(()).unwrap();
            service.flush_history();
            let rows = storage.list_recent_watch_rooms("default").unwrap();
            assert_eq!(rows.len(), if rejoin { 2 } else { 1 });
            assert!(rows.iter().any(|r| r.code == "K7MQ2X"
                && r.last_title.as_deref() == Some("Confirmed before leaving")));
            if rejoin {
                assert!(rows.iter().any(|r| r.code == "ABCD23" && r.last_title.as_deref() == Some("Successor")));
            }
        }
    }

    #[test]
    fn dropping_service_releases_room_state_while_history_finishes_after_profile_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let storage =
            Arc::new(crate::storage::Storage::open(directory.path().join("history.db")).unwrap());
        let profile = storage
            .create_profile("Room".into(), None, None, None)
            .unwrap();
        let service = history_fixture();
        let room = Arc::downgrade(&service.internals);
        let events = Arc::downgrade(&service.events);
        let (started, ready) = blocking::channel();
        let (release, wait) = blocking::channel();
        let wait = Mutex::new(wait);
        let (finished, done) = blocking::channel();
        let writer = storage.clone();
        let id = profile.id.clone();
        assert!(service.track_history(
            0,
            None,
            Box::new(move |title| {
                started.send(()).unwrap();
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
                writer.upsert_recent_watch_room(&id, "K7MQ2X", title, "fixture")?;
                finished.send(()).unwrap();
                Ok(())
            })
        ));
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(service);
        assert!(room.upgrade().is_none());
        assert!(events.upgrade().is_none());
        storage.delete_profile(&profile.id).unwrap();
        release.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            done.recv_timeout(Duration::from_secs(2)),
            Err(blocking::RecvTimeoutError::Disconnected)
        );
        assert!(
            storage
                .list_recent_watch_rooms(&profile.id)
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn invalid_room_or_relay_preserves_existing_session() {
        let (service, server) = connected_fixture().await;
        assert!(
            service
                .join_room(String::new(), "x".into(), "name".into(), false)
                .await
                .is_err()
        );
        assert!(
            service
                .create_room("bad relay".into(), "name".into(), false)
                .await
                .is_err()
        );
        assert!(service.current_state().unwrap().is_connected);
        assert_eq!(
            resolve_custom_relay_ws_url("https://example.org/prefix/v1/ws/")
                .unwrap()
                .url,
            "wss://example.org/prefix/v1/ws"
        );
        server.abort();
        tokio::time::timeout(Duration::from_secs(2), async {
            while service.current_state().unwrap().is_connected {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(service.drain_events()[0].kind, "closed");
    }

    #[test]
    fn joined_requires_valid_room_identity_before_publishing() {
        let service = WatchTogetherService::new();
        let relay = default_public_relays().remove(0);
        for snapshot in [
            json!({"you":{"peerId":"self"},"room":{}}),
            json!({"code":"BAD","you":{"peerId":"self"},"room":{}}),
            json!({"code":"ABCDEF","room":{}}),
            json!({"code":"ABCDEF","you":{"peerId":"  "},"room":{}}),
            json!({"code":"ABCDEF","you":{"peerId":"self"}}),
            json!({"code":"ABCDEF","you":{"peerId":"self"},"room":[]}),
            json!({"code":"ABCDEF","you":{"peerId":"self"},"room":{"positionMs":-1}}),
        ] {
            assert!(matches!(
                apply_joined_snapshot(&service.internals, &relay, &snapshot, 0, None),
                Err(CinlumError::Protocol { .. })
            ));
            assert!(service.current_state().is_none());
        }
        let valid = json!({"code":"abc-def","you":{"peerId":"self"},"room":{}});
        let state =
            apply_joined_snapshot(&service.internals, &relay, &valid, 0, Some("ABCDEF")).unwrap();
        assert_eq!(state.room_code, "ABCDEF");
    }

    #[tokio::test]
    async fn mismatched_join_reply_fails_the_pending_request() {
        let service = WatchTogetherService::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = format!("ws://{}", listener.local_addr().unwrap());
        let fixture = async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for expected in ["ping", "join"] {
                let frame = socket.next().await.unwrap().unwrap();
                let msg: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(msg["type"], expected);
                if expected == "join" {
                    assert_eq!(msg["code"], "K7MQ2X");
                }
            }
            let reply = json!({"type":"joined","code":"ABCDEF","you":{"peerId":"self"},"room":{}});
            socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
            let _ = socket.next().await;
        };
        let request = service.join_room(relay, "k7m-q2x".into(), "Guest".into(), false);
        let (_, result) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(fixture, request)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(CinlumError::Protocol { .. })));
        assert!(service.current_state().is_none());
        assert!(service.session.lock().unwrap().is_none());
    }

    #[test]
    fn cancelled_join_cannot_publish_or_clear_successor() {
        let service = WatchTogetherService::new();
        let relay = default_public_relays().remove(0);
        let pending = PendingJoin {
            service: &service,
            generation: 0,
            completed: false,
        };
        let snapshot =
            json!({"code":"ABCDEF","you":{"peerId":"self"},"room":{"phase":"playing","atMs":1000}});
        let initial =
            apply_joined_snapshot(&service.internals, &relay, &snapshot, 0, None).unwrap();
        assert!(!initial.is_playing);
        drop(pending);
        assert!(service.current_state().is_none());
        assert!(apply_joined_snapshot(&service.internals, &relay, &snapshot, 0, None).is_err());
        apply_joined_snapshot(&service.internals, &relay, &snapshot, 1, None).unwrap();
        let retired = PendingJoin {
            service: &service,
            generation: 0,
            completed: false,
        };
        assert!(retired.finish(Ok(())).is_err());
        assert!(service.current_state().is_some());
    }

    #[test]
    fn finishing_join_projects_the_latest_state_or_fails_after_disconnect() {
        for connected in [true, false] {
            let service = WatchTogetherService::new();
            let pending = PendingJoin {
                service: &service,
                generation: 0,
                completed: false,
            };
            let joined = json!({"code":"ABCDEF","you":{"peerId":"self"},"room":{"rev":1,"phase":"paused","positionMs":150}});
            apply_joined_snapshot(
                &service.internals,
                &default_public_relays()[0],
                &joined,
                0,
                None,
            )
            .unwrap();
            let update = json!({"rev":2,"phase":"paused","positionMs":400});
            apply_room_snapshot(&service.internals, &service.events, &update, 0);
            service
                .internals
                .lock()
                .unwrap()
                .state
                .as_mut()
                .unwrap()
                .is_connected = connected;
            let result = pending.finish(Ok(()));
            if connected {
                assert_eq!(result.unwrap().position_ms, 400);
                assert_eq!(service.finish_creation(0, false).unwrap().position_ms, 400);
                service
                    .internals
                    .lock()
                    .unwrap()
                    .state
                    .as_mut()
                    .unwrap()
                    .is_connected = false;
                assert!(matches!(
                    service.finish_creation(0, true),
                    Err(CinlumError::Network { .. })
                ));
            } else {
                assert!(matches!(result, Err(CinlumError::Network { .. })));
                assert!(service.current_state().is_none());
            }
        }
    }

    #[test]
    fn bounds_timeline_and_reports_disconnected_commands() {
        let service = WatchTogetherService::new();
        service.kick_participant("peer");
        assert_eq!(service.drain_events()[0].kind, "error");
        let relay = default_public_relays().remove(0);
        let joined = json!({"code":"ABCDEF","you":{"peerId":"self"},"room":{"rev":1,"phase":"paused","positionMs":150}});
        apply_joined_snapshot(&service.internals, &relay, &joined, 0, None).unwrap();
        let invalid =
            json!({"rev":2,"phase":"playing","atMs":i64::MIN,"positionMs":i64::MAX,"rate":3.0});
        apply_room_snapshot(&service.internals, &service.events, &invalid, 0);
        assert_eq!(service.current_state().unwrap().position_ms, 150);
        {
            let mut internals = service.internals.lock().unwrap();
            internals.clock.offset_ms = Some(1000);
            internals.clock.record_ping(7);
            internals.clock.record_pong(7, i64::MAX);
            assert_eq!(internals.clock.offset_ms, Some(1000));
        }
        let release = json!({"rev":2,"phase":"playing","atMs":500,"positionMs":150,"rate":1.0});
        apply_room_snapshot(&service.internals, &service.events, &release, 0);
        let state = service.current_state().unwrap();
        assert!(state.is_playing && state.position_ms >= 650);
    }

    #[test]
    fn only_cinlum_extensions_resolve_local_media() {
        for (namespace, recognized) in [("com.cinlum", true), ("org.example", false)] {
            let media = json!({"title": "Fixture", "ids":{"tmdb":"042"}, "kind":"episode","series":{"title":"Show"},"season":1,"episode":2, "ext": {
                namespace: {"server": "saved-server", "item": "saved-item","version":"cut"}
            }});
            let state = build_state_from_room(
                &json!({}),
                Some(&media),
                "ABCDEF",
                "self",
                "Fixture relay",
                "ws://localhost",
                0,
                None,
                None,
            );
            assert_eq!(
                state.current_external_ids.unwrap().tmdb.as_deref(),
                Some("42")
            );
            assert_eq!(state.current_series_title.as_deref(), Some("Show"));
            assert_eq!(
                (state.current_season, state.current_episode),
                (Some(1), Some(2))
            );
            assert_eq!(
                state.cinlum_version_id.as_deref(),
                recognized.then_some("cut")
            );
            assert_eq!(
                state.cinlum_server_id.as_deref(),
                recognized.then_some("saved-server")
            );
            assert_eq!(
                state.cinlum_item_id.as_deref(),
                recognized.then_some("saved-item")
            );
        }
        assert!(CLIENT_TAG.starts_with("Cinlum/"));
    }
    use tokio::net::TcpListener;

    #[test]
    fn relay_label_only_uses_the_authority() {
        let relay =
            resolve_custom_relay_ws_url("https://example.org:8443/path?region=local").unwrap();
        assert_eq!(relay.name, "example.org:8443");
        assert_eq!(relay.url, "wss://example.org:8443/path/v1/ws?region=local");
        assert_eq!(
            resolve_custom_relay_ws_url("ws://[::1]:8080/v1/ws")
                .unwrap()
                .name,
            "[::1]:8080"
        );
    }

    #[tokio::test]
    async fn public_create_uses_the_winning_socket_without_reconnecting() {
        let service = WatchTogetherService::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut candidates = default_public_relays();
        let mut winner = candidates.pop().unwrap();
        winner.url = format!("ws://{}", listener.local_addr().unwrap());
        let mut unavailable = winner.clone();
        let failed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        unavailable.url = format!("ws://{}", failed.local_addr().unwrap());
        let fixture = async move {
            let (stream, _) = listener.accept().await.unwrap();
            drop(listener); // A reconnect cannot succeed.
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            for expected in ["ping", "create"] {
                let frame = socket.next().await.unwrap().unwrap();
                let msg: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                assert_eq!(msg["type"], expected);
            }
            socket
                .send(Message::Text(
                    json!({"type":"joined","code":"K7MQ2X","you":{"peerId":"self"},
                "room":{"epoch":1,"rev":1,"participants":[]}})
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await;
        };
        let request = async {
            let state = service
                .connect_and_handshake(vec![unavailable, winner], json!({"type":"create"}), 0)
                .await
                .unwrap();
            assert!(state.is_connected);
            service.leave_room();
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(fixture, request);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn create_moves_to_a_different_relay_only_on_full() {
        for error in ["relay_full", "other"] {
            let service = WatchTogetherService::new();
            let mut candidates = Vec::new();
            let attempts = Arc::new(Mutex::new(Vec::new()));
            let mut fixtures = tokio::task::JoinSet::new();
            for id in 0..2 {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                candidates.push(RelayEntry {
                    id: id.to_string(),
                    name: id.to_string(),
                    url: format!("ws://{}", listener.local_addr().unwrap()),
                    prefixes: CODE_ALPHABET.into(),
                });
                let attempts = attempts.clone();
                fixtures.spawn(async move {
                    loop {
                        let (stream, _) = listener.accept().await.unwrap();
                        // A losing candidate may close before the WebSocket upgrade.
                        let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                            continue;
                        };
                        while let Some(Ok(frame)) = socket.next().await {
                            let Ok(text) = frame.to_text() else { continue };
                            let Ok(value) = serde_json::from_str::<Value>(text) else {
                                continue;
                            };
                            if value["type"] != "create" {
                                continue;
                            }
                            let first = {
                                let mut seen = attempts.lock().unwrap();
                                seen.push(id);
                                seen.len() == 1
                            };
                            let reply = if first {
                                json!({"type":"error","code":error,"message":"try later"})
                            } else {
                                json!({"type":"joined","code":"K7MQ2X","you":{"peerId":"self"},
                                       "room":{"epoch":1,"rev":1,"participants":[]}})
                            };
                            socket
                                .send(Message::Text(reply.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                });
            }
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                service.connect_and_handshake(candidates, json!({"type":"create"}), 0),
            )
            .await
            .unwrap();
            let attempts = attempts.lock().unwrap();
            if error == "relay_full" {
                assert!(result.unwrap().is_connected);
                assert_eq!(attempts.len(), 2);
                assert_ne!(attempts[0], attempts[1]);
            } else {
                assert!(matches!(result, Err(CinlumError::Protocol { .. })));
                assert_eq!(attempts.len(), 1);
            }
        }
    }

    async fn connected_fixture() -> (WatchTogetherService, JoinHandle<Vec<String>>) {
        connected_fixture_with_status(None).await
    }

    async fn connected_fixture_with_status(
        mut status: Option<oneshot::Sender<Value>>,
    ) -> (WatchTogetherService, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = RelayEntry {
            id: "test".into(),
            name: "test".into(),
            url: format!("ws://{addr}"),
            prefixes: CODE_ALPHABET.into(),
        };
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut messages = Vec::new();
            while let Some(Ok(frame)) = socket.next().await {
                if let Ok(text) = frame.to_text() {
                    let value: Value = serde_json::from_str(text).unwrap();
                    let kind = value["type"].as_str().unwrap_or("").to_owned();
                    if kind == "join" {
                        socket.send(Message::Text(json!({
                            "type": "joined", "code": "K7MQ2X", "you": {"peerId": "self"},
                            "room": {"epoch": 1, "rev": 1, "phase": "paused", "participants": []}
                        }).to_string().into())).await.unwrap();
                    }
                    if kind == "status"
                        && let Some(sender) = status.take()
                    {
                        sender.send(value).unwrap();
                    }
                    messages.push(kind);
                }
            }
            messages
        });
        let service = WatchTogetherService::new();
        service
            .connect_and_handshake(vec![relay], json!({"type":"join","code":"K7MQ2X"}), 0)
            .await
            .unwrap();
        (service, server)
    }

    #[tokio::test]
    async fn media_enqueue_returns_only_the_accepted_room_and_converts_position() {
        let (service, server) = connected_fixture().await;
        let (tx, mut rx) = mpsc::channel(1);
        service.session.lock().unwrap().as_mut().unwrap().outbound = tx;
        let provider = crate::models::ServerConnection {
            plex_linked: false,
            id: "fixture".into(),
            name: "fixture".into(),
            server_type: crate::models::ServerType::Plex,
            base_url: "http://localhost".into(),
            alternate_urls: vec![],
            access_token: String::new(),
            user_id: None,
            machine_id: String::new(),
            is_owned: true,
            is_online: true,
            profile_id: "default".into(),
        };
        let item = crate::clients::plex::parse_plex_item(
            &provider,
            &json!({"ratingKey":"1","title":"Test","type":"movie"}),
        );
        let room = service.current_state().unwrap();
        let target = || PublicationTarget {
            code: &room.room_code,
            relay: &room.relay_url,
            peer: &room.self_peer_id,
            epoch: room.media_epoch,
        };
        let publish =
            |item: &MediaItem, expected| service.publish_media(item, None, 50, Some(expected));
        assert!(publish(&item, target()).is_err()); // non-host
        service
            .internals
            .lock()
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .is_host = true;
        for stale in [
            PublicationTarget {
                code: "OTHER",
                ..target()
            },
            PublicationTarget {
                peer: "old",
                ..target()
            },
            PublicationTarget {
                relay: "old",
                ..target()
            },
            PublicationTarget {
                epoch: 0,
                ..target()
            },
        ] {
            assert!(publish(&item, stale).is_err());
        }
        let mut episode = item.clone();
        episode.media_type = MediaType::Episode;
        episode.grandparent_title = Some("  ".into());
        assert!(publish(&episode, target()).is_err());
        assert!(rx.try_recv().is_err());
        episode.grandparent_title = Some(" Series ".into());
        assert!(service.report_status_if_current(Some(target()), "loading", Some("mismatched")));
        rx.try_recv().unwrap();
        assert!(publish(&episode, target()).unwrap().is_some());
        assert!(publish(&episode, target()).unwrap().is_none()); // full, can retry
        let frame: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(frame["media"]["series"]["title"], "Series");
        assert!(rx.try_recv().is_err());
        {
            let state = service.internals.lock().unwrap();
            assert_eq!(state.player_state, "loading");
            assert_eq!(state.match_state, "mismatched");
            assert!(!state.status_pending);
        }
        for (offset, expected) in [(0, 50), (20, 30), (100, 0), (-10, 60)] {
            service.internals.lock().unwrap().local_offset_ms = offset;
            assert_eq!(
                service.set_media(&item, None, 50),
                Some((room.room_code.clone(), room.relay_url.clone()))
            );
            assert!(service.set_media(&item, None, 100).is_none());
            let frame: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
            assert_eq!(frame["positionMs"], expected);
            assert!(rx.try_recv().is_err());
        }
        apply_room_snapshot(
            &service.internals,
            &service.events,
            &json!({"epoch":2,"rev":2,"phase":"paused","media":{"kind":"movie","title":"Test"},"participants":[{"peerId":"self","host":true}]}),
            0,
        );
        assert!(publish(&item, target()).is_err());
        assert!(!service.report_status_if_current(Some(target()), "ready", Some("matched")));
        service.set_offset(150);
        let status: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(status["epoch"], 2);
        assert_eq!(status["player"], "idle");
        assert_eq!(status["match"]["state"], "unavailable");
        let current = PublicationTarget {
            epoch: 2,
            ..target()
        };
        assert!(service.report_status_if_current(Some(current), "ready", Some("matched")));
        let status: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(status["epoch"], 2);
        assert_eq!(status["player"], "ready");
        assert_eq!(status["match"]["state"], "matched");
        service.leave_room();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn full_queue_retries_only_the_latest_status_after_commands() {
        let (tx, rx) = oneshot::channel();
        let (service, server) = connected_fixture_with_status(Some(tx)).await;
        // The current-thread writer cannot run until this test yields.
        for _ in 0..MAX_OUTBOUND_MESSAGES {
            service.send_play();
        }
        let room = service.current_state().unwrap();
        let target = Some(PublicationTarget {
            code: "K7MQ2X",
            relay: &room.relay_url,
            peer: "self",
            epoch: 1,
        });
        assert!(!service.report_status_if_current(target, "idle", None));
        service.set_offset(25);
        assert!(!service.report_status_if_current(target, "ready", Some("matched")));
        assert!(service.drain_events().is_empty());
        let status = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status["player"], "ready");
        assert_eq!(status["match"]["state"], "matched");
        assert_eq!(status["offsetMs"], 25);
        assert_eq!(status["epoch"], 1);
        service.leave_room();
        let messages = server.await.unwrap();
        assert_eq!(messages.iter().filter(|m| *m == "status").count(), 1);
        assert_eq!(
            messages
                .iter()
                .take_while(|m| *m != "status")
                .filter(|m| *m == "play")
                .count(),
            MAX_OUTBOUND_MESSAGES
        );
    }

    #[tokio::test]
    async fn pending_status_is_discarded_on_epoch_and_room_changes() {
        let (service, server) = connected_fixture().await;
        for _ in 0..MAX_OUTBOUND_MESSAGES {
            service.send_play();
        }
        service.report_player_status("ready", Some("matched"));
        assert!(service.internals.lock().unwrap().status_pending);
        apply_room_snapshot(
            &service.internals,
            &service.events,
            &json!({"epoch":2,"rev":2,"phase":"paused"}),
            0,
        );
        assert!(!service.internals.lock().unwrap().status_pending);
        service.set_offset(10);
        assert!(service.internals.lock().unwrap().status_pending);
        service.leave_room();
        assert!(!service.internals.lock().unwrap().status_pending);
        assert!(
            !server
                .await
                .unwrap()
                .iter()
                .any(|message| message == "status")
        );
    }

    #[tokio::test]
    async fn status_and_positions_only_reach_the_current_room_generation() {
        let (service, server) = connected_fixture().await;
        let (tx, mut rx) = mpsc::channel(8);
        service.session.lock().unwrap().as_mut().unwrap().outbound = tx;
        let room = service.current_state().unwrap();
        let target = PublicationTarget {
            code: "K7MQ2X",
            relay: &room.relay_url,
            peer: "self",
            epoch: 1,
        };
        for stale in [
            PublicationTarget { epoch: 0, ..target },
            PublicationTarget {
                code: "OTHER",
                ..target
            },
            PublicationTarget {
                relay: "ws://previous.invalid",
                ..target
            },
            PublicationTarget {
                peer: "previous",
                ..target
            },
        ] {
            assert!(!service.report_status_if_current(Some(stale), "ready", Some("matched")));
        }
        assert!(rx.try_recv().is_err());
        assert!(service.report_status_if_current(Some(target), "idle", Some("unmatched")));
        let status: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(status["player"], "idle");
        assert_eq!(status["match"]["state"], "unavailable");
        assert_eq!(status["epoch"], 1);
        for (supplied, expected) in [
            (None, "unavailable"),
            (Some("matched"), "matched"),
            (Some("invalid"), "unavailable"),
        ] {
            service.report_player_status("idle", supplied);
            let status: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
            assert_eq!(status["match"]["state"], expected);
        }
        service.internals.lock().unwrap().local_offset_ms = 20;
        service.send_pause(50);
        service.send_seek(10);
        for expected in [30, 0] {
            let frame: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
            assert_eq!(frame["positionMs"], expected);
        }
        service.internals.lock().unwrap().generation += 1;
        service.report_player_status("ready", None);
        service.send_pause(100);
        service.send_seek(100);
        assert!(rx.try_recv().is_err());
        service.leave_room();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn leave_sends_final_message_and_releases_idle_connection() {
        let (service, server) = connected_fixture().await;
        assert!(service.current_state().unwrap().is_connected);
        service.leave_room();
        let messages = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(messages.iter().any(|message| message == "leave"));
        assert!(service.current_state().is_none());
        assert!(service.internals.lock().unwrap().clock.sent.is_empty());
    }

    #[test]
    fn joined_identity_controls_host_permissions_and_suppresses_own_actions() {
        for (peer_id, is_host) in [("p1", true), ("p2", false)] {
            let service = WatchTogetherService::new();
            let relay = default_public_relays().remove(0);
            let room = json!({
                "epoch": 1, "rev": 1, "phase": "paused", "control": "host",
                "participants": [
                    {"peerId": "p1", "name": "Host", "host": true},
                    {"peerId": "p2", "name": "Guest", "host": false}
                ]
            });
            let state = apply_joined_snapshot(
                &service.internals,
                &relay,
                &json!({
                    "type": "joined", "code": "ABCDEF", "you": {"peerId": peer_id},
                    "room": room
                }),
                0,
                None,
            )
            .unwrap();
            assert_eq!(state.self_peer_id, peer_id);
            assert_eq!(state.is_host, is_host);
            assert_eq!(state.can_control, is_host);

            let mut update = room;
            update["rev"] = json!(2);
            update["action"] = json!({"kind": "pause", "by": peer_id});
            apply_room_snapshot(&service.internals, &service.events, &update, 0);
            assert!(service.drain_events().is_empty());

            update["rev"] = json!(3);
            update["action"]["by"] = json!(if is_host { "p2" } else { "p1" });
            apply_room_snapshot(&service.internals, &service.events, &update, 0);
            assert_eq!(service.drain_events()[0].kind, "pause");
        }
    }

    #[test]
    fn timeline_waits_for_scheduled_release_then_advances_at_room_rate() {
        let service = WatchTogetherService::new();
        let relay = default_public_relays().remove(0);
        apply_joined_snapshot(
            &service.internals,
            &relay,
            &json!({
                "code": "ABCDEF", "you": {"peerId": "p1"},
                "room": {"epoch": 1, "rev": 1, "phase": "playing",
                    "positionMs": 10000, "atMs": 100000, "rate": 1.5}
            }),
            0,
            None,
        )
        .unwrap();
        {
            let mut internals = service.internals.lock().unwrap();
            internals.clock.origin = Some(Instant::now());
            internals.clock.offset_ms = Some(10000);
        }
        let waiting = service.current_state().unwrap();
        assert!(!waiting.is_playing);
        assert_eq!(waiting.position_ms, 10000);
        {
            let mut internals = service.internals.lock().unwrap();
            internals.at_ms = internals.clock.relay_now_ms().unwrap() - 2000;
        }
        let playing = service.current_state().unwrap();
        assert!(playing.is_playing);
        assert!((13000..13500).contains(&playing.position_ms));
    }

    #[tokio::test]
    async fn drop_releases_socket_task_and_shared_state() {
        let (service, server) = connected_fixture().await;
        let internals = Arc::downgrade(&service.internals);
        let events = Arc::downgrade(&service.events);
        drop(service);
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .unwrap()
            .unwrap();
        assert!(internals.upgrade().is_none());
        assert!(events.upgrade().is_none());
    }

    #[tokio::test]
    async fn end_room_is_delivered_before_connection_closes() {
        let (service, server) = connected_fixture().await;
        service.end_room();
        let messages = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(messages.iter().any(|message| message == "end"));
    }

    #[tokio::test]
    async fn leaving_from_a_ui_thread_does_not_require_an_entered_runtime() {
        let (service, server) = connected_fixture().await;
        std::thread::spawn(move || service.leave_room())
            .join()
            .unwrap();
        let messages = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(messages.iter().any(|message| message == "leave"));
    }

    #[tokio::test]
    async fn ending_a_room_bypasses_a_full_outbound_queue() {
        let (service, server) = connected_fixture().await;
        {
            let session = service.session.lock().unwrap();
            let outbound = &session.as_ref().unwrap().outbound;
            for _ in 0..MAX_OUTBOUND_MESSAGES {
                outbound
                    .try_send(json!({"type":"play"}).to_string())
                    .unwrap();
            }
            assert!(outbound.try_send("overflow".into()).is_err());
        }
        service.kick_participant("peer");
        assert_eq!(service.drain_events()[0].kind, "error");
        service.end_room();
        let messages = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(messages.iter().any(|message| message == "end"));
        assert!(!messages.iter().any(|message| message == "play"));
    }

    #[test]
    fn clock_offset_tolerance_stays_anchored_to_the_minimum_rtt() {
        let mut clock = ClockTracker::default();
        for (rtt, offset, best, accepted) in [
            (30, 1, 30, 1),
            (50, 2, 30, 2),
            (51, 3, 30, 2),
            (70, 4, 30, 2),
            (10, 5, 10, 5),
            (30, 6, 10, 6),
            (31, 7, 10, 6),
        ] {
            clock.record_sample(rtt, offset);
            assert_eq!(clock.best_rtt_ms, Some(best));
            assert_eq!(clock.offset_ms, Some(accepted));
        }
    }

    #[test]
    fn unanswered_pings_and_unpolled_events_stay_bounded() {
        let mut clock = ClockTracker::default();
        let mut events = VecDeque::new();
        for id in 0..1000 {
            clock.record_ping(id);
            push_event(
                &mut events,
                WatchTogetherEvent {
                    kind: "sync".into(),
                    peer_name: None,
                    position_ms: Some(id as i64),
                    is_playing: None,
                    rate: None,
                    title: None,
                    message: None,
                },
            );
        }
        assert_eq!(clock.sent.len(), MAX_OUTSTANDING_PINGS);
        assert!(clock.sent.contains_key(&999));
        assert_eq!(events.len(), MAX_PENDING_EVENTS);
        assert_eq!(events.back().unwrap().position_ms, Some(999));
    }

    #[test]
    fn retired_connections_cannot_replace_the_new_room_state() {
        let service = WatchTogetherService::new();
        let generation = service.begin_room();
        let relay = default_public_relays().remove(0);
        let joined =
            |code: &str| json!({"code":code,"you":{"peerId":"self"},"room":{"rev":1,"epoch":1}});
        apply_joined_snapshot(
            &service.internals,
            &relay,
            &joined("ABCDEF"),
            generation,
            None,
        )
        .unwrap();
        assert!(matches!(
            apply_joined_snapshot(&service.internals, &relay, &joined("K7MQ2X"), 0, None),
            Err(CinlumError::Auth { .. })
        ));
        apply_room_snapshot(
            &service.internals,
            &service.events,
            &json!({"rev": 100, "epoch": 3}),
            0,
        );
        let current = service.current_state().unwrap();
        assert_eq!(current.room_code, "ABCDEF");
        assert_eq!(current.media_epoch, 1);
        assert!(service.drain_events().is_empty());
    }
}
