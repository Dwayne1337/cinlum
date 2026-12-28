use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cinlum_core::{
    AdminDashboardSnapshot, AdminManagedUser, AppSettings, CatalogItem, CatalogRow, Chapter,
    DownloadItem, DvrRecording, Hub, LibrarySection, LiveTvChannel, LyricsLine, MarkerKind,
    MediaDetail, MediaItem, MediaMarker, PlaybackSessionInfo, RecentWatchRoom, SearchResults,
    SkipMode, SyncRule, WatchTogetherRoomState,
};
use gpui::{Bounds, Pixels, RenderImage};

use crate::mpv::MpvPlayer;
use crate::theme::{effective_skip_credits, effective_skip_intro, effective_skip_recap};

// Only reads already in flight at the time of a confirmed mutation need
// overlays. A later refresh must be free to observe changes from other clients.
#[derive(Default)]
pub struct DetailReads(Vec<std::rc::Weak<DetailRead>>);

#[derive(Default)]
pub struct DetailRead {
    key: (String, String),
    watched: std::cell::Cell<Option<bool>>,
    favorite: std::cell::Cell<Option<bool>>,
}

impl DetailReads {
    pub fn start(&mut self, key: (String, String)) -> std::rc::Rc<DetailRead> {
        self.0.retain(|read| read.strong_count() > 0);
        let read = std::rc::Rc::new(DetailRead {
            key,
            ..Default::default()
        });
        self.0.push(std::rc::Rc::downgrade(&read));
        read
    }

    // Overview and full detail share the same allocation for one visit.
    // Keep the latest weak identity even after its callback completes.
    pub fn is_current(&self, read: &std::rc::Rc<DetailRead>) -> bool {
        self.0
            .last()
            .is_some_and(|latest| latest.ptr_eq(&std::rc::Rc::downgrade(read)))
    }

    pub fn confirm_watched(
        &self,
        visible: &mut MediaItem,
        server: &str,
        item: &str,
        watched: bool,
    ) {
        if visible.server_id == server && visible.id == item {
            visible.is_watched = watched;
            self.confirm(visible, Some(watched), None);
        }
    }

    pub fn confirm(&self, item: &MediaItem, watched: Option<bool>, favorite: Option<bool>) {
        for read in self.0.iter().filter_map(std::rc::Weak::upgrade) {
            if read.key.0 == item.server_id && read.key.1 == item.id {
                if watched.is_some() {
                    read.watched.set(watched);
                }
                if favorite.is_some() {
                    read.favorite.set(favorite);
                }
            }
        }
    }
}

impl DetailRead {
    pub fn apply(&self, item: &mut MediaItem) {
        if let Some(value) = self.watched.get() {
            item.is_watched = value;
        }
        if let Some(value) = self.favorite.get() {
            item.is_favorite = value;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SearchDisplay {
    pub failed_servers: Vec<String>,
    pub movies: Vec<MediaItem>,
    pub shows: Vec<MediaItem>,
    pub episodes: Vec<MediaItem>,
    pub music: Vec<MediaItem>,
    pub people: Vec<(String, cinlum_core::PersonCredit)>,
}

pub fn person_detail_key(source: Option<&str>, person: &cinlum_core::PersonCredit) -> String {
    if person.id.trim().is_empty() {
        format!(
            "credit:{:?}",
            (source, &person.name, &person.kind, &person.role)
        )
    } else {
        format!("{source:?}:{}:{}", person.id, person.name)
    }
}

pub fn search_display<'a>(
    providers: impl Iterator<Item = (&'a str, &'a SearchResults)>,
) -> SearchDisplay {
    use cinlum_core::services::dedup::deduplicate_continue_watching;
    let mut all = SearchDisplay::default();
    let mut seen = HashSet::new();
    for (server, rows) in providers {
        all.movies.extend_from_slice(&rows.movies);
        all.shows.extend_from_slice(&rows.shows);
        all.episodes.extend_from_slice(&rows.episodes);
        all.music.extend_from_slice(&rows.music);
        for person in &rows.people {
            if server.trim().is_empty()
                || person.id.trim().is_empty()
                || seen.insert((server, &person.id))
            {
                all.people.push((server.to_owned(), person.clone()));
            }
        }
    }
    all.movies = deduplicate_continue_watching(all.movies);
    all.shows = deduplicate_continue_watching(all.shows);
    all.episodes = deduplicate_continue_watching(all.episodes);
    all.music = deduplicate_continue_watching(all.music);
    all
}

pub fn http_seerr_target(input: &str) -> Option<&str> {
    let target = input.trim();
    let url = reqwest::Url::parse(target).ok()?;
    (url.scheme() == "http" && url.has_host()).then_some(target)
}

pub fn seerr_permission(input: &str, consent: Option<&str>) -> Option<String> {
    http_seerr_target(input)
        .filter(|target| Some(*target) == consent)
        .map(str::to_owned)
}

#[test]
fn seerr_permission_is_explicit_and_specific_to_the_trimmed_proxy_path() {
    let url = "http://media.local/seerr";
    assert_eq!(seerr_permission(url, None), None);
    assert_eq!(
        seerr_permission(&format!(" {url} "), Some(url)).as_deref(),
        Some(url)
    );
    for changed in [
        "http://media.local",
        "http://media.local/other",
        "http://other.local/seerr",
        "https://media.local/seerr",
    ] {
        assert_eq!(seerr_permission(changed, Some(url)), None);
    }
    assert_eq!(http_seerr_target("https://media.local/seerr"), None);
}

pub fn mutation_owner(
    servers: &[cinlum_core::ServerConnection],
    profile: &str,
    server_id: &str,
) -> Option<cinlum_core::ProgressOwner> {
    servers
        .iter()
        .find(|s| s.profile_id == profile && s.id == server_id)
        .map(cinlum_core::ProgressOwner::from)
}

#[test]
fn queued_mutations_capture_profile_and_provider_account() {
    let mut server = cinlum_core::ServerConnection {
        plex_linked: false,
        server_type: cinlum_core::ServerType::Jellyfin,
        id: "library".into(),
        name: "Library".into(),
        profile_id: "viewer".into(),
        machine_id: "machine".into(),
        user_id: Some("one".into()),
        access_token: String::new(),
        alternate_urls: vec![],
        base_url: String::new(),
        is_owned: false,
        is_online: true,
    };
    let capture = |s: &cinlum_core::ServerConnection, p| {
        mutation_owner(std::slice::from_ref(s), p, "library")
    };
    let original = capture(&server, "viewer").unwrap();
    assert!(capture(&server, "other").is_none());
    server.user_id = Some("two".into());
    assert_ne!(original, capture(&server, "viewer").unwrap());
    assert_eq!(original.profile_id, "viewer");
}

pub const HOME_CONTINUE_WATCHING_ID: &str = "home:continue_watching";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Home,
    Discover,
    Explore,
    Search,
    Library {
        server_id: String,
        library_id: String,
    },
    Playlists,
    LiveTv,
    Downloads,
    WatchTogether,
    ServerControls {
        server_id: String,
    },
    Settings,
    MediaDetail {
        server_id: String,
        item_id: String,
    },
    PersonDetail {
        key: String,
    },
    CatalogDetail {
        key: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomJoin {
    code: String,
    relay: String,
}

impl RoomJoin {
    pub fn new(code: &str, relay: &str) -> Self {
        use cinlum_core::services::watch_together::{
            normalize_owp_code, resolve_custom_relay_ws_url,
        };
        Self {
            code: normalize_owp_code(code).unwrap_or_else(|| code.trim().into()),
            relay: resolve_custom_relay_ws_url(relay)
                .map_or_else(|| relay.trim().to_owned(), |entry| entry.url),
        }
    }
}

#[derive(Clone, Debug)]
pub enum RoomRequest {
    Creating,
    Joining {
        destination: RoomJoin,
        saved_relay: bool,
    },
}

impl RoomRequest {
    pub fn matches_row(&self, code: &str, relay: Option<&str>) -> bool {
        let Self::Joining {
            destination,
            saved_relay,
        } = self
        else {
            return false;
        };
        match relay {
            Some(url) => *destination == RoomJoin::new(code, url),
            None => *saved_relay && *destination == RoomJoin::new(code, &destination.relay),
        }
    }
}

#[test]
fn pending_join_matches_formatted_codes_and_equivalent_relays_only() {
    let pending = RoomJoin::new("K7M-Q2X", "https://relay.invalid/");
    assert_eq!(
        pending,
        RoomJoin::new("k7mq2x", "wss://relay.invalid/v1/ws")
    );
    assert_ne!(pending, RoomJoin::new("K7MQ2Y", "https://relay.invalid"));
    assert_ne!(pending, RoomJoin::new("K7MQ2X", "https://other.invalid"));
}

/// The same room code can be reused on another relay or after reconnecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomMedia {
    relay: String,
    code: String,
    peer: String,
    epoch: i64,
    server: Option<String>,
    item: Option<String>,
    version: Option<String>,
    title: Option<String>,
}

#[derive(Default)]
pub struct VideoQueue {
    awaiting_room: Option<(u64, RoomMedia)>,
    entries: VecDeque<QueuedVideo>,
    failure: Option<(u64, String)>,
    next_id: u64,
}

pub struct QueuedVideo {
    pub id: u64,
    pub item: MediaItem,
    pub failed: bool,
}

impl VideoQueue {
    pub fn enqueue(&mut self, item: MediaItem, next: bool) {
        self.next_id += 1;
        let entry = QueuedVideo {
            id: self.next_id,
            item,
            failed: false,
        };
        if next {
            self.entries.push_front(entry);
        } else {
            self.entries.push_back(entry);
        }
    }

    pub fn entries(&self) -> &VecDeque<QueuedVideo> {
        &self.entries
    }

    pub fn contains(&self, id: u64) -> bool {
        self.entries.iter().any(|entry| entry.id == id)
    }

    pub fn next(&self) -> Option<&QueuedVideo> {
        self.entries.iter().find(|entry| {
            !entry.failed
                && self
                    .awaiting_room
                    .as_ref()
                    .is_none_or(|(id, _)| *id != entry.id)
        })
    }

    pub fn remove(&mut self, id: u64) {
        if self
            .awaiting_room
            .as_ref()
            .is_some_and(|(entry, _)| *entry == id)
        {
            self.awaiting_room = None;
        }
        self.entries.retain(|entry| entry.id != id);
        if self
            .failure
            .as_ref()
            .is_some_and(|(failed, _)| *failed == id)
        {
            self.dismiss_failure();
        }
    }

    pub fn remove_server(&mut self, server: &str) {
        self.entries.retain(|entry| entry.item.server_id != server);
        if self
            .failure
            .as_ref()
            .is_some_and(|(id, _)| !self.entries.iter().any(|entry| entry.id == *id))
        {
            self.dismiss_failure();
        }
    }

    pub fn clear(&mut self) {
        // IDs remain unique across clearing and filling the queue during an open.
        self.entries.clear();
        self.awaiting_room = None;
        self.dismiss_failure();
    }

    pub fn failure_message(&self) -> Option<&str> {
        self.failure.as_ref().map(|(_, message)| message.as_str())
    }

    pub fn dismiss_failure(&mut self) {
        self.failure = None;
    }

    pub fn activated(&mut self, launch: &VideoLaunch) {
        self.awaiting_room = None;
        if let VideoLaunch::Queued { id, room, .. } = launch {
            if let Some(room) = room {
                // A local FILE_LOADED is not a relay acknowledgement.
                self.awaiting_room = Some((*id, room.clone()));
            } else {
                self.remove(*id);
            }
        }
    }

    pub fn reconcile_room(&mut self, current: Option<&WatchTogetherRoomState>) {
        let Some((id, origin)) = &self.awaiting_room else {
            return;
        };
        if origin.is_current(current) && current.is_some_and(|r| r.is_host && r.can_control) {
            return;
        }
        let id = *id;
        let adopted = current.is_some_and(|r| {
            r.is_connected
                && r.relay_url == origin.relay
                && r.room_code == origin.code
                && r.self_peer_id == origin.peer
                && r.media_epoch > origin.epoch
                && self.entries.iter().any(|e| {
                    e.id == id
                        && r.cinlum_server_id.as_ref() == Some(&e.item.server_id)
                        && r.cinlum_item_id.as_ref() == Some(&e.item.id)
                })
        });
        self.awaiting_room = None;
        if adopted {
            self.remove(id);
        }
    }

    /// Keep unavailable sources for explicit retry without blocking Next.
    pub fn failed(&mut self, id: u64, message: String) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.failed = true;
            self.failure = Some((id, message));
        }
    }
}

/// Following the current title and publishing a new one have different
/// playback rules. Both must stay bound to the room selected by the user.
#[derive(Clone, Default)]
pub enum VideoLaunch {
    #[default]
    Direct,
    Follow(RoomMedia),
    Together(RoomMedia),
    Queued {
        id: u64,
        advance: bool,
        room: Option<RoomMedia>,
    },
    QueueSuccessor(Option<RoomMedia>),
}

impl VideoLaunch {
    pub fn queued(id: u64, advance: bool, current: Option<&WatchTogetherRoomState>) -> Self {
        Self::Queued {
            id,
            advance,
            room: current.filter(|r| r.is_connected).map(RoomMedia::from_room),
        }
    }

    /// Only the exact entry that started this open can authorize activation.
    /// Moving it behind a new queue head is fine. Removing and re-adding it
    /// creates a different entry, even for the same title.
    pub fn was_removed(&self, queue: &VideoQueue) -> bool {
        matches!(self, Self::Queued { id, .. } if !queue.contains(*id))
    }

    pub fn session_fallback<'a>(
        &self,
        next: Option<&'a MediaItem>,
    ) -> Option<(&'a MediaItem, Self)> {
        let Self::Queued {
            advance: true,
            room,
            ..
        } = self
        else {
            return None;
        };
        Some((next?, Self::QueueSuccessor(room.clone())))
    }

    pub fn permits(&self, current: Option<&WatchTogetherRoomState>) -> bool {
        match self {
            Self::Follow(media) => media.is_current(current),
            Self::Together(target)
            | Self::Queued {
                room: Some(target), ..
            }
            | Self::QueueSuccessor(Some(target)) => {
                target.is_current(current)
                    && current.is_some_and(|room| room.is_host && room.can_control)
            }
            // A solo selection cannot publish to a room joined while it loaded.
            Self::Queued { room: None, .. } | Self::QueueSuccessor(None) => {
                current.is_none_or(|room| !room.is_connected)
            }
            Self::Direct => RoomMedia::permits_launch(None, current),
        }
    }
}

pub struct RoomPublication {
    target: RoomMedia,
    next_attempt: Instant,
}

impl RoomPublication {
    pub fn validate_replacement(
        room: Option<&WatchTogetherRoomState>,
        request: Option<&RoomMedia>,
        item: &MediaItem,
    ) -> Result<(), cinlum_core::CinlumError> {
        if request.is_none()
            && room.is_some_and(|r| r.is_connected && r.is_host)
            && item.media_type == cinlum_core::MediaType::Episode
        {
            cinlum_core::services::watch_together::room_episode_series(item)?;
        }
        Ok(())
    }

    pub fn new(room: &WatchTogetherRoomState) -> Self {
        Self {
            target: RoomMedia::from_room(room),
            next_attempt: Instant::now(),
        }
    }

    pub fn due(&self, now: Instant) -> bool {
        now >= self.next_attempt
    }

    pub fn attempt<E>(
        mut self,
        now: Instant,
        room: Option<&WatchTogetherRoomState>,
        send: impl FnOnce(&RoomMedia) -> Result<bool, E>,
    ) -> Result<Option<Self>, E> {
        if !self.target.is_current(room) || !room.is_some_and(|r| r.is_host && r.can_control) {
            return Ok(None);
        }
        if send(&self.target)? {
            return Ok(None);
        }
        self.next_attempt = now + std::time::Duration::from_millis(350);
        Ok(Some(self))
    }
}

pub fn room_view_changed(
    old: Option<&WatchTogetherRoomState>,
    new: Option<&WatchTogetherRoomState>,
) -> bool {
    let (Some(a), Some(b)) = (old, new) else {
        return old.is_some() != new.is_some();
    };
    a.room_code != b.room_code
        || a.relay_url != b.relay_url
        || a.self_peer_id != b.self_peer_id
        || a.is_connected != b.is_connected
        || a.is_host != b.is_host
        || a.can_control != b.can_control
        || a.shared_control != b.shared_control
        || a.is_locked != b.is_locked
        || a.current_title != b.current_title
        || a.cinlum_server_id != b.cinlum_server_id
        || a.cinlum_item_id != b.cinlum_item_id
        || a.media_epoch != b.media_epoch
        || a.participants.len() != b.participants.len()
        || a.participants.iter().zip(&b.participants).any(|(x, y)| {
            x.peer_id != y.peer_id
                || x.display_name != y.display_name
                || x.is_host != y.is_host
                || x.player_state != y.player_state
        })
}

impl RoomMedia {
    pub fn available(room: &WatchTogetherRoomState) -> bool {
        room.is_connected
            && (room
                .current_title
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || room
                    .cinlum_server_id
                    .as_deref()
                    .zip(room.cinlum_item_id.as_deref())
                    .is_some_and(|(server, item)| {
                        !server.trim().is_empty() && !item.trim().is_empty()
                    }))
    }

    pub fn version_available(
        item: &MediaItem,
        versions: &[cinlum_core::MediaVersion],
        id: &str,
    ) -> bool {
        versions.iter().any(|v| v.id == id)
            || (versions.is_empty()
                && matches!(
                    item.server_type,
                    cinlum_core::ServerType::Jellyfin | cinlum_core::ServerType::Emby
                )
                && id == item.id)
    }

    pub fn publish(
        &self,
        engine: &cinlum_core::CinlumEngine,
        item: MediaItem,
        version: Option<String>,
        position: i64,
    ) -> Result<bool, cinlum_core::CinlumError> {
        engine.wt_set_media_for_epoch(
            self.code.clone(),
            self.relay.clone(),
            self.peer.clone(),
            self.epoch,
            item,
            version,
            position,
        )
    }

    pub fn idle_match(available: bool) -> &'static str {
        if available { "matched" } else { "unavailable" }
    }

    pub fn report(&self, engine: &cinlum_core::CinlumEngine, player: &str, matched: Option<&str>) {
        if self.is_current(engine.wt_state().as_ref()) {
            engine.wt_report_status_for_epoch(
                self.code.clone(),
                self.relay.clone(),
                self.peer.clone(),
                self.epoch,
                player.into(),
                matched.map(str::to_owned),
            );
        }
    }

    pub fn from_room(room: &WatchTogetherRoomState) -> Self {
        Self {
            relay: room.relay_url.clone(),
            code: room.room_code.clone(),
            peer: room.self_peer_id.clone(),
            epoch: room.media_epoch,
            server: room.cinlum_server_id.clone(),
            item: room.cinlum_item_id.clone(),
            version: room.cinlum_version_id.clone(),
            title: room.current_title.clone(),
        }
    }

    pub fn is_current(&self, room: Option<&WatchTogetherRoomState>) -> bool {
        room.is_some_and(|room| {
            room.is_connected
                && self.relay == room.relay_url
                && self.code == room.room_code
                && self.peer == room.self_peer_id
                && self.epoch == room.media_epoch
                && self.server == room.cinlum_server_id
                && self.item == room.cinlum_item_id
                && self.version == room.cinlum_version_id
                && self.title == room.current_title
        })
    }

    pub fn permits_launch(
        request: Option<&Self>,
        current: Option<&WatchTogetherRoomState>,
    ) -> bool {
        match request {
            Some(media) => media.is_current(current),
            None => {
                current.is_none_or(|room| !room.is_connected || (room.is_host && room.can_control))
            }
        }
    }

    /// Shared controls only drive the edition that actually opened for this epoch.
    pub fn permits_transport(
        active: Option<&Self>,
        current: Option<&WatchTogetherRoomState>,
    ) -> bool {
        let Some(room) = current.filter(|r| r.is_connected) else {
            return true;
        };
        room.can_control
            && (active.is_some_and(|media| media.is_current(Some(room)))
                || (room.is_host && !Self::available(room)))
    }

    pub fn matches_session(&self, item: &MediaItem, session: &PlaybackSessionInfo) -> bool {
        self.server.as_ref() == Some(&item.server_id)
            && self.item.as_ref() == Some(&item.id)
            && self
                .version
                .as_ref()
                .is_none_or(|id| id == &session.version_id)
    }
}

fn episode_context_matches(room: &WatchTogetherRoomState, item: &MediaItem) -> bool {
    room.current_series_title
        .as_deref()
        .zip(item.grandparent_title.as_deref())
        .is_some_and(|(series, local)| {
            !series.trim().is_empty() && series.trim().eq_ignore_ascii_case(local.trim())
        })
        && room
            .current_season
            .is_some_and(|n| n >= 0 && Some(n) == item.parent_index_number)
        && room
            .current_episode
            .is_some_and(|n| n >= 0 && Some(n) == item.index_number)
}

/// Search fallback must not start an unrelated first result or a series instead of its episode.
pub fn matching_room_item(
    room: &WatchTogetherRoomState,
    results: &SearchResults,
) -> Option<MediaItem> {
    let candidates: Vec<_> = results
        .movies
        .iter()
        .chain(&results.episodes)
        .filter(|item| match room.current_kind.as_deref() {
            Some("episode") => item.media_type == cinlum_core::MediaType::Episode,
            Some("movie") => item.media_type == cinlum_core::MediaType::Movie,
            None if room.current_series_title.is_some()
                || room.current_season.is_some()
                || room.current_episode.is_some() =>
            {
                item.media_type == cinlum_core::MediaType::Episode
            }
            None => item.media_type == cinlum_core::MediaType::Movie,
            _ => false,
        })
        .collect();
    if let Some(ids) = &room.current_external_ids {
        let matches: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|item| {
                // Numeric provider IDs can be reused across media kinds.
                if room.current_kind.is_none()
                    && !(room
                        .current_title
                        .as_deref()
                        .is_some_and(|t| item.title.eq_ignore_ascii_case(t))
                        && room.current_year.is_none_or(|year| item.year == Some(year))
                        && (item.media_type != cinlum_core::MediaType::Episode
                            || episode_context_matches(room, item)))
                {
                    return false;
                }
                let pairs = [
                    (&ids.imdb, &item.external_ids.imdb),
                    (&ids.tmdb, &item.external_ids.tmdb),
                    (&ids.tvdb, &item.external_ids.tvdb),
                ];
                pairs
                    .iter()
                    .any(|(a, b)| a.as_ref().is_some_and(|id| !id.trim().is_empty()) && a == b)
                    && !pairs
                        .iter()
                        .any(|(a, b)| a.is_some() && b.is_some() && a != b)
            })
            .collect();
        if matches.len() == 1 {
            return Some(matches[0].clone());
        }
    }
    let matches: Vec<_> = candidates
        .into_iter()
        .filter(|item| {
            (item.media_type != cinlum_core::MediaType::Movie
                || room.current_year.is_some_and(|year| year > 0))
                && (item.media_type != cinlum_core::MediaType::Episode
                    || episode_context_matches(room, item))
                && room
                    .current_title
                    .as_deref()
                    .is_some_and(|title| item.title.eq_ignore_ascii_case(title))
                && room.current_year.is_none_or(|year| item.year == Some(year))
                && room.current_external_ids.as_ref().is_none_or(|ids| {
                    ![
                        (&ids.imdb, &item.external_ids.imdb),
                        (&ids.tmdb, &item.external_ids.tmdb),
                        (&ids.tvdb, &item.external_ids.tvdb),
                    ]
                    .iter()
                    .any(|(a, b)| a.is_some() && b.is_some() && a != b)
                })
        })
        .collect();
    if matches.len() == 1 {
        Some(matches[0].clone())
    } else {
        None
    }
}

#[derive(Clone, Copy)]
pub enum HistoryMode {
    Record,
    Preserve,
}

/// Every route, including direct media-detail links, shares the same Back limit.
#[derive(Default)]
pub struct NavigationHistory {
    destinations: VecDeque<Destination>,
}

impl NavigationHistory {
    pub fn transition(&mut self, current: &mut Destination, next: Destination, mode: HistoryMode) {
        if *current == next {
            return;
        }
        let previous = std::mem::replace(current, next);
        if matches!(mode, HistoryMode::Record) {
            self.push(previous);
        }
    }

    pub fn push(&mut self, destination: Destination) {
        if self.destinations.len() == 25 {
            self.destinations.pop_front();
        }
        self.destinations.push_back(destination);
    }

    pub fn pop(&mut self) -> Option<Destination> {
        self.destinations.pop_back()
    }

    pub fn clear(&mut self) {
        self.destinations.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = &Destination> + Clone {
        self.destinations.iter()
    }
}

pub fn retain_navigation_views<P, C>(
    history: &NavigationHistory,
    current: &Destination,
    linked_catalog: Option<&str>,
    people: &mut HashMap<String, P>,
    catalogs: &mut HashMap<String, C>,
) {
    let routes = history.iter().chain(std::iter::once(current));
    people.retain(|key, _| {
        routes.clone().any(|route|
        matches!(route, Destination::PersonDetail { key: route_key } if route_key == key))
    });
    catalogs.retain(|key, _| {
        linked_catalog == Some(key.as_str()) || routes.clone().any(|route|
        matches!(route, Destination::CatalogDetail { key: route_key } if route_key == key))
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminTab {
    NowPlaying,
    Profiles,
    Libraries,
    History,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Layout,
    Servers,
    Playback,
    Services,
    Hotkeys,
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerConnectKind {
    Plex,
    Jellyfin,
    Emby,
}

// Do not include an in-progress authorization in debug/automation output.
#[derive(Clone)]
pub struct PendingPlexLink(pub Arc<cinlum_core::engine::PlexLink>);

impl std::fmt::Debug for PendingPlexLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PendingPlexLink")
    }
}

#[derive(Clone, Debug)]
pub enum ActiveModal {
    LinkPlexMember(PendingPlexLink),
    AddServer,
    ProfileSwitcher,
    ManageProfilePin {
        server_id: String,
        profile_uuid: String,
        name: String,
        protected: bool,
        owner: bool,
    },
    EditUserAccess {
        server_id: String,
        user: Box<AdminManagedUser>,
        enabled_sections: HashSet<i64>,
        allow_sync: bool,
        allow_channels: bool,
        allow_tuners: bool,
        allow_camera_upload: bool,
        allow_subtitle_admin: bool,
    },
    CreateManagedUser {
        server_id: String,
        sections: Option<Vec<cinlum_core::AdminSectionAccess>>,
        selected_sections: HashSet<i64>,
    },
    ConfirmTerminateSession {
        server_id: String,
        session_id: String,
        user_name: String,
        title: String,
    },
    ConfirmEmptyTrash {
        server_id: String,
        library_id: String,
        title: String,
    },
    ConfirmDeleteManagedUser {
        server_id: String,
        user_id: String,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveSkipPrompt {
    pub label: String,
    pub target_ms: i64,
    pub kind: MarkerKind,
    pub mode: SkipMode,
    pub auto_skip_countdown: Option<u16>,
}

impl ActiveSkipPrompt {
    pub fn visible<'a>(prompt: Option<&'a Self>, error: Option<&str>) -> Option<&'a Self> {
        prompt.filter(|_| error.is_none())
    }
    pub fn mini_inset(&self) -> f32 {
        if self.auto_skip_countdown.is_some() {
            36.0
        } else {
            7.0
        }
    }
}

#[test]
fn countdown_clears_the_transport_bar_and_hides_on_failure() {
    let mut prompt = ActiveSkipPrompt {
        label: "Skip".into(),
        target_ms: 1000,
        kind: MarkerKind::Intro,
        mode: SkipMode::AutoSkip,
        auto_skip_countdown: Some(5),
    };
    assert!(ActiveSkipPrompt::visible(Some(&prompt), None).is_some());
    assert!(ActiveSkipPrompt::visible(Some(&prompt), Some("Playback failed")).is_none());
    assert_eq!(prompt.mini_inset(), 36.0);
    prompt.auto_skip_countdown = Some(1);
    assert_eq!(prompt.mini_inset(), 36.0);
    prompt.auto_skip_countdown = None;
    assert_eq!(prompt.mini_inset(), 7.0);
}

pub fn same_video_item(previous: &MediaItem, next: &MediaItem) -> bool {
    previous.server_id == next.server_id && previous.id == next.id
}

// Skip keys include kind and source interval. A different edition only
// recognizes cancellations for markers that still match.
pub fn replacement_cancellations(
    previous: &MediaItem,
    next: &MediaItem,
    auto_skip: &HashSet<String>,
) -> HashSet<String> {
    if same_video_item(previous, next) {
        auto_skip.clone()
    } else {
        Default::default()
    }
}

#[allow(dead_code)]
pub struct ActiveVideoState {
    pub plex_part: Option<cinlum_core::clients::plex::PlexPlaybackPart>,
    pub reopening: bool,
    pub stall: crate::app::VideoStall,
    pub pending_publication: Option<RoomPublication>,
    pub quality: cinlum_core::TranscodeQuality,
    pub room_media: Option<RoomMedia>,
    pub transitioning: bool,
    pub transition_transport: TransitionTransport,
    pub menu_trigger: Option<&'static str>,
    pub menu_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pub item: MediaItem,
    pub detail: Option<MediaDetail>,
    pub session: PlaybackSessionInfo,
    pub player: Option<Arc<MpvPlayer>>,
    pub current_frame: Option<Arc<RenderImage>>,
    pub video_aspect: Option<f32>,
    pub current_time_ms: i64,
    pub duration_ms: i64,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub volume: f64,
    pub is_muted: bool,
    pub speed: f64,
    pub zoom: f64,
    pub fit_mode: VideoFit,
    pub panel: Option<PlayerPanel>,
    pub audio_delay_ms: i32,
    pub subtitle_delay_ms: i32,
    pub subtitle_position: i32,
    pub audio_devices: Vec<(String, String)>,
    pub audio_device: String,
    pub queue: Vec<MediaItem>,
    pub sleep_deadline: Option<Instant>,
    pub sleep_at_end: bool,
    pub pending_surface_click: Option<Instant>,
    pub buffered_until_ms: i64,
    pub active_skip_key: Option<String>,
    pub cancelled_auto_skip: HashSet<String>,
    pub dismissed_skips: HashSet<String>,
    pub seek_dragging: bool,
    pub volume_dragging: bool,
    pub volume_frame_pending: bool,
    pub seek_preview_ms: Option<i64>,
    pub seek_preview_x: f32,
    pub bif: Option<std::sync::Arc<crate::playback::BifIndex>>,
    pub bif_preview_index: Option<usize>,
    pub bif_preview: Option<Arc<RenderImage>>,
    pub online_subtitles: Vec<cinlum_core::SubtitleSearchResult>,
    pub subtitle_criteria: Option<String>,
    pub video_requests: VideoRequests,
    pub subtitle_search_busy: bool,
    pub subtitle_search_complete: bool,
    pub subtitle_search_error: Option<String>,
    pub selected_audio_id: Option<String>,
    pub selected_subtitle_id: Option<String>,
    pub pending_subtitle: Option<(String, bool)>,
    pub subtitle_revision: u64,
    pub show_controls: bool,
    pub show_audio_menu: bool,
    pub show_sub_menu: bool,
    pub show_chapters_menu: bool,
    pub last_interaction: Instant,
    pub playback_feedback: Option<PlaybackFeedback>,
    pub osd_toast: Option<String>,
    pub toast_expires_at: Option<Instant>,
    pub scrub_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub volume_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub error: Option<String>,
    pub confirmed_ms: Option<i64>,
    pub discord_playing: Option<bool>,
    pub last_reported_ms: i64,
    pub ended_notified: bool,
    pub active_skip: Option<ActiveSkipPrompt>,
    pub auto_skip_started_epoch_ms: Option<i64>,
}

impl ActiveVideoState {
    pub fn has_frame(&self) -> bool {
        self.current_frame.is_some()
            || self
                .player
                .as_ref()
                .is_some_and(|player| player.has_video_frame())
    }
}

#[derive(Clone, Copy)]
pub struct PlaybackFeedback {
    pub playing: bool,
    pub started: Instant,
}

#[allow(dead_code)]
pub struct ActiveAudioState {
    pub offline_session: Option<PlaybackSessionInfo>,
    pub progress_owner: Option<cinlum_core::ProgressOwner>,
    pub queue: Vec<MediaItem>,
    pub current_index: usize,
    pub player: Option<Arc<MpvPlayer>>,
    pub current_time_ms: i64,
    pub duration_ms: i64,
    pub is_playing: bool,
    pub lyrics: Vec<LyricsLine>,
    pub show_lyrics: bool,
    pub confirmed_ms: Option<i64>,
    pub last_reported_ms: i64,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct VideoRequests {
    pub part_changed: bool,
    session: u64,
    pending: HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SubtitleRefresh {
    Unchanged,
    NewTracks,
}

impl VideoRequests {
    // A replacement attempt advances playback_generation before we know
    // whether it will succeed. Only a new player retires these requests.
    pub fn new(session: u64) -> Self {
        Self {
            session,
            ..Self::default()
        }
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn is_current(&self, session: u64) -> bool {
        self.session == session
    }

    pub fn accepted(&mut self, key: String) {
        self.pending.insert(key);
    }

    pub fn needs_refresh(&self, key: &str) -> bool {
        self.pending.contains(key)
    }
}

impl SubtitleRefresh {
    pub fn install(
        current: &mut Vec<cinlum_core::MediaStream>,
        streams: Vec<cinlum_core::MediaStream>,
    ) -> Self {
        // Plex does not identify the download key on a stream. Even one new
        // track could be from another client, so keep retries read-only.
        let added = streams
            .iter()
            .any(|s| !s.id.trim().is_empty() && !current.iter().any(|prior| prior.id == s.id));
        *current = streams;
        if added {
            Self::NewTracks
        } else {
            Self::Unchanged
        }
    }
}

#[cfg(test)]
fn subtitle_stream(id: &str) -> cinlum_core::MediaStream {
    serde_json::from_value(serde_json::json!({
        "id":id, "index":1, "kind":"Subtitle", "codec":"srt", "display_title":"English",
        "is_default":false, "is_selected":false, "is_forced":false, "is_external":true
    }))
    .unwrap()
}

#[test]
fn failed_player_replacement_keeps_bif_and_subtitle_requests() {
    let mut surviving = VideoRequests::new(1);
    let replacement = VideoRequests::new(2);
    let bif_request = surviving.session();
    assert!(surviving.is_current(bif_request));
    assert!(!replacement.is_current(bif_request));
    surviving.accepted("first".into());
    assert!(surviving.needs_refresh("first"));
    assert!(!replacement.needs_refresh("first"));
}

#[test]
fn subtitle_refresh_installs_removals_and_updates_without_new_ids() {
    let mut tracks = vec![subtitle_stream("A"), subtitle_stream("B")];
    let mut updated = subtitle_stream("A");
    updated.display_title = "Updated".into();
    assert_eq!(
        SubtitleRefresh::install(&mut tracks, vec![updated]),
        SubtitleRefresh::Unchanged
    );
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].display_title, "Updated");
    assert_eq!(
        SubtitleRefresh::install(&mut tracks, vec![]),
        SubtitleRefresh::Unchanged
    );
    assert!(tracks.is_empty());
}

#[test]
fn unverified_subtitle_tracks_never_complete_accepted_downloads() {
    let mut downloads = VideoRequests::default();
    downloads.accepted("first".into());
    let mut tracks = vec![subtitle_stream("old")];
    let list = |ids: &[&str]| ids.iter().map(|id| subtitle_stream(id)).collect();
    assert_eq!(
        SubtitleRefresh::install(&mut tracks, list(&["old", ""])),
        SubtitleRefresh::Unchanged
    );
    assert_eq!(
        SubtitleRefresh::install(&mut tracks, list(&["old", "unrelated"])),
        SubtitleRefresh::NewTracks
    );
    assert_eq!(tracks[1].id, "unrelated");
    assert!(downloads.needs_refresh("first"));
    assert!(!downloads.needs_refresh("second"));
    downloads.accepted("second".into());
    for ids in [
        &["old", "unrelated", "A"][..],
        &["old", "unrelated", "A", "B", "C"],
    ] {
        assert_eq!(
            SubtitleRefresh::install(&mut tracks, list(ids)),
            SubtitleRefresh::NewTracks
        );
        assert!(downloads.needs_refresh("first") && downloads.needs_refresh("second"));
    }
}

// Fill sparse Plex rows while the enclosing season is still known. Once
// adjacent seasons are combined, episode numbers alone are ambiguous.
pub fn fill_episode_season(rows: &mut [MediaItem], season: Option<i32>) {
    let season = season.or_else(|| rows.iter().find_map(|row| row.parent_index_number));
    for row in rows {
        row.parent_index_number = row.parent_index_number.or(season);
    }
}

pub fn order_episode_queue(
    queue: &mut Vec<MediaItem>,
    playing: &MediaItem,
    next: &mut Option<MediaItem>,
) {
    if playing.media_type == cinlum_core::MediaType::Episode
        && !queue.iter().any(|episode| episode.id == playing.id)
    {
        queue.push(playing.clone());
    }
    // Either copy can omit the season or episode number, including when
    // core did not find a successor.
    let mut current_season = playing.parent_index_number;
    for row in queue.iter_mut().filter(|row| row.id == playing.id) {
        current_season = current_season.or(row.parent_index_number);
        row.parent_index_number = current_season;
        row.index_number = row.index_number.or(playing.index_number);
    }
    if let Some(known) = next.as_ref() {
        if !queue.iter().any(|row| row.id == known.id) {
            queue.push(known.clone());
        }
        for row in queue.iter_mut().filter(|row| row.id == known.id) {
            row.parent_index_number = row
                .parent_index_number
                .or(known.parent_index_number)
                .or(current_season);
            row.index_number = row.index_number.or(known.index_number);
        }
    }
    queue.sort_by_key(|episode| (episode.parent_index_number, episode.index_number));
    let Some(index) = queue.iter().position(|episode| episode.id == playing.id) else {
        return;
    };
    // Either read may be partial. Manual and automatic Next use the
    // first successor in the union, even if core initially skipped it.
    *next = queue.get(index + 1).cloned();
}

impl ActiveVideoState {
    pub fn hide_controls(&mut self) {
        self.show_controls = false;
        // The timeline can disappear without a final hover-out event.
        self.seek_preview_ms = None;
    }

    pub fn timeline_position_ms(&self, x: Pixels) -> Option<i64> {
        let bounds = (*self.scrub_bounds.lock().unwrap())?;
        let width = f32::from(bounds.size.width);
        if width <= 0.0 || self.duration_ms <= 0 {
            return None;
        }
        let fraction = (f32::from(x - bounds.origin.x) / width).clamp(0.0, 1.0);
        Some((f64::from(fraction) * self.duration_ms as f64) as i64)
    }

    pub fn visible_skip(&self) -> Option<&ActiveSkipPrompt> {
        ActiveSkipPrompt::visible(self.active_skip.as_ref(), self.error.as_deref())
    }

    pub fn supports_subtitle_search(&self) -> bool {
        self.online_plex_video() && self.plex_part.is_some()
    }

    pub fn online_plex_video(&self) -> bool {
        self.item.server_type == cinlum_core::ServerType::Plex
            && !self.session.is_offline
            && self.item.media_type != cinlum_core::MediaType::Channel
    }
}

impl ActiveAudioState {
    pub fn matches_track(&self, current: u64, requested: u64, track: &MediaItem) -> bool {
        current == requested
            && self
                .current_track()
                .is_some_and(|item| item.server_id == track.server_id && item.id == track.id)
    }

    pub fn retry_failed_track(&mut self) -> bool {
        if self.player.is_some() || self.error.is_none() || self.current_track().is_none() {
            return false;
        }
        let offline = self.offline_session.take();
        self.select_track(self.current_index);
        self.offline_session = offline;
        true
    }

    pub fn select_track(&mut self, index: usize) {
        self.offline_session = None;
        self.progress_owner = None;
        self.current_index = index;
        self.current_time_ms = 0;
        self.duration_ms = 0;
        self.confirmed_ms = None;
        self.last_reported_ms = -1;
        self.is_playing = false;
        self.lyrics.clear();
        self.error = None;
    }
    pub fn current_track(&self) -> Option<&MediaItem> {
        self.queue.get(self.current_index)
    }
}

/// Server reachability entry — we only surface errors when a server is unreachable (never noisy "Online" pills).
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ServerStatus {
    pub server_id: String,
    pub server_name: String,
    pub error: Option<String>,
}

pub fn shuffle_result(items: Option<Vec<MediaItem>>) -> Result<MediaItem, &'static str> {
    use cinlum_core::MediaType::*;
    items
        .ok_or("Could not shuffle this library. Please try again.")?
        .into_iter()
        .find(|item| {
            matches!(
                item.media_type,
                Movie | Show | Season | Episode | Clip | Track | Album
            )
        })
        .ok_or("No playable items were found in this library.")
}

#[derive(Clone, Debug)]
pub struct LibraryViewState {
    pub server_id: String,
    pub library_id: String,
    pub title: String,
    pub items: crate::library_cache::LibraryItems,
    pub is_loading: bool,
    pub has_snapshot: bool,
    pub refresh_on_return: bool,
    pub is_refreshing: bool,
    pub from_cache: bool,
    pub refresh_error: Option<String>,
    pub sort_by: String,
    pub sort_desc: bool,
    pub unwatched_only: bool,
    pub collections_mode: bool,
    pub folder_mode: bool,
    pub folder_path: Vec<String>,
    pub letter: Option<String>,
    pub total_count: Option<i32>,
    pub error: Option<String>,
}

impl LibraryViewState {
    pub fn defer_refresh(&mut self) {
        self.is_loading = false;
        self.is_refreshing = false;
        self.refresh_on_return = true;
    }

    pub fn matches_library(&self, server: &str, library: &str) -> bool {
        self.server_id == server && self.library_id == library
    }

    pub fn current_folder(&self) -> Option<String> {
        self.folder_path.last().cloned()
    }

    pub fn query(&self) -> cinlum_core::LibraryQuery {
        cinlum_core::LibraryQuery {
            server_id: self.server_id.clone(),
            library_id: self.library_id.clone(),
            sort_by: self.sort_by.clone(),
            sort_descending: self.sort_desc,
            unwatched_only: self.unwatched_only,
            favorites_only: false,
            genre: None,
            year: None,
            letter: None,
            folder_mode: self.folder_mode,
            folder_id: self.current_folder(),
            offset: 0,
            limit: 2000,
        }
    }
}

#[test]
fn hidden_first_load_can_restart_without_losing_library_filters() {
    let mut view = LibraryViewState {
        server_id: "s".into(),
        library_id: "movies".into(),
        is_loading: true,
        sort_by: "year".into(),
        sort_desc: true,
        unwatched_only: true,
        folder_mode: true,
        folder_path: vec!["folder".into()],
        ..Default::default()
    };
    view.defer_refresh();
    assert!(view.matches_library("s", "movies") && view.refresh_on_return);
    assert!(!view.is_loading && !view.is_refreshing && !view.has_snapshot);
    let query = view.query();
    assert!(query.unwatched_only && query.sort_descending);
    assert_eq!(query.sort_by, "year");
    assert_eq!(query.folder_id.as_deref(), Some("folder"));
}

#[test]
fn nested_library_folders_use_the_current_parent_and_restore_root() {
    let mut view = LibraryViewState {
        server_id: "server".into(),
        library_id: "movies".into(),
        folder_mode: true,
        ..Default::default()
    };
    assert!(view.matches_library("server", "movies"));
    assert!(!view.matches_library("other", "movies"));
    assert!(!view.matches_library("server", "shows"));
    view.folder_path.push("/folder/1".into());
    view.folder_path.push("/folder/2".into());
    for parent in [Some("/folder/2"), Some("/folder/1"), None] {
        let query = view.query();
        assert_eq!(query.library_id, "movies");
        assert!(query.folder_mode);
        assert_eq!(query.folder_id.as_deref(), parent);
        assert_eq!(view.current_folder().as_deref(), parent);
        view.folder_path.pop();
    }
}

impl Default for LibraryViewState {
    fn default() -> Self {
        Self {
            server_id: String::new(),
            library_id: String::new(),
            title: String::new(),
            items: Default::default(),
            is_loading: false,
            has_snapshot: false,
            refresh_on_return: false,
            is_refreshing: false,
            from_cache: false,
            refresh_error: None,
            sort_by: "title".into(),
            sort_desc: false,
            unwatched_only: false,
            collections_mode: false,
            folder_mode: false,
            folder_path: Vec::new(),
            letter: None,
            total_count: None,
            error: None,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct DetailViewState {
    pub synopsis_expanded: bool,
    // Replaced on navigation, shared by overview, retry and child lookups.
    pub visit: std::rc::Rc<()>,
    pub album_children: HashMap<(String, String), Vec<MediaItem>>,
    pub loading_album: Option<(String, String)>,
    pub server_id: String,
    pub item_id: String,
    pub detail: Option<MediaDetail>,
    pub is_loading: bool,
    pub error: Option<String>,
    pub pending_watched: Option<bool>,
    pub pending_watch_request_id: Option<String>,
    pub pending_watch_key: Option<(cinlum_core::ProgressOwner, String)>,
    pub retry_pending_watch: bool,
    pub refresh_on_return: bool,
    pub refresh_season_on_return: bool,
    pub selected_season_id: Option<String>,
    pub season_refresh: Refresh,
    pub season_replays: HashSet<String>,
    pub copy_offsets: HashMap<(String, String), i64>,
    pub episodes: Vec<MediaItem>,
    pub available_copies: Vec<cinlum_core::ServerCopyRef>,
    pub playback_choices: Vec<DetailPlaybackChoice>,
    pub selected_playback: Option<DetailPlaybackChoice>,
    pub playback_chosen_by_user: bool,
    pub version_menu_open: bool,
    pub catalog_key: Option<String>,
    pub watchlist_target: Option<CatalogItem>,
    pub watchlist_association:
        Option<cinlum_core::clients::plex::item_actions::WatchlistAssociation>,
    pub copies_loading_started: bool,
    pub copy_badges: HashMap<(String, String), cinlum_core::MediaBadges>,
}

pub fn media_copy_ref(item: &MediaItem) -> cinlum_core::ServerCopyRef {
    cinlum_core::ServerCopyRef {
        library_title: item.library_title.clone(),
        server_id: item.server_id.clone(),
        server_name: item.server_name.clone(),
        item_id: item.id.clone(),
        resolution: item.badges.resolution.clone(),
    }
}

#[derive(Clone, Debug)]
pub struct DetailPlaybackChoice {
    pub copy: cinlum_core::ServerCopyRef,
    pub version_id: Option<String>,
    pub resolution: Option<String>,
    pub format: String,
}

impl DetailPlaybackChoice {
    pub fn item(&self, metadata: &MediaItem) -> MediaItem {
        let mut item = metadata.clone();
        item.server_id = self.copy.server_id.clone();
        item.id = self.copy.item_id.clone();
        item.server_name = self.copy.server_name.clone();
        item.library_title = self.copy.library_title.clone();
        item.badges.resolution = self.resolution.clone();
        item.alternate_copies.clear();
        item
    }

    pub fn label(&self) -> String {
        let resolution = self
            .resolution
            .as_deref()
            .map(|r| match r.to_ascii_lowercase().as_str() {
                "4k" | "2160" | "2160p" => "4K".into(),
                "1080" => "1080p".into(),
                "720" => "720p".into(),
                _ => r.to_uppercase(),
            })
            .unwrap_or_else(|| "Original".into());
        format!(
            "{} · {resolution}",
            self.copy
                .library_title
                .as_deref()
                .unwrap_or(&self.copy.server_name)
        )
    }

    pub fn same_choice(&self, other: &Self) -> bool {
        self.copy.server_id == other.copy.server_id
            && self.copy.item_id == other.copy.item_id
            && self.version_id == other.version_id
    }
}

impl DetailViewState {
    pub fn request_pending_watch(&mut self, owner: Option<cinlum_core::ProgressOwner>) {
        let key = owner.map(|owner| (owner, self.item_id.clone()));
        if key != self.pending_watch_key {
            self.pending_watched = None;
            self.pending_watch_request_id = None;
            self.pending_watch_key = key;
        }
        self.retry_pending_watch = self.pending_watch_key.is_some();
    }

    pub fn install_pending_choice(&mut self, choice: &cinlum_core::engine::WatchedChoice) {
        if self
            .pending_watch_key
            .as_ref()
            .is_some_and(|(owner, item)| *owner == choice.owner && *item == choice.item_id)
        {
            self.pending_watched = Some(choice.watched);
            self.pending_watch_request_id = Some(choice.request_id.clone());
        }
    }

    pub fn settle_pending_watch(
        &mut self,
        choice: &cinlum_core::engine::WatchedChoice,
        supersedes: bool,
    ) {
        if self
            .pending_watch_key
            .as_ref()
            .is_some_and(|(owner, item)| *owner == choice.owner && *item == choice.item_id)
            && (supersedes || self.pending_watch_request_id.as_ref() == Some(&choice.request_id))
        {
            self.finish_pending_watch(Ok(None));
        }
    }

    // Only a successful read can report a settlement by another process.
    pub fn finish_pending_watch(
        &mut self,
        value: cinlum_core::error::Result<Option<cinlum_core::engine::WatchedChoice>>,
    ) -> bool {
        let Ok(value) = value else { return false };
        let disappeared = self.pending_watched.is_some() && value.is_none();
        self.retry_pending_watch = false;
        self.pending_watched = value.as_ref().map(|choice| choice.watched);
        self.pending_watch_request_id = value.map(|choice| choice.request_id);
        disappeared
    }

    #[cfg(test)]
    fn read_pending_watch(
        &mut self,
        owner: Option<cinlum_core::ProgressOwner>,
        read: impl FnOnce(&cinlum_core::ProgressOwner, &str) -> cinlum_core::error::Result<Option<bool>>,
    ) {
        self.request_pending_watch(owner);
        if let Some((owner, item)) = &self.pending_watch_key {
            let value = read(owner, item).map(|pending| {
                pending.map(|watched| cinlum_core::engine::WatchedChoice {
                    owner: owner.clone(),
                    item_id: item.clone(),
                    request_id: "initial".into(),
                    watched,
                })
            });
            self.finish_pending_watch(value);
        }
    }

    pub fn defer_watched_refresh(&mut self, detail: bool, season: bool) {
        // Retire only affected reads. Multiple replays can accumulate while
        // the visit is hidden, without invalidating the parent for an episode.
        if detail {
            self.refresh_on_return = true;
        }
        if season {
            self.refresh_season_on_return = true;
            self.season_refresh.start(0);
        }
    }

    pub fn select_season(&mut self, server: &str, season: &str) {
        if self.server_id != server || self.selected_season_id.as_deref() != Some(season) {
            self.episodes.clear();
            self.season_replays.clear();
        }
        self.selected_season_id = Some(season.to_owned());
    }

    pub fn waiting_for_watch_choice(&self) -> bool {
        self.retry_pending_watch && self.pending_watched.is_none()
    }

    pub fn watched_action(&self, confirmed: bool) -> (&'static str, bool) {
        let label = match self.pending_watched {
            Some(true) => "Watched · Pending",
            Some(false) => "Unwatched · Pending",
            None if confirmed => "Watched",
            None => "Mark Watched",
        };
        (label, !self.pending_watched.unwrap_or(confirmed))
    }

    // When the season is still loading we cannot yet tell if the changed
    // episode belongs to it. Check the returned rows before displaying them.
    pub fn replay_affects_season(&mut self, server: &str, item: &str) -> bool {
        if self.server_id != server || self.selected_season_id.is_none() {
            return false;
        }
        // Marking an entire show or season can change every episode.
        if self.item_id == item || self.selected_season_id.as_deref() == Some(item) {
            return true;
        }
        if self
            .episodes
            .iter()
            .any(|e| e.server_id == server && e.id == item)
        {
            return true;
        }
        if self.season_refresh.loading() {
            self.season_replays.insert(item.to_owned());
        }
        false
    }

    pub fn season_needs_retry(&mut self, rows: &[MediaItem]) -> bool {
        let changed = std::mem::take(&mut self.season_replays);
        rows.iter()
            .any(|e| e.server_id == self.server_id && changed.contains(&e.id))
    }

    pub fn same_visit(&self, visit: &std::rc::Rc<()>) -> bool {
        std::rc::Rc::ptr_eq(&self.visit, visit)
    }

    pub fn cache_album_tracks(
        &mut self,
        key: (String, String),
        detail: Option<MediaDetail>,
    ) -> bool {
        let Some(detail) = detail.filter(|d| {
            d.item.media_type == cinlum_core::MediaType::Album
                && d.item.server_id == key.0
                && d.item.id == key.1
        }) else {
            return false;
        };
        // An empty response is a successful read, but must not prevent
        // another lookup when the user selects this edition again.
        if detail
            .children
            .iter()
            .any(|item| item.media_type == cinlum_core::MediaType::Track)
        {
            self.album_children.insert(key, detail.children);
        }
        true
    }

    pub fn download_children(&self, item: &MediaItem) -> Option<&[MediaItem]> {
        if item.media_type != cinlum_core::MediaType::Album {
            return Some(&[]);
        }
        if let Some(detail) = &self.detail
            && detail.item.server_id == item.server_id
            && detail.item.id == item.id
        {
            return Some(&detail.children);
        }
        self.album_children
            .get(&(item.server_id.clone(), item.id.clone()))
            .map(Vec::as_slice)
    }

    pub fn can_download(&self, item: &MediaItem) -> bool {
        use cinlum_core::MediaType;
        match item.media_type {
            MediaType::Artist => false,
            MediaType::Album => self.download_children(item).is_some_and(|children| {
                children
                    .iter()
                    .any(|child| child.media_type == MediaType::Track)
            }),
            _ => true,
        }
    }

    pub fn playback_target(&self, item: &MediaItem) -> Option<(MediaItem, Option<String>)> {
        if item.media_type == cinlum_core::MediaType::Show {
            let episode = self
                .episodes
                .iter()
                .find(|e| !e.is_watched)
                .or_else(|| self.episodes.first())?;
            return Some((episode.clone(), None));
        }
        let Some(choice) = &self.selected_playback else {
            return Some((item.clone(), None));
        };
        let mut target = choice.item(item);
        if target.server_id != item.server_id || target.id != item.id {
            target.view_offset_ms = self
                .copy_offsets
                .get(&(target.server_id.clone(), target.id.clone()))
                .copied()
                .unwrap_or(0);
        }
        Some((target, choice.version_id.clone()))
    }

    pub fn set_copy_versions(
        &mut self,
        copy: cinlum_core::ServerCopyRef,
        versions: &[cinlum_core::MediaVersion],
    ) {
        let same_copy = |c: &DetailPlaybackChoice| {
            c.copy.server_id == copy.server_id && c.copy.item_id == copy.item_id
        };
        self.playback_choices.retain(|c| !same_copy(c));
        if versions.is_empty() {
            self.playback_choices.push(DetailPlaybackChoice {
                resolution: copy.resolution.clone(),
                copy,
                version_id: None,
                format: String::new(),
            });
        } else {
            self.playback_choices.extend(versions.iter().map(|version| {
                DetailPlaybackChoice {
                    copy: copy.clone(),
                    version_id: Some(version.id.clone()),
                    resolution: version.video_resolution.clone().or(copy.resolution.clone()),
                    format: [version.video_codec.as_deref(), version.container.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · ")
                        .to_uppercase(),
                }
            }));
        }
        self.playback_choices.sort_by_key(|c| {
            (
                std::cmp::Reverse(cinlum_core::services::versions::resolution_rank(
                    c.resolution.as_deref(),
                )),
                c.copy.library_title.clone(),
                c.copy.server_id.clone(),
                c.copy.item_id.clone(),
                c.version_id.clone(),
            )
        });
        if !self.playback_chosen_by_user {
            // A show's season IDs belong to the displayed library.
            let show = self
                .detail
                .as_ref()
                .is_some_and(|d| d.item.media_type == cinlum_core::MediaType::Show);
            self.selected_playback = self
                .playback_choices
                .iter()
                .enumerate()
                .filter(|(_, choice)| {
                    !show
                        || (choice.copy.server_id == self.server_id
                            && choice.copy.item_id == self.item_id)
                })
                .max_by_key(|(index, choice)| {
                    (
                        cinlum_core::services::versions::resolution_rank(
                            choice.resolution.as_deref(),
                        ),
                        std::cmp::Reverse(*index),
                    )
                })
                .map(|(_, choice)| choice.clone());
        } else if let Some(selected) = &self.selected_playback {
            // Keep the manual copy, preferring its exact file while it still exists.
            self.selected_playback = self
                .playback_choices
                .iter()
                .find(|c| c.same_choice(selected))
                .or_else(|| {
                    self.playback_choices.iter().find(|c| {
                        c.copy.server_id == selected.copy.server_id
                            && c.copy.item_id == selected.copy.item_id
                    })
                })
                .cloned();
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlexAuthFlow {
    pub auth_url: Option<String>,
    pub is_polling: bool,
    pub status: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Refresh {
    generation: u64,
    pending: usize,
    pub error: Option<String>,
}

impl Refresh {
    pub fn can_dismiss(&self, modal: Option<&ActiveModal>, profile_loading: bool) -> bool {
        !profile_loading
            && !(self.loading()
                && matches!(
                    modal,
                    Some(
                        ActiveModal::CreateManagedUser { .. }
                            | ActiveModal::EditUserAccess { .. }
                            | ActiveModal::ManageProfilePin { .. }
                    )
                ))
    }
    pub fn start(&mut self, requests: usize) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.pending = requests;
        self.error = None;
        self.generation
    }
    pub fn finish(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.pending == 0 {
            return false;
        }
        self.pending -= 1;
        true
    }
    pub fn loading(&self) -> bool {
        self.pending != 0
    }
}

pub fn channel_unavailable(plex: bool, channel: &LiveTvChannel) -> Option<&'static str> {
    (plex && channel.dvr_key.is_none())
        .then_some("Cannot play this channel because Plex provided no DVR key.")
}

type WatchlistKey = (cinlum_core::MediaType, String);

#[derive(Clone, Debug, Default)]
pub(crate) struct MemberWatchlist {
    saved: Option<HashMap<WatchlistKey, CatalogItem>>,
    // The primary member can change between submitting and acknowledging
    // an edit. Until a full read succeeds, only these titles are known.
    edits: HashMap<WatchlistKey, CatalogItem>,
    loading: bool,
}

impl MemberWatchlist {
    fn apply(saved: &mut HashMap<WatchlistKey, CatalogItem>, key: WatchlistKey, item: CatalogItem) {
        if item.in_watchlist {
            saved.insert(key, item);
        } else {
            saved.remove(&key);
        }
    }

    fn membership(&self, key: WatchlistKey) -> Option<bool> {
        self.edits
            .get(&key)
            .map(|item| item.in_watchlist)
            .or_else(|| self.saved.as_ref().map(|ids| ids.contains_key(&key)))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SecondaryData {
    pub playlist_refresh: Refresh,
    pub live_refresh: Refresh,
    pub playlists: Vec<MediaItem>,
    pub explore_rows: Vec<CatalogRow>,
    // Explore belongs to the profile's first Plex member. Other members
    // need only their own membership IDs for local Library actions.
    pub(crate) explore_member: Option<String>,
    pub(crate) member_generation: u64,
    pub(crate) other_watchlists: HashMap<String, MemberWatchlist>,
    // Only changes confirmed during the single in-flight Explore read.
    pub(crate) watchlist_changes: Vec<CatalogItem>,
    // A confirmed removal survives failed reads even without a complete list.
    pub(crate) watchlist_removals: HashSet<(cinlum_core::MediaType, String)>,
    pub catalog_search: Vec<CatalogItem>,
    pub catalog_search_loading: bool,
    pub catalog_search_error: Option<String>,
    pub search_results: Option<SearchDisplay>,
    pub search_query: String,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub explore_loading: bool,
    pub explore_loaded: bool,
    pub explore_error: Option<String>,
    pub suggestions_failed: bool,
    pub catalog_request_busy: bool,
    pub live_channels: Vec<LiveTvChannel>,
    pub dvr: cinlum_core::DvrSchedule,
    pub dvr_unavailable: bool,
    pub downloads: Vec<DownloadItem>,
    pub download_error: Option<String>,
    pub download_removal_errors: HashMap<String, String>,
    pub room_removal_errors: HashMap<u64, String>,
    pub sync_rules: Vec<SyncRule>,
    pub room_request: Option<RoomRequest>,
    pub room_history_failed: bool,
    pub wt_state: Option<WatchTogetherRoomState>,
    pub wt_recent: Vec<RecentWatchRoom>,
    pub admin_snapshot: Option<AdminDashboardSnapshot>,
    pub admin_refresh: Refresh,
    pub admin_busy_action: Option<String>,
    pub admin_status: Option<String>,
    pub admin_error: Option<String>,
}

const WATCHLIST: &str = "plex-watchlist";

impl SecondaryData {
    pub fn sync_room(&mut self, queue: &mut VideoQueue, current: Option<WatchTogetherRoomState>) {
        queue.reconcile_room(current.as_ref());
        self.wt_state = current;
    }

    pub fn creating_room(&self) -> bool {
        matches!(self.room_request, Some(RoomRequest::Creating))
    }

    pub fn pending_join(&self) -> Option<&RoomJoin> {
        match &self.room_request {
            Some(RoomRequest::Joining { destination, .. }) => Some(destination),
            _ => None,
        }
    }

    pub fn refresh_rooms(&mut self, result: Result<Vec<RecentWatchRoom>, impl std::fmt::Display>) {
        self.room_history_failed = result.is_err();
        if let Ok(rooms) = result {
            self.wt_recent = rooms;
        }
    }

    pub fn remove_room(&mut self, code: &str, relay: Option<&str>) {
        self.wt_recent
            .retain(|r| r.code != code || r.relay_url.as_deref() != relay);
    }

    pub fn refresh_dvr(&mut self, schedule: Option<cinlum_core::DvrSchedule>) {
        self.dvr_unavailable = schedule.is_none();
        if let Some(mut schedule) = schedule {
            schedule.recordings.extend(
                self.dvr
                    .recordings
                    .drain(..)
                    .filter(|row| schedule.failed_server_ids.contains(&row.server_id)),
            );
            self.dvr = schedule;
        }
    }

    pub fn dvr_stale(&self, row: &DvrRecording) -> bool {
        self.dvr_unavailable || self.dvr.failed_server_ids.contains(&row.server_id)
    }

    pub fn dashboard_refresh_failed(&mut self, silent: bool, error: impl std::fmt::Display) {
        // Keep the dashboard visible, but require a new share list before editing or saving.
        if let Some(snapshot) = &mut self.admin_snapshot {
            snapshot.history_loaded = false;
            snapshot.shared_servers_loaded = false;
            snapshot.shareable_sections_loaded = false;
            snapshot.shareable_sections.clear();
        }
        if !silent {
            self.admin_error = Some(error.to_string());
        }
    }

    pub fn sync_profile_sections(&self, modal: Option<&mut ActiveModal>) {
        let Some(ActiveModal::CreateManagedUser {
            server_id,
            sections,
            selected_sections,
        }) = modal
        else {
            return;
        };
        *sections = self
            .admin_snapshot
            .as_ref()
            .filter(|snap| snap.server_id == *server_id && snap.shareable_sections_loaded)
            .map(|snap| {
                selected_sections
                    .retain(|id| snap.shareable_sections.iter().any(|s| s.section_id == *id));
                snap.shareable_sections.clone()
            });
    }

    pub fn share_editable(&self, server_id: &str, user_id: &str, share_id: &str) -> bool {
        self.admin_snapshot.as_ref().is_some_and(|snap| {
            snap.server_id == server_id
                && snap.shared_servers_loaded
                && snap.users.iter().any(|u| {
                    u.user_id == user_id
                        && !u.is_admin
                        && match &u.shared_server_id {
                            Some(id) => !id.is_empty() && id == share_id,
                            None => {
                                share_id.is_empty()
                                    && u.is_managed
                                    && snap.shareable_sections_loaded
                            }
                        }
                })
        })
    }

    pub fn verify_share(
        snapshot: AdminDashboardSnapshot,
        server: &str,
        original: &AdminManagedUser,
    ) -> Result<(), cinlum_core::CinlumError> {
        let fresh = Self {
            admin_snapshot: Some(snapshot),
            ..Default::default()
        };
        if !fresh.share_unchanged(server, original) {
            return Err(cinlum_core::CinlumError::InvalidInput {
                message: "Library access changed or could not be loaded. Refresh and reopen this profile.".into()
            });
        }
        Ok(())
    }

    pub fn share_unchanged(&self, server: &str, original: &AdminManagedUser) -> bool {
        let share = original.shared_server_id.as_deref().unwrap_or_default();
        if !self.share_editable(server, &original.user_id, share) {
            return false;
        }
        let Some(snapshot) = &self.admin_snapshot else {
            return false;
        };
        let Some(current) = snapshot
            .users
            .iter()
            .find(|u| u.user_id == original.user_id)
        else {
            return false;
        };
        // A new share starts with every available section unchecked.
        let sections = if share.is_empty() {
            &snapshot.shareable_sections
        } else {
            &current.sections
        };
        original.uuid == current.uuid
            && original.shared_server_id == current.shared_server_id
            && original.all_libraries == current.all_libraries
            && original.allow_sync == current.allow_sync
            && original.allow_channels == current.allow_channels
            && original.allow_tuners == current.allow_tuners
            && original.allow_camera_upload == current.allow_camera_upload
            && original.allow_subtitle_admin == current.allow_subtitle_admin
            && original.filter_movies == current.filter_movies
            && original.filter_television == current.filter_television
            && original.filter_music == current.filter_music
            && original.sections.len() == sections.len()
            && original.sections.iter().all(|old| {
                sections.iter().any(|new| {
                    old.section_id == new.section_id
                        && old.section_key == new.section_key
                        && old.is_shared == (!share.is_empty() && new.is_shared)
                })
            })
    }

    pub fn refresh_downloads(&mut self, result: Result<Vec<DownloadItem>, impl std::fmt::Display>) {
        match result {
            Ok(rows) => {
                self.downloads = rows;
                self.download_error = None;
            }
            Err(error) => self.download_error = Some(format!("Could not load downloads: {error}")),
        }
    }

    pub fn invalidate_seerr(&mut self) {
        self.catalog_request_busy = false;
        self.clear_catalog_search();
        self.explore_rows
            .retain(|row| row.source != cinlum_core::CatalogSource::Seerr);
        self.explore_loaded = false;
        self.explore_loading = false;
        self.watchlist_changes.clear();
        self.suggestions_failed = false;
    }

    pub fn clear_catalog_search(&mut self) {
        self.catalog_search.clear();
        self.catalog_search_loading = false;
        self.catalog_search_error = None;
    }

    pub fn finish_catalog_search(
        &mut self,
        started: (u64, u64),
        current: (u64, u64),
        result: Result<Vec<CatalogItem>, String>,
    ) -> bool {
        if started != current {
            return false;
        }
        self.catalog_search_loading = false;
        match result {
            Ok(items) => self.catalog_search = items,
            Err(error) => self.catalog_search_error = Some(error),
        }
        true
    }

    pub fn set_explore_member(&mut self, member: Option<String>) -> bool {
        if self.explore_member == member {
            return false;
        }
        self.explore_member = member;
        self.member_generation = self.member_generation.wrapping_add(1);
        self.explore_rows
            .retain(|row| row.source != cinlum_core::CatalogSource::PlexDiscover);
        self.explore_loaded = false;
        self.explore_loading = false;
        self.explore_error = None;
        self.suggestions_failed = false;
        self.watchlist_changes.clear();
        self.watchlist_removals.clear();
        if let Some(member) = &self.explore_member
            && let Some(list) = self.other_watchlists.remove(member)
        {
            for item in list.edits.into_values() {
                self.apply_watchlist_change(item);
            }
        }
        self.other_watchlists.retain(|_, list| {
            list.loading = false;
            list.saved = None;
            !list.edits.is_empty()
        });
        true
    }

    pub fn secondary_member<'a>(&self, account: Option<&'a str>) -> Option<&'a str> {
        account.filter(|key| Some(*key) != self.explore_member.as_deref())
    }

    pub fn watchlist_loading_for(&self, account: Option<&str>) -> bool {
        match self.secondary_member(account) {
            Some(key) => self
                .other_watchlists
                .get(key)
                .is_some_and(|list| list.loading),
            None => self.explore_loading && !self.explore_loaded,
        }
    }

    pub fn watchlist_membership_for(
        &self,
        item: &CatalogItem,
        account: Option<&str>,
    ) -> Option<bool> {
        match self.secondary_member(account) {
            Some(key) => self
                .other_watchlists
                .get(key)
                .and_then(|list| list.membership((item.media_type, item.id.clone()))),
            None => self.watchlist_membership(item),
        }
    }

    pub fn member_catalog(&self, account: &str) -> impl Iterator<Item = &CatalogItem> {
        self.other_watchlists
            .get(account)
            .into_iter()
            .flat_map(|list| {
                list.saved
                    .iter()
                    .flat_map(|items| items.values())
                    .chain(list.edits.values())
            })
    }

    pub fn begin_other_watchlist(&mut self, account: &str) -> bool {
        let list = self.other_watchlists.entry(account.to_owned()).or_default();
        if list.loading {
            return false;
        }
        list.loading = true;
        true
    }

    pub fn finish_other_watchlist(&mut self, account: &str, result: Option<Vec<CatalogItem>>) {
        let Some(list) = self.other_watchlists.get_mut(account) else {
            return;
        };
        list.loading = false;
        if let Some(items) = result {
            let mut saved = items
                .into_iter()
                .map(|item| ((item.media_type, item.id.clone()), item))
                .collect();
            for (key, item) in list.edits.drain() {
                MemberWatchlist::apply(&mut saved, key, item);
            }
            list.saved = Some(saved);
        }
    }

    pub fn update_other_watchlist(&mut self, account: &str, item: &CatalogItem) {
        let list = self.other_watchlists.entry(account.to_owned()).or_default();
        let key = (item.media_type, item.id.clone());
        if let Some(saved) = &mut list.saved {
            MemberWatchlist::apply(saved, key.clone(), item.clone());
        }
        if list.loading || list.saved.is_none() {
            list.edits.insert(key, item.clone());
        }
    }

    /// Recommendations carry a placeholder flag. Trust Watchlist reads and confirmed edits.
    pub fn watchlist_membership(&self, item: &CatalogItem) -> Option<bool> {
        if item.source != cinlum_core::CatalogSource::PlexDiscover {
            return Some(item.in_watchlist);
        }
        let saved = self
            .explore_rows
            .iter()
            .filter(|row| row.id == WATCHLIST)
            .flat_map(|row| &row.items)
            .any(|entry| entry.id == item.id && entry.media_type == item.media_type);
        (saved
            || self.explore_loaded
            || self
                .watchlist_removals
                .contains(&(item.media_type, item.id.clone())))
        .then_some(saved)
    }

    pub fn update_watchlist(&mut self, item: CatalogItem) {
        if self.explore_loading {
            self.watchlist_changes
                .retain(|entry| entry.id != item.id || entry.media_type != item.media_type);
            self.watchlist_changes.push(item.clone());
        }
        self.apply_watchlist_change(item);
    }

    fn apply_watchlist_change(&mut self, item: CatalogItem) {
        let key = (item.media_type, item.id.clone());
        if item.in_watchlist {
            self.watchlist_removals.remove(&key);
        } else {
            self.watchlist_removals.insert(key);
        }
        if let Some(row) = self.explore_rows.iter_mut().find(|row| row.id == WATCHLIST) {
            row.items
                .retain(|entry| entry.id != item.id || entry.media_type != item.media_type);
            if item.in_watchlist {
                row.items.push(item);
            }
        } else if item.in_watchlist {
            self.explore_rows.push(CatalogRow {
                id: WATCHLIST.into(),
                title: "Plex Watchlist".into(),
                source: item.source,
                items: vec![item],
            });
        }
    }

    pub fn finish_explore(
        &mut self,
        started: (u64, u64),
        current_config: u64,
        response: Result<cinlum_core::ExploreResult, String>,
    ) -> Option<HashSet<String>> {
        if started != (self.member_generation, current_config) {
            return None;
        }
        self.explore_loading = false;
        match response {
            Ok(result) => self.accept_explore(result),
            Err(error) => {
                self.watchlist_changes.clear();
                self.suggestions_failed = true;
                self.explore_error = Some(format!("Could not refresh Watchlist: {error}"));
                None
            }
        }
    }

    /// Only authoritative Watchlist results can replace the saved indicators.
    pub fn accept_explore(
        &mut self,
        result: cinlum_core::ExploreResult,
    ) -> Option<HashSet<String>> {
        self.suggestions_failed = result.failed_row_ids.iter().any(|id| id != WATCHLIST);
        let failed = result.failed_row_ids.iter().any(|id| id == WATCHLIST);
        self.explore_error =
            failed.then(|| "Could not refresh your Plex Watchlist. Try again.".into());
        let retain = |row: &CatalogRow| result.failed_row_ids.contains(&row.id);
        let mut rows = result.rows;
        rows.retain(|row| !retain(row));
        rows.extend(self.explore_rows.drain(..).filter(retain));
        self.explore_rows = rows;
        let changes = std::mem::take(&mut self.watchlist_changes);
        if failed {
            return None;
        }
        self.watchlist_removals.clear();
        for item in changes {
            self.apply_watchlist_change(item);
        }
        self.explore_loaded = true;
        Some(
            self.explore_rows
                .iter()
                .filter(|row| row.id == WATCHLIST)
                .flat_map(|row| row.items.iter().map(|item| item.id.clone()))
                .collect(),
        )
    }
}

#[test]
fn seerr_switch_and_disconnect_retire_trending_rows_and_late_explore_results() {
    use cinlum_core::{CatalogSource, ExploreResult};
    let feed = |title: &str| ExploreResult {
        configured: true,
        rows: vec![
            CatalogRow {
                id: WATCHLIST.into(),
                title: "Saved".into(),
                source: CatalogSource::PlexDiscover,
                items: vec![],
            },
            CatalogRow {
                id: "seerr-trending".into(),
                title: title.into(),
                source: CatalogSource::Seerr,
                items: vec![],
            },
        ],
        ..Default::default()
    };
    let mut data = SecondaryData::default();
    data.finish_explore((0, 1), 1, Ok(feed("A")));
    assert!(data.explore_loaded);
    data.explore_loading = true;
    data.invalidate_seerr();
    assert!(!data.explore_loaded && !data.explore_loading);
    assert_eq!(data.explore_rows.len(), 1);
    assert_eq!(data.explore_rows[0].id, WATCHLIST);
    data.explore_loading = true;
    assert!(data.finish_explore((0, 1), 2, Ok(feed("A"))).is_none());
    assert!(
        data.finish_explore((0, 1), 2, Err("stale".into()))
            .is_none()
    );
    assert!(data.explore_loading && data.explore_error.is_none() && !data.suggestions_failed);
    assert_eq!(data.explore_rows.len(), 1);
    data.finish_explore((0, 2), 2, Ok(feed("B")));
    assert!(data.explore_loaded && !data.explore_loading);
    assert_eq!(data.explore_rows[1].title, "B");
    data.invalidate_seerr();
    data.finish_explore((0, 2), 3, Ok(feed("B")));
    assert!(!data.explore_loaded && !data.explore_loading);
    assert_eq!(data.explore_rows.len(), 1);
    assert_eq!(data.explore_rows[0].id, WATCHLIST);
}

#[test]
fn discover_and_watchlist_failures_clear_independently_on_retry() {
    let mut data = SecondaryData::default();
    for (failed, suggestions, watchlist) in [
        (vec!["plex-trending"], true, false),
        (vec![WATCHLIST], false, true),
        (vec![WATCHLIST, "seerr-trending"], true, true),
        (vec![], false, false),
    ] {
        data.accept_explore(cinlum_core::ExploreResult {
            configured: true,
            rows: vec![],
            failed_row_ids: failed.into_iter().map(String::from).collect(),
        });
        assert_eq!(data.suggestions_failed, suggestions);
        assert_eq!(data.explore_error.is_some(), watchlist);
    }
}

#[test]
fn old_catalog_success_and_failure_leave_the_replacement_search_running() {
    let item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"Seerr","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":false,"matched_local_items":[]
    }))
    .unwrap();
    let mut data = SecondaryData::default();
    data.catalog_search.push(item.clone());
    data.catalog_search_loading = true;
    data.catalog_search_error = Some("old provider".into());
    data.clear_catalog_search();
    assert!(
        data.catalog_search.is_empty()
            && !data.catalog_search_loading
            && data.catalog_search_error.is_none()
    );
    data.catalog_search_loading = true;
    let current = (1, 2);
    assert!(!data.finish_catalog_search((1, 1), current, Ok(vec![item.clone()])));
    assert!(!data.finish_catalog_search((1, 1), current, Err("old provider".into())));
    assert!(!data.finish_catalog_search((0, 2), current, Err("old query".into())));
    assert!(
        data.catalog_search_loading
            && data.catalog_search.is_empty()
            && data.catalog_search_error.is_none()
    );
    assert!(data.finish_catalog_search(current, current, Ok(vec![item])));
    assert!(!data.catalog_search_loading && data.catalog_search.len() == 1);
}

#[test]
fn changing_explore_member_retires_membership_and_pending_watchlist_reads() {
    let item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":true,"matched_local_items":[]
    }))
    .unwrap();
    let saved = cinlum_core::ExploreResult {
        configured: true,
        rows: vec![CatalogRow {
            id: WATCHLIST.into(),
            title: "Watchlist".into(),
            source: item.source,
            items: vec![item.clone()],
        }],
        ..Default::default()
    };
    let mut data = SecondaryData::default();
    assert!(data.set_explore_member(Some("first".into())));
    let old = (data.member_generation, 1);
    data.finish_explore(old, 1, Ok(saved.clone()));
    assert!(!data.set_explore_member(Some("first".into())));
    assert!(data.explore_loaded);
    assert_eq!(
        data.watchlist_membership_for(&item, Some("first")),
        Some(true)
    );
    data.explore_loading = true;
    data.update_watchlist(CatalogItem {
        id: "removed".into(),
        in_watchlist: false,
        ..item.clone()
    });
    assert!(data.begin_other_watchlist("second"));
    assert!(data.set_explore_member(Some("second".into())));
    assert!(!data.explore_loaded && !data.explore_loading);
    assert!(data.watchlist_changes.is_empty() && data.watchlist_removals.is_empty());
    assert!(data.other_watchlists.is_empty());
    assert_eq!(data.watchlist_membership_for(&item, Some("second")), None);
    data.explore_loading = true;
    let new = (data.member_generation, 1);
    data.finish_explore(old, 1, Ok(saved.clone()));
    assert!(data.explore_loading);
    data.finish_explore(new, 1, Ok(Default::default()));
    data.finish_explore(old, 1, Err("retired".into()));
    assert!(data.explore_error.is_none());
    assert_eq!(
        data.watchlist_membership_for(&item, Some("second")),
        Some(false)
    );
    // Switching back cannot resurrect a read from the first visit.
    data.set_explore_member(Some("first".into()));
    data.finish_explore(old, 1, Ok(saved));
    assert!(!data.explore_loaded);
}

#[tokio::test]
async fn acknowledged_secondary_edits_survive_primary_change_and_late_reads() {
    let mut item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":true,"matched_local_items":[]
    }))
    .unwrap();
    let other = CatalogItem {
        id: "other".into(),
        ..item.clone()
    };
    for add in [true, false] {
        let mut data = SecondaryData::default();
        data.set_explore_member(Some("first".into()));
        let mut before = vec![other.clone()];
        if !add {
            before.push(item.clone());
        }
        assert!(data.begin_other_watchlist("third"));
        data.finish_other_watchlist("third", Some(before.clone()));
        assert_eq!(
            data.watchlist_membership_for(&item, Some("third")),
            Some(!add)
        );
        // Hold both responses. The replacement read captures the pre-edit
        // membership, but its result reaches the UI after the acknowledgement.
        let (ack, edit) = tokio::sync::oneshot::channel();
        item.in_watchlist = add;
        ack.send(item.clone()).unwrap();
        data.set_explore_member(Some("second".into()));
        assert!(data.begin_other_watchlist("third"));
        let (reply, stale) = tokio::sync::oneshot::channel();
        reply.send(before.clone()).unwrap();
        data.update_other_watchlist("third", &edit.await.unwrap());
        assert_eq!(
            data.watchlist_membership_for(&item, Some("third")),
            Some(add)
        );
        assert_eq!(data.watchlist_membership_for(&other, Some("third")), None);
        assert_eq!(data.watchlist_membership_for(&item, Some("second")), None);
        data.finish_other_watchlist("third", Some(stale.await.unwrap()));
        assert_eq!(
            data.watchlist_membership_for(&item, Some("third")),
            Some(add)
        );
        assert_eq!(
            data.watchlist_membership_for(&other, Some("third")),
            Some(true)
        );
        assert!(data.begin_other_watchlist("third"));
        assert!(!data.begin_other_watchlist("third"));
        data.update_other_watchlist("third", &item);
        data.finish_other_watchlist("third", Some(vec![]));
        assert_eq!(
            data.watchlist_membership_for(&other, Some("third")),
            Some(false)
        );
        assert_eq!(
            data.watchlist_membership_for(&item, Some("third")),
            Some(add)
        );

        // A failed read cannot clear a partial result or manufacture a full list.
        data.set_explore_member(Some("first".into()));
        data.update_other_watchlist("third", &item);
        assert!(data.begin_other_watchlist("third"));
        data.finish_other_watchlist("third", None);
        assert_eq!(
            data.watchlist_membership_for(&item, Some("third")),
            Some(add)
        );
        assert_eq!(data.watchlist_membership_for(&other, Some("third")), None);
        assert!(data.begin_other_watchlist("third"));
        data.set_explore_member(Some("third".into()));
        assert_eq!(data.watchlist_membership(&item), Some(add));
        assert_eq!(data.watchlist_membership(&other), None);
    }
}

#[test]
fn secondary_watchlist_edits_do_not_change_explore_or_another_member() {
    let mut data = SecondaryData::default();
    let mut item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":true,"matched_local_items":[]
    }))
    .unwrap();
    data.update_watchlist(item.clone());
    assert_eq!(data.watchlist_membership_for(&item, Some("second")), None);
    for member in ["second", "third"] {
        assert!(data.begin_other_watchlist(member));
        data.finish_other_watchlist(member, Some(vec![]));
    }
    assert_eq!(
        data.watchlist_membership_for(&item, Some("second")),
        Some(false)
    );
    data.update_other_watchlist("second", &item);
    assert_eq!(
        data.watchlist_membership_for(&item, Some("second")),
        Some(true)
    );
    assert_eq!(
        data.watchlist_membership_for(&item, Some("third")),
        Some(false)
    );
    item.in_watchlist = false;
    data.update_other_watchlist("second", &item);
    assert_eq!(
        data.watchlist_membership_for(&item, Some("second")),
        Some(false)
    );
    assert_eq!(data.watchlist_membership_for(&item, None), Some(true));
}

#[test]
fn watchlist_removals_outlive_failed_reads_until_readded_or_refreshed() {
    let mut data = SecondaryData::default();
    let mut item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":true,"matched_local_items":[]
    }))
    .unwrap();
    let failed = cinlum_core::ExploreResult {
        failed_row_ids: vec![WATCHLIST.into()],
        configured: true,
        rows: vec![],
    };
    data.update_watchlist(item.clone());
    data.invalidate_seerr();
    data.accept_explore(failed.clone());
    assert_eq!(data.watchlist_membership(&item), Some(true));
    item.in_watchlist = false;
    data.update_watchlist(item.clone());
    data.finish_explore((0, 1), 1, Err("offline".into()));
    assert_eq!(data.watchlist_membership(&item), Some(false));
    let mut other = item.clone();
    other.media_type = cinlum_core::MediaType::Show;
    assert_eq!(data.watchlist_membership(&other), None);
    item.in_watchlist = true;
    data.update_watchlist(item.clone());
    assert_eq!(data.watchlist_membership(&item), Some(true));
    assert!(data.watchlist_removals.is_empty());

    let saved = cinlum_core::ExploreResult {
        rows: data.explore_rows.clone(),
        configured: true,
        failed_row_ids: vec![],
    };
    data.explore_loading = true;
    item.in_watchlist = false;
    data.update_watchlist(item.clone());
    data.finish_explore((0, 1), 1, Ok(saved.clone()));
    data.invalidate_seerr();
    data.accept_explore(failed);
    assert_eq!(data.watchlist_membership(&item), Some(false));
    assert_eq!(SecondaryData::default().watchlist_membership(&item), None);
    data.accept_explore(saved);
    assert_eq!(data.watchlist_membership(&item), Some(true));
    assert!(data.watchlist_removals.is_empty());
}

#[test]
fn watchlist_failure_keeps_saved_titles_and_successful_empty_clears_them() {
    let mut data = SecondaryData::default();
    let item: CatalogItem = serde_json::from_value(serde_json::json!({
        "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
        "external_ids":{},"in_watchlist":true,"matched_local_items":[]
    }))
    .unwrap();
    let failed = cinlum_core::ExploreResult {
        failed_row_ids: vec![WATCHLIST.into()],
        configured: true,
        rows: vec![],
    };
    assert!(data.accept_explore(failed.clone()).is_none());
    assert!(!data.explore_loaded && data.explore_error.is_some());
    let mut recommendation = item.clone();
    recommendation.in_watchlist = false;
    assert_eq!(data.watchlist_membership(&recommendation), None);
    data.update_watchlist(item);
    assert_eq!(data.watchlist_membership(&recommendation), Some(true));
    let loaded = cinlum_core::ExploreResult {
        rows: data.explore_rows.clone(),
        configured: true,
        failed_row_ids: vec![],
    };
    assert!(data.accept_explore(loaded).unwrap().contains("a"));
    assert!(data.accept_explore(failed).is_none());
    assert!(data.explore_rows[0].items[0].in_watchlist);
    assert!(data.explore_error.is_some());
    let empty = cinlum_core::ExploreResult {
        configured: true,
        ..Default::default()
    };
    let mut stale = empty.clone();
    stale.rows = data.explore_rows.clone();
    let mut b = stale.rows[0].items[0].clone();
    b.id = "b".into();
    let mut c = b.clone();
    c.id = "c".into();
    stale.rows[0].items.push(c.clone());
    // Simulate the first successful read. A is only present in the response.
    data.explore_rows.clear();
    data.explore_loading = true;
    data.update_watchlist(b);
    c.in_watchlist = false;
    data.update_watchlist(c);
    let ids = data.finish_explore((0, 1), 1, Ok(stale)).unwrap();
    assert_eq!(ids, HashSet::from(["a".into(), "b".into()]));
    assert_eq!(data.explore_rows[0].items.len(), 2);
    assert!(data.accept_explore(empty).unwrap().is_empty());
    assert!(data.explore_error.is_none() && data.explore_rows.is_empty());
    assert_eq!(data.watchlist_membership(&recommendation), Some(false));
    recommendation.in_watchlist = true;
    data.update_watchlist(recommendation.clone());
    assert_eq!(data.watchlist_membership(&recommendation), Some(true));
    let mut removed = recommendation.clone();
    removed.in_watchlist = false;
    data.update_watchlist(removed);
    assert_eq!(data.watchlist_membership(&recommendation), Some(false));
}

#[derive(Clone, Debug)]
pub struct PersonViewState {
    pub detail: cinlum_core::PersonDetail,
    pub source_server: Option<String>,
    pub lookup_id: u64,
    pub loading: bool,
    pub error: Option<String>,
}

impl PersonViewState {
    pub fn begin_lookup(&mut self, lookup_id: u64) -> bool {
        if self.loading || (self.error.is_none() && !self.detail.library_incomplete) {
            return false;
        }
        self.error = None;
        self.lookup_id = lookup_id;
        self.loading = true;
        true
    }

    pub fn finish_lookup(
        &mut self,
        lookup_id: u64,
        response: Result<cinlum_core::PersonDetail, String>,
    ) {
        if self.lookup_id != lookup_id {
            return;
        }
        self.loading = false;
        match response {
            Ok(detail) => self.detail = detail,
            Err(error) => self.error = Some(error),
        }
    }

    pub fn lookup_warning(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| {
            (!self.loading && self.detail.library_incomplete)
                .then_some("Some libraries could not be checked.")
        })
    }

    pub fn no_local_titles(&self) -> bool {
        !self.loading
            && self.lookup_warning().is_none()
            && self.detail.movies.is_empty()
            && self.detail.shows.is_empty()
    }
}

// Exact remote identity is private to the in-memory request tracker. Never
// log or serialize it. Different local profiles can share one destination.
#[derive(Default, PartialEq, Eq, Hash)]
struct SeerrService {
    endpoint: String,
    api_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SeerrTarget {
    service: Arc<SeerrService>,
    kind: cinlum_core::MediaType,
    id: i64,
}

struct SeerrSubmission {
    profile: String,
    started: u64,
    observed: bool,
}

struct AcceptedRequest {
    latest: u64,
    expires: Instant,
}

#[derive(Default)]
pub struct SeerrRequests {
    revision: u64,
    pub generation: u64,
    saved_url: Option<String>,
    allowed_url: Option<String>,
    service: Arc<SeerrService>,
    known_status: HashMap<(String, cinlum_core::MediaType, i64), (u64, Option<String>)>,
    in_flight: HashMap<SeerrTarget, SeerrSubmission>,
    accepted: HashMap<(String, SeerrTarget), AcceptedRequest>,
}
impl SeerrRequests {
    fn target(&self, kind: cinlum_core::MediaType, id: i64) -> SeerrTarget {
        SeerrTarget {
            service: Arc::clone(&self.service),
            kind,
            id,
        }
    }

    pub fn submitting(&self, kind: cinlum_core::MediaType, id: i64) -> bool {
        self.in_flight.contains_key(&self.target(kind, id))
    }

    pub fn reserve(
        &mut self,
        profile: &str,
        kind: cinlum_core::MediaType,
        id: i64,
    ) -> Option<SeerrTarget> {
        let target = self.target(kind, id);
        let std::collections::hash_map::Entry::Vacant(slot) = self.in_flight.entry(target.clone())
        else {
            return None;
        };
        self.revision = self.revision.wrapping_add(1);
        slot.insert(SeerrSubmission {
            profile: profile.to_owned(),
            started: self.revision,
            observed: false,
        });
        Some(target)
    }

    pub fn finish(&mut self, target: SeerrTarget, success: bool) {
        if let Some(submission) = self.in_flight.remove(&target)
            && success
            && !submission.observed
        {
            // Acceptance belongs to the submitter even if they navigated
            // away, switched profiles or switched services during the POST.
            self.accepted.insert(
                (submission.profile, target),
                AcceptedRequest {
                    latest: self.revision,
                    expires: Instant::now() + std::time::Duration::from_secs(30),
                },
            );
        }
    }

    pub fn for_settings(settings: &AppSettings) -> Self {
        let mut requests = Self::default();
        requests.update_settings(settings);
        requests
    }

    pub fn matches_settings(&self, settings: &AppSettings) -> bool {
        self.saved_url == settings.seerr_url
            && self.service.api_key == settings.seerr_api_key
            && self.allowed_url == settings.seerr_http_allowed_url
    }

    pub fn configured(&self) -> bool {
        self.saved_url
            .as_ref()
            .is_some_and(|url| !url.trim().is_empty())
            && self
                .service
                .api_key
                .as_ref()
                .is_some_and(|key| !key.trim().is_empty())
    }

    pub fn update_settings(&mut self, settings: &AppSettings) -> bool {
        if self.matches_settings(settings) {
            return false;
        }
        self.saved_url.clone_from(&settings.seerr_url);
        self.allowed_url
            .clone_from(&settings.seerr_http_allowed_url);
        let address = self
            .saved_url
            .as_deref()
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/');
        let endpoint = format!("{address}/api/v1/request");
        self.service = Arc::new(SeerrService {
            endpoint: reqwest::Url::parse(&endpoint).map_or(endpoint, |url| url.into()),
            api_key: settings.seerr_api_key.clone(),
        });
        self.generation = self.generation.wrapping_add(1);
        self.known_status.clear();
        true
    }

    pub fn retain_catalog_statuses(&mut self, views: &HashMap<String, CatalogViewState>) {
        // A pending detail can still resolve to a different TMDB ID. Keep
        // newer observations until it can no longer return an older status.
        if views.values().any(|view| view.loading) {
            return;
        }
        self.known_status.retain(|(_, kind, id), _| {
            views
                .values()
                .any(|view| view.detail.item.media_type == *kind && view.tmdb_id() == Some(*id))
        });
    }

    pub fn begin_read(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }

    pub fn reconcile(
        &mut self,
        profile: &str,
        kind: cinlum_core::MediaType,
        id: i64,
        started: u64,
        fresh: bool,
        status: &mut Option<String>,
    ) {
        let target = self.target(kind, id);
        // A missing status can precede POST acceptance. Only a positive
        // observation can establish that a later absence is a removal.
        if fresh
            && let Some(submission) = self.in_flight.get_mut(&target)
            && submission.profile == profile
            && started > submission.started
            && status.is_some()
        {
            submission.observed = true;
        }

        let owner = (profile.to_owned(), target);
        if let Some(accepted) = self.accepted.get_mut(&owner) {
            // A missing status immediately after acceptance can be read lag.
            // Do not extend the grace period when a lookup comes back empty.
            if !fresh
                || started <= accepted.latest
                || (status.is_none() && Instant::now() < accepted.expires)
            {
                if fresh {
                    accepted.latest = accepted.latest.max(started);
                }
                *status = Some("Pending".into());
                return;
            }
            self.accepted.remove(&owner);
        }
        let key = (profile.to_owned(), kind, id);
        // Plex Discover and Seerr have independent views of the same title.
        // A fresh read can finish before an older one in the other view.
        if let Some((latest, known)) = self.known_status.get(&key)
            && (!fresh || started < *latest)
        {
            status.clone_from(known);
        } else if fresh {
            self.known_status.insert(key, (started, status.clone()));
        }
    }
}

#[derive(Clone, Debug)]
pub struct CatalogViewState {
    pub synopsis_expanded: bool,
    pub lookup_complete: bool,
    pub lookup_id: Option<u64>,
    seerr_generation: Option<u64>,
    pub detail: cinlum_core::CatalogDetail,
    pub loading: bool,
    pub error: Option<String>,
    pub watchlist_busy: bool,
}

impl CatalogViewState {
    pub fn new(item: CatalogItem) -> Self {
        Self {
            synopsis_expanded: false,
            lookup_complete: false,
            lookup_id: None,
            seerr_generation: None,
            detail: cinlum_core::CatalogDetail {
                metadata_error: None,
                item,
                genres: vec![],
                cast: vec![],
                seasons: vec![],
                recommendations: vec![],
                local_items: vec![],
            },
            loading: false,
            error: None,
            watchlist_busy: false,
        }
    }

    pub fn invalidate_lookup(&mut self) {
        self.lookup_complete = false;
        self.lookup_id = None;
        self.seerr_generation = None;
        self.detail.item.seerr_status = None;
        self.loading = false;
        self.error = None;
    }

    pub fn begin_lookup(&mut self, id: u64) -> CatalogItem {
        self.invalidate_lookup();
        self.lookup_id = Some(id);
        self.loading = true;
        self.detail.item.clone()
    }

    pub fn accept_lookup(
        &mut self,
        mut detail: cinlum_core::CatalogDetail,
        complete: bool,
        requests: &SeerrRequests,
    ) {
        self.lookup_complete = complete;
        self.seerr_generation = (requests.configured()
            && detail.metadata_error.is_none()
            && detail.item.external_ids.tmdb.is_some())
        .then_some(requests.generation);
        detail.item.in_watchlist = self.detail.item.in_watchlist;
        self.error = detail.metadata_error.clone().or_else(|| {
            (!complete).then(|| "Some libraries could not be checked. Try again.".into())
        });
        self.detail = detail;
    }

    fn tmdb_id(&self) -> Option<i64> {
        self.detail
            .item
            .external_ids
            .tmdb
            .as_ref()?
            .parse()
            .ok()
            .filter(|id| *id > 0)
    }

    pub fn requestable_id(
        &self,
        lookup_id: u64,
        requests: &SeerrRequests,
        profile: &str,
    ) -> Option<i64> {
        let item = &self.detail.item;
        let id = self.tmdb_id()?;
        // Back can restore a completed view after another source has fetched
        // a newer status for the same title, including a cleared request.
        let status = requests
            .known_status
            .get(&(profile.to_owned(), item.media_type, id))
            .map_or(item.seerr_status.as_deref(), |(_, current)| {
                current.as_deref()
            });
        if self.loading
            || self.lookup_id != Some(lookup_id)
            || !self.lookup_complete
            || !self.detail.local_items.is_empty()
            || self.seerr_generation != Some(requests.generation)
            || requests
                .accepted
                .contains_key(&(profile.to_owned(), requests.target(item.media_type, id)))
            || matches!(status, Some("Available" | "Pending" | "Processing"))
            || (item.media_type == cinlum_core::MediaType::Show && self.detail.seasons.is_empty())
        {
            return None;
        }
        Some(id)
    }
}

/// Separate Home (Continue Watching + per-library Recently Added) vs Discover (recommendations & themed collections).
pub fn is_home_hub(hub: &Hub) -> bool {
    let key_l = hub.hub_key.to_lowercase();
    let id_l = hub.id.to_lowercase();
    let title_l = hub.title.to_lowercase();
    id_l.contains("continue")
        || key_l.contains("continue")
        || key_l.contains("ondeck")
        || key_l.starts_with("nextup:")
        || id_l.starts_with("recent:")
        || key_l.contains("recentlyadded")
        || title_l.starts_with("continue watching")
        || title_l.starts_with("recently added")
}

pub fn home_section_id(hub: &Hub) -> String {
    let id_l = hub.id.to_lowercase();
    if id_l.contains("continue") || hub.title.eq_ignore_ascii_case("Continue Watching") {
        HOME_CONTINUE_WATCHING_ID.to_string()
    } else {
        format!("home:{}", hub.id)
    }
}

pub fn ordered_libraries(
    libraries: &[LibrarySection],
    settings: &AppSettings,
) -> Vec<LibrarySection> {
    let mut order_index: HashMap<&str, usize> = HashMap::new();
    for (idx, key) in settings.sidebar_library_order.iter().enumerate() {
        order_index.insert(key.as_str(), idx);
    }
    let mut out = libraries.to_vec();
    out.sort_by(|a, b| {
        let ka = format!("{}::{}", a.server_id, a.id);
        let kb = format!("{}::{}", b.server_id, b.id);
        match (order_index.get(ka.as_str()), order_index.get(kb.as_str())) {
            (Some(ia), Some(ib)) => ia.cmp(ib),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        }
    });
    out
}

pub fn visible_sidebar_libraries(
    libraries: &[LibrarySection],
    settings: &AppSettings,
) -> Vec<LibrarySection> {
    ordered_libraries(libraries, settings)
        .into_iter()
        .filter(|lib| {
            let key = format!("lib::{}::{}", lib.server_id, lib.id);
            let legacy = format!("{}::{}", lib.server_id, lib.id);
            !settings.hidden_sidebar_items.contains(&key)
                && !settings.hidden_sidebar_items.contains(&legacy)
        })
        .collect()
}

pub struct SidebarShortcut {
    pub key: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub destination: Destination,
}

pub const MAIN_SIDEBAR_SHORTCUTS: &[SidebarShortcut] = &[
    SidebarShortcut {
        key: "nav::home",
        title: "Home",
        icon: "icons/home.svg",
        destination: Destination::Home,
    },
    SidebarShortcut {
        key: "nav::search",
        title: "Search",
        icon: "icons/search.svg",
        destination: Destination::Search,
    },
    SidebarShortcut {
        key: "nav::explore",
        title: "Watchlist",
        icon: "icons/bookmark.svg",
        destination: Destination::Explore,
    },
];
pub const PLAYLISTS_SIDEBAR_SHORTCUT: SidebarShortcut = SidebarShortcut {
    key: "nav::playlists",
    title: "Playlists",
    icon: "icons/list-music.svg",
    destination: Destination::Playlists,
};
pub const MORE_SIDEBAR_SHORTCUTS: &[SidebarShortcut] = &[
    SidebarShortcut {
        key: "nav::liveTV",
        title: "Live TV & DVR",
        icon: "icons/radio.svg",
        destination: Destination::LiveTv,
    },
    SidebarShortcut {
        key: "nav::downloads",
        title: "Downloads",
        icon: "icons/download.svg",
        destination: Destination::Downloads,
    },
    SidebarShortcut {
        key: "nav::watchTogether",
        title: "Watch Together",
        icon: "icons/users.svg",
        destination: Destination::WatchTogether,
    },
    SidebarShortcut {
        key: "nav::settings",
        title: "Settings",
        icon: "icons/settings.svg",
        destination: Destination::Settings,
    },
];

pub fn is_sidebar_item_visible(id: &str, settings: &AppSettings) -> bool {
    let legacy = id.strip_prefix("nav::");
    !settings
        .hidden_sidebar_items
        .iter()
        .any(|hidden| hidden == id || Some(hidden.as_str()) == legacy)
}

pub fn ordered_home_hubs(hubs: &[Hub], settings: &AppSettings) -> Vec<Hub> {
    let mut order_map: HashMap<&str, usize> = HashMap::new();
    for (idx, id) in settings.home_section_order.iter().enumerate() {
        order_map.insert(id.as_str(), idx);
    }
    let mut out: Vec<Hub> = hubs
        .iter()
        .filter(|h| is_home_hub(h) && !h.items.is_empty())
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        let ia = home_section_id(a);
        let ib = home_section_id(b);
        match (order_map.get(ia.as_str()), order_map.get(ib.as_str())) {
            (Some(pa), Some(pb)) => pa.cmp(pb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => {
                let a_cw = ia == HOME_CONTINUE_WATCHING_ID;
                let b_cw = ib == HOME_CONTINUE_WATCHING_ID;
                b_cw.cmp(&a_cw)
            }
        }
    });
    out
}

pub fn visible_home_hubs(hubs: &[Hub], settings: &AppSettings) -> Vec<Hub> {
    ordered_home_hubs(hubs, settings)
        .into_iter()
        .filter(|h| {
            let id = home_section_id(h);
            !settings.hidden_home_sections.contains(&id)
        })
        .collect()
}

pub fn discover_hubs(hubs: &[Hub]) -> Vec<Hub> {
    hubs.iter()
        .filter(|h| !is_home_hub(h) && !h.items.is_empty())
        .cloned()
        .collect()
}

/// Resolve explicit server markers and safe chapter fallbacks using the same rules as Apple.
pub fn resolve_active_skip(
    pos_ms: i64,
    markers: &[MediaMarker],
    chapters: &[Chapter],
    duration_ms: i64,
    is_episode: bool,
    settings: &AppSettings,
    skipped: &HashSet<String>,
) -> Option<(String, ActiveSkipPrompt)> {
    crate::playback::skip_markers(chapters, markers, duration_ms, is_episode)
        .into_iter()
        .find_map(|m| {
            if pos_ms < m.start_ms || pos_ms >= m.end_ms {
                return None;
            }
            let key = format!("{:?}:{}:{}", m.kind, m.start_ms, m.source_end_ms);
            if skipped.contains(&key) {
                return None;
            }
            let (mode, label) = match m.kind {
                MarkerKind::Intro => (effective_skip_intro(settings), "Skip Intro"),
                MarkerKind::Recap => (effective_skip_recap(settings), "Skip Recap"),
                MarkerKind::Credits => (effective_skip_credits(settings), "Skip Credits"),
                MarkerKind::Commercial => (SkipMode::ShowButton, "Skip Commercials"),
                MarkerKind::OpeningChapter => (
                    if effective_skip_intro(settings) == SkipMode::Disabled
                        && effective_skip_recap(settings) == SkipMode::Disabled
                    {
                        SkipMode::Disabled
                    } else {
                        SkipMode::ShowButton
                    },
                    "Skip Opening",
                ),
            };
            (mode != SkipMode::Disabled).then(|| {
                (
                    key,
                    ActiveSkipPrompt {
                        label: label.into(),
                        target_ms: m.end_ms,
                        kind: m.kind,
                        mode,
                        auto_skip_countdown: None,
                    },
                )
            })
        })
}

pub use cinlum_core::VideoFit;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayerPanel {
    Settings,
    Zoom,
    Speed,
    Quality,
    Sync,
    Sleep,
    SubtitleStyle,
    SubtitleSearch,
    AudioOutput,
    Queue,
    Video,
    Shortcuts,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_supersedes_creation_and_tracks_the_reserved_relay() {
        let mut data = SecondaryData {
            room_request: Some(RoomRequest::Creating),
            ..Default::default()
        };
        assert!(data.creating_room() && data.pending_join().is_none());
        let destination = RoomJoin::new("K7M-Q2X", "https://saved.invalid");
        data.room_request = Some(RoomRequest::Joining {
            destination: destination.clone(),
            saved_relay: true,
        });
        assert!(!data.creating_room() && data.pending_join() == Some(&destination));
        let join = data.room_request.as_ref().unwrap();
        assert!(join.matches_row("K7MQ2X", None));
        assert!(join.matches_row("K7MQ2X", Some("https://saved.invalid")));
        assert!(!join.matches_row("K7MQ2X", Some("https://unsaved.invalid")));
        assert!(!join.matches_row("K7MQ2Y", None));
        let explicit = RoomRequest::Joining {
            destination,
            saved_relay: false,
        };
        assert!(!explicit.matches_row("K7MQ2X", None));
        data.room_request = None;
        assert!(!data.creating_room() && data.pending_join().is_none());
    }

    #[test]
    fn confirmed_room_deletion_survives_failed_history_and_recovers_on_retry() {
        let row = |relay: &str| RecentWatchRoom {
            code: "ABCDEF".into(),
            formatted_code: "ABC-DEF".into(),
            relay_url: Some(relay.into()),
            last_title: None,
            last_joined_epoch: 1,
        };
        let mut data = SecondaryData {
            wt_recent: vec![row("a"), row("b")],
            ..Default::default()
        };
        data.remove_room("ABCDEF", Some("a"));
        data.refresh_rooms(Err("busy"));
        assert!(data.room_history_failed);
        assert_eq!(data.wt_recent.len(), 1);
        assert_eq!(data.wt_recent[0].relay_url.as_deref(), Some("b"));
        data.refresh_rooms(Ok::<_, &str>(vec![row("c")]));
        assert!(!data.room_history_failed);
        assert_eq!(data.wt_recent[0].relay_url.as_deref(), Some("c"));
    }

    #[test]
    fn dvr_retains_only_failed_servers_and_clears_on_empty_success() {
        let row = |server: &str, title: &str| DvrRecording {
            id: "1".into(),
            server_id: server.into(),
            title: title.into(),
            channel_name: "A".into(),
            start_epoch: 0,
            end_epoch: 1,
            status: "Scheduled".into(),
            is_series_rule: false,
        };
        let mut data = SecondaryData::default();
        data.dvr.recordings = vec![row("a", "A"), row("b", "B"), row("c", "C")];
        data.refresh_dvr(Some(cinlum_core::DvrSchedule {
            recordings: vec![row("b", "new")],
            failed_server_ids: vec!["a".into()],
        }));
        assert_eq!(
            data.dvr
                .recordings
                .iter()
                .map(|r| (r.title.as_str(), data.dvr_stale(r)))
                .collect::<Vec<_>>(),
            [("new", false), ("A", true)]
        );
        data.refresh_dvr(None);
        assert_eq!(data.dvr.recordings.len(), 2);
        assert!(data.dvr.recordings.iter().all(|r| data.dvr_stale(r)));
        data.refresh_dvr(Some(Default::default()));
        assert!(data.dvr.recordings.is_empty() && !data.dvr_unavailable);
    }

    fn incomplete_person_view() -> PersonViewState {
        PersonViewState {
            detail: cinlum_core::PersonDetail {
                person: cinlum_core::PersonCredit {
                    id: "1".into(),
                    name: "Actor".into(),
                    role: None,
                    kind: "actor".into(),
                    thumb_url: None,
                },
                biography: Some("Biography".into()),
                birthday: None,
                birthplace: None,
                movies: vec![],
                shows: vec![],
                known_for: vec![],
                library_incomplete: true,
            },
            source_server: None,
            lookup_id: 0,
            loading: false,
            error: None,
        }
    }

    #[test]
    fn reopened_person_ignores_errors_from_the_previous_view() {
        let mut first = incomplete_person_view();
        assert!(first.begin_lookup(1));
        let mut reopened = incomplete_person_view();
        assert!(reopened.begin_lookup(2));
        reopened.finish_lookup(first.lookup_id, Err("old request failed".into()));
        assert!(reopened.loading && reopened.error.is_none());
        reopened.finish_lookup(2, Err("current request failed".into()));
        assert!(!reopened.loading);
        assert_eq!(reopened.error.as_deref(), Some("current request failed"));
    }

    #[test]
    fn reopened_person_keeps_newer_results_when_the_previous_view_finishes_last() {
        let mut first = incomplete_person_view();
        assert!(first.begin_lookup(1));
        let mut reopened = incomplete_person_view();
        assert!(reopened.begin_lookup(2));
        let mut current = reopened.detail.clone();
        current.biography = Some("Updated".into());
        reopened.finish_lookup(2, Ok(current));
        assert!(!reopened.loading && reopened.error.is_none());
        reopened.finish_lookup(first.lookup_id, Ok(first.detail));
        assert_eq!(reopened.detail.biography.as_deref(), Some("Updated"));
    }

    #[test]
    fn incomplete_person_lookup_preserves_biography_during_retry() {
        let mut view = incomplete_person_view();
        assert!(view.lookup_warning().is_some());
        assert!(!view.no_local_titles());
        assert!(view.begin_lookup(1));
        assert_eq!(view.detail.biography.as_deref(), Some("Biography"));
        assert!(!view.begin_lookup(2) && !view.no_local_titles());
        view.loading = false;
        view.detail.library_incomplete = false;
        assert!(view.no_local_titles() && !view.begin_lookup(2));
        view.detail.movies.push(search_item("movie"));
        assert!(!view.no_local_titles());
    }

    #[test]
    fn seerr_submission_survives_profile_and_service_round_trips() {
        use cinlum_core::MediaType::{Movie, Show};
        let mut settings = AppSettings {
            seerr_url: Some("https://a.invalid/".into()),
            seerr_api_key: Some("fixture".into()),
            ..Default::default()
        };
        let mut requests = SeerrRequests::for_settings(&settings);
        let first = requests.reserve("A", Movie, 42).unwrap();
        assert!(requests.reserve("B", Movie, 42).is_none());
        settings.seerr_api_key = Some("other".into());
        requests.update_settings(&settings);
        let other_account = requests.reserve("B", Movie, 42).unwrap();
        settings.seerr_api_key = Some("fixture".into());
        settings.seerr_url = Some("https://a.invalid/proxy".into());
        requests.update_settings(&settings);
        let other_service = requests.reserve("A", Movie, 42).unwrap();
        settings.seerr_url = Some("https://A.invalid:443".into());
        requests.update_settings(&settings);
        requests.finish(other_service, false);
        requests.finish(other_account, false);
        assert!(requests.submitting(Movie, 42));
        assert!(requests.reserve("B", Movie, 42).is_none());
        assert!(!requests.submitting(Show, 42));
        assert!(!requests.submitting(Movie, 43));
        requests.finish(first, false);
        assert!(requests.accepted.is_empty());
        assert!(requests.reserve("B", Movie, 42).is_some());
    }

    #[test]
    fn seerr_post_does_not_override_a_newer_authoritative_read() {
        use cinlum_core::MediaType::Movie;
        for status in [Some("Processing".to_owned()), Some("Available".to_owned())] {
            let mut requests = SeerrRequests::default();
            let post = requests.reserve("p", Movie, 42).unwrap();
            let read = requests.begin_read();
            requests.reconcile("p", Movie, 42, read, true, &mut status.clone());
            requests.finish(post, true);
            assert!(requests.accepted.is_empty());
            let mut actual = None;
            requests.reconcile("p", Movie, 42, read, false, &mut actual);
            assert_eq!(actual, status);
        }

        let mut requests = SeerrRequests::default();
        let post = requests.reserve("p", Movie, 42).unwrap();
        let read = requests.begin_read();
        requests.reconcile("p", Movie, 42, read, true, &mut None);
        requests.retain_catalog_statuses(&HashMap::new());
        requests.finish(post, true);
        assert_eq!(requests.accepted.len(), 1);
        let mut status = None;
        let lag = requests.begin_read();
        requests.reconcile("p", Movie, 42, lag, true, &mut status);
        assert_eq!(status.as_deref(), Some("Pending"));
        let confirmed = requests.begin_read();
        requests.reconcile(
            "p",
            Movie,
            42,
            confirmed,
            true,
            &mut Some("Processing".into()),
        );
        assert!(requests.accepted.is_empty());
        let removed = requests.begin_read();
        let mut status = None;
        requests.reconcile("p", Movie, 42, removed, true, &mut status);
        assert!(status.is_none());
    }

    #[test]
    fn seerr_acceptance_survives_eviction_only_for_the_submitted_profile_and_service() {
        use cinlum_core::MediaType::Movie;
        let mut settings = AppSettings {
            seerr_url: Some("https://a.invalid/".into()),
            seerr_api_key: Some("fixture".into()),
            ..Default::default()
        };
        let mut requests = SeerrRequests::for_settings(&settings);
        let post = requests.reserve("p", Movie, 42).unwrap();
        requests.retain_catalog_statuses(&HashMap::new());
        settings.seerr_url = Some("https://b.invalid".into());
        requests.update_settings(&settings);
        requests.finish(post, true);
        requests.retain_catalog_statuses(&HashMap::new());
        let read = requests.begin_read();
        let mut status = None;
        requests.reconcile("p", Movie, 42, read, true, &mut status);
        assert!(status.is_none());

        settings.seerr_url = Some("https://a.invalid".into());
        requests.update_settings(&settings);
        let mut view = CatalogViewState::new(
            serde_json::from_value(serde_json::json!({
                "id":"a","source":"Seerr","media_type":"Movie","title":"Movie",
                "external_ids":{"tmdb":"42"},"in_watchlist":false,"matched_local_items":[]
            }))
            .unwrap(),
        );
        let read = requests.begin_read();
        view.begin_lookup(read);
        view.loading = false;
        view.accept_lookup(view.detail.clone(), true, &requests);
        assert!(view.requestable_id(read, &requests, "p").is_none());
        assert_eq!(view.requestable_id(read, &requests, "other"), Some(42));
        requests.reconcile("p", Movie, 42, read, true, &mut status);
        assert_eq!(status.as_deref(), Some("Pending"));
        requests.retain_catalog_statuses(&HashMap::new());
        assert!(view.requestable_id(read, &requests, "p").is_none());

        let confirmed = requests.begin_read();
        requests.reconcile(
            "p",
            Movie,
            42,
            confirmed,
            true,
            &mut Some("Processing".into()),
        );
        assert!(requests.accepted.is_empty());
        assert!(view.requestable_id(read, &requests, "p").is_none());
        let cleared = requests.begin_read();
        requests.reconcile("p", Movie, 42, cleared, true, &mut None);
        assert_eq!(view.requestable_id(read, &requests, "p"), Some(42));
    }

    #[test]
    fn seerr_acceptance_expires_only_on_new_successful_lookup() {
        use cinlum_core::MediaType::Movie;
        let mut requests = SeerrRequests::default();
        let post = requests.reserve("p", Movie, 42).unwrap();
        let stale = requests.begin_read();
        requests.finish(post, true);
        let lag = requests.begin_read();
        let mut status = None;
        requests.reconcile("p", Movie, 42, lag, true, &mut status);
        assert_eq!(status.as_deref(), Some("Pending"));
        requests.accepted.values_mut().next().unwrap().expires = Instant::now();
        let failed = requests.begin_read();
        for (revision, fresh) in [(stale, true), (lag, true), (failed, false)] {
            let mut status = None;
            requests.reconcile("p", Movie, 42, revision, fresh, &mut status);
            assert_eq!(status.as_deref(), Some("Pending"));
        }
        let current = requests.begin_read();
        let mut status = None;
        requests.reconcile("p", Movie, 42, current, true, &mut status);
        assert!(status.is_none() && requests.accepted.is_empty());
    }

    #[test]
    fn accepted_seerr_request_survives_older_and_failed_lookups() {
        use cinlum_core::MediaType::{Movie, Show};
        let mut requests = SeerrRequests::default();
        let before = requests.begin_read();
        let post = requests.reserve("p", Movie, 42).unwrap();
        let during = requests.begin_read();
        requests.reconcile("p", Movie, 42, during, false, &mut None);
        requests.reconcile("other", Movie, 42, during, true, &mut None);
        requests.finish(post, true);
        let mut status = None;
        requests.reconcile("other", Movie, 42, before, true, &mut status);
        requests.reconcile("p", Show, 42, before, true, &mut status);
        assert!(status.is_none());
        requests.reconcile("p", Movie, 42, before, true, &mut status);
        assert_eq!(status.as_deref(), Some("Pending"));
        status = None;
        let failed = requests.begin_read();
        requests.reconcile("p", Movie, 42, failed, false, &mut status);
        assert_eq!(status.as_deref(), Some("Pending"));
        status = Some("Available".into());
        let discover = requests.begin_read();
        let seerr = requests.begin_read();
        requests.reconcile("p", Movie, 42, seerr, true, &mut status);
        assert_eq!(status.as_deref(), Some("Available"));
        for stale in [discover, before] {
            let mut older_status = None;
            requests.reconcile("p", Movie, 42, stale, true, &mut older_status);
            assert_eq!(older_status.as_deref(), Some("Available"));
        }
        let removed = requests.begin_read();
        let mut cleared = None;
        requests.reconcile("p", Movie, 42, removed, true, &mut cleared);
        assert!(cleared.is_none());
    }

    #[test]
    fn catalog_back_uses_newest_seerr_status_across_sources() {
        use cinlum_core::MediaType::{Movie, Show};
        let mut requests = SeerrRequests::for_settings(&AppSettings {
            seerr_url: Some("https://a.invalid".into()),
            seerr_api_key: Some("fixture".into()),
            ..Default::default()
        });
        let mut views = HashMap::new();
        for (key, source, tmdb) in [
            ("discover", "PlexDiscover", "042"),
            ("search", "Seerr", "42"),
        ] {
            let item = serde_json::from_value(serde_json::json!({
                "id":key,"source":source,"media_type":"Movie","title":"Movie",
                "external_ids":{"tmdb":tmdb},"in_watchlist":false,"matched_local_items":[]
            }))
            .unwrap();
            let mut view = CatalogViewState::new(item);
            let read = requests.begin_read();
            view.begin_lookup(read);
            let mut detail = view.detail.clone();
            detail.item.seerr_status = (key == "search").then(|| "Pending".into());
            requests.reconcile("p", Movie, 42, read, true, &mut detail.item.seerr_status);
            view.loading = false;
            view.accept_lookup(detail, true, &requests);
            if key == "discover" {
                assert_eq!(view.requestable_id(read, &requests, "p"), Some(42));
            }
            views.insert(key.to_owned(), view);
        }
        views.remove("search");
        requests.retain_catalog_statuses(&views);
        let back = &views["discover"];
        assert_eq!(back.requestable_id(1, &requests, "p"), None);
        assert_eq!(back.requestable_id(1, &requests, "other"), Some(42));
        for status in ["Processing", "Available"] {
            let read = requests.begin_read();
            requests.reconcile("p", Movie, 42, read, true, &mut Some(status.into()));
            requests.reconcile("p", Movie, 42, 1, true, &mut None);
            assert_eq!(back.requestable_id(1, &requests, "p"), None);
        }
        let read = requests.begin_read();
        requests.reconcile("p", Movie, 42, read, true, &mut None);
        requests.reconcile("p", Show, 42, read, true, &mut Some("Pending".into()));
        assert_eq!(back.requestable_id(1, &requests, "p"), Some(42));
        views.clear();
        requests.retain_catalog_statuses(&views);
        assert!(requests.known_status.is_empty());
    }

    #[test]
    fn catalog_request_needs_current_status_and_complete_local_lookup() {
        let mut settings = AppSettings {
            seerr_url: Some("https://a.invalid".into()),
            seerr_api_key: Some("fixture".into()),
            ..Default::default()
        };
        let mut requests = SeerrRequests::for_settings(&settings);
        let seed: CatalogItem = serde_json::from_value(serde_json::json!({
            "id":"a","source":"PlexDiscover","media_type":"Movie","title":"Movie",
            "external_ids":{"tmdb":"42"},"in_watchlist":true,"matched_local_items":[]
        }))
        .unwrap();
        let mut view = CatalogViewState::new(seed);
        view.detail.genres.push("Drama".into());
        let mut response = view.detail.clone();
        let complete = |view: &mut CatalogViewState,
                        id,
                        response,
                        local_complete,
                        requests: &SeerrRequests| {
            view.begin_lookup(id);
            assert!(view.requestable_id(id, requests, "p").is_none());
            view.loading = false;
            view.accept_lookup(response, local_complete, requests);
        };
        complete(&mut view, 1, response.clone(), true, &requests);
        assert_eq!(view.requestable_id(1, &requests, "p"), Some(42));
        let confirmed = settings.clone();
        settings.seerr_url = Some("https://b.invalid".into());
        assert!(!requests.matches_settings(&settings));
        requests.update_settings(&settings);
        assert!(!requests.matches_settings(&confirmed));
        assert!(view.requestable_id(1, &requests, "p").is_none());
        view.invalidate_lookup();
        assert!(view.lookup_id.is_none());
        view.begin_lookup(2);
        assert_eq!(view.detail.item.title, "Movie");
        assert_eq!(view.detail.genres, ["Drama"]);
        response.metadata_error = Some("Status unavailable".into());
        complete(&mut view, 2, response.clone(), true, &requests);
        assert!(view.lookup_complete && view.error.is_some());
        assert!(view.requestable_id(2, &requests, "p").is_none());
        response.metadata_error = None;
        response.item.seerr_status = Some("Available".into());
        complete(&mut view, 3, response.clone(), true, &requests);
        assert!(view.requestable_id(3, &requests, "p").is_none());
        response.item.seerr_status = None;
        complete(&mut view, 4, response.clone(), false, &requests);
        assert!(view.requestable_id(4, &requests, "p").is_none());
        complete(&mut view, 5, response, true, &requests);
        assert!(view.requestable_id(1, &requests, "p").is_none());
        assert_eq!(view.requestable_id(5, &requests, "p"), Some(42));
        view.detail.item.seerr_status = Some("Pending".into());
        assert!(view.requestable_id(5, &requests, "p").is_none());
    }

    #[test]
    fn changed_seerr_settings_retire_lookup_results() {
        let mut settings = AppSettings {
            seerr_url: Some("https://a.invalid".into()),
            ..Default::default()
        };
        let mut requests = SeerrRequests::for_settings(&settings);
        let original = requests.generation;
        let read = requests.begin_read();
        requests.reconcile(
            "p",
            cinlum_core::MediaType::Movie,
            42,
            read,
            true,
            &mut Some("Pending".into()),
        );
        assert!(!requests.update_settings(&settings));
        assert_eq!(requests.generation, original);
        assert_eq!(requests.known_status.len(), 1);
        settings.seerr_url = Some("https://b.invalid".into());
        assert!(requests.update_settings(&settings));
        assert_ne!(requests.generation, original);
        assert!(requests.known_status.is_empty());
        settings.seerr_url = Some("https://a.invalid".into());
        assert!(requests.update_settings(&settings));
        assert_ne!(requests.generation, original);
    }

    #[test]
    fn closing_or_replacing_a_form_retires_its_submit_callback() {
        let mut request = Refresh::default();
        let old = request.start(1);
        request.start(0);
        assert!(!request.finish(old));
        let current = request.start(1);
        assert!(!request.finish(old));
        assert!(request.loading());
        assert!(request.finish(current));
        assert!(!request.loading());
    }

    #[test]
    fn refresh_waits_for_every_current_response() {
        let mut refresh = Refresh::default();
        let old = refresh.start(1);
        let current = refresh.start(2);
        assert!(refresh.finish(current));
        assert!(!refresh.finish(old));
        assert!(refresh.loading());
        assert!(refresh.finish(current));
        assert!(!refresh.loading());
        assert!(!refresh.finish(current));
    }

    fn search_item(id: &str) -> MediaItem {
        serde_json::from_value(serde_json::json!({
            "id":id,"server_id":"s","server_name":"s","server_type":"Plex","media_type":"Movie",
            "title":id,"duration_ms":1000,"view_offset_ms":0,"is_watched":false,"is_favorite":false,
            "genres":[],"badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{},"alternate_copies":[]
        }))
        .unwrap()
    }

    #[test]
    fn queue_acknowledges_only_the_dispatched_entry_after_success() {
        let mut queue = VideoQueue::default();
        queue.enqueue(search_item("a"), false);
        let launch = VideoLaunch::queued(queue.next().unwrap().id, true, None);
        queue.enqueue(search_item("b"), true);
        assert!(!launch.was_removed(&queue));
        queue.activated(&launch);
        assert_eq!(queue.entries().len(), 1);
        assert_eq!(queue.next().unwrap().item.id, "b");
        let dispatched = queue.next().unwrap().id;
        queue.remove(dispatched);
        queue.enqueue(search_item("b"), false);
        queue.activated(&VideoLaunch::queued(dispatched, false, None));
        queue.activated(&VideoLaunch::Direct);
        assert_eq!(queue.entries().len(), 1);
        assert_ne!(queue.next().unwrap().id, dispatched);
    }

    #[test]
    fn removing_or_clearing_during_an_open_cancels_only_the_dispatched_entry() {
        for clear in [true, false] {
            let mut queue = VideoQueue::default();
            queue.enqueue(search_item("a"), false);
            let id = queue.entries()[0].id;
            let launch = VideoLaunch::queued(id, false, None);
            queue.enqueue(search_item("a"), true);
            queue.remove(queue.entries()[0].id);
            assert!(!launch.was_removed(&queue));
            if clear {
                queue.clear();
            } else {
                queue.remove(id);
            }
            queue.enqueue(search_item("a"), false);
            assert!(launch.was_removed(&queue));
            assert!(!VideoLaunch::Direct.was_removed(&queue));
            assert_ne!(queue.next().unwrap().id, id);
        }
    }

    #[test]
    fn failed_queue_entry_allows_session_successor_and_explicit_retry() {
        let mut queue = VideoQueue::default();
        queue.enqueue(search_item("a"), false);
        let launch = VideoLaunch::queued(queue.next().unwrap().id, true, None);
        queue.failed(queue.entries()[0].id, "Failed to open".into());
        queue.activated(&VideoLaunch::Direct);
        assert_eq!(queue.failure_message(), Some("Failed to open"));
        let successor = search_item("next episode");
        assert_eq!(
            launch.session_fallback(Some(&successor)).unwrap().0.id,
            successor.id
        );
        let explicit = VideoLaunch::queued(queue.entries()[0].id, false, None);
        assert!(explicit.session_fallback(Some(&successor)).is_none());
        assert!(
            VideoLaunch::Direct
                .session_fallback(Some(&successor))
                .is_none()
        );
        assert!(queue.next().is_none());
        assert_eq!(queue.entries().len(), 1);
        assert!(queue.entries()[0].failed);
        queue.enqueue(search_item("b"), false);
        assert_eq!(queue.next().unwrap().item.id, "b");
        queue.activated(&explicit);
        assert_eq!(queue.failure_message(), None);
        assert_eq!(queue.entries().len(), 1);
        assert_eq!(queue.next().unwrap().item.id, "b");
    }

    #[test]
    fn queue_failure_belongs_to_one_entry_even_with_duplicate_titles() {
        let mut queue = VideoQueue::default();
        for _ in 0..2 {
            queue.enqueue(search_item("a"), false);
        }
        let id = queue.entries()[1].id;
        queue.failed(id, "Failed".into());
        queue.activated(&VideoLaunch::queued(queue.entries()[0].id, false, None));
        assert_eq!(queue.failure_message(), Some("Failed"));
        queue.remove_server("s");
        assert_eq!(queue.failure_message(), None);
        queue.failed(id, "Late".into());
        assert_eq!(queue.failure_message(), None);
    }

    #[test]
    fn queue_orders_seasons_and_preserves_known_successors_for_partial_results() {
        let episode = |season, number| {
            let mut item = search_item(&format!("{season}-{number}"));
            item.media_type = cinlum_core::MediaType::Episode;
            item.parent_index_number = Some(season);
            item.index_number = Some(number);
            item
        };
        let mut next = None;
        let mut sparse = episode(1, 2);
        sparse.index_number = None;
        let mut partial = vec![sparse, episode(1, 3), episode(1, 1)];
        order_episode_queue(&mut partial, &episode(1, 2), &mut next);
        assert_eq!(partial[1].index_number, Some(2));
        assert_eq!(next.take().unwrap().id, "1-3");

        let mut queue = vec![episode(2, 1), episode(1, 2), episode(1, 1)];
        order_episode_queue(&mut queue, &episode(1, 1), &mut next);
        assert_eq!(next.as_ref().unwrap().id, "1-2");
        for mut partial in [
            vec![episode(1, 1)],
            vec![episode(1, 1), episode(1, 3)],
            vec![episode(1, 1), episode(2, 1)],
        ] {
            order_episode_queue(&mut partial, &episode(1, 1), &mut next);
            assert_eq!(next.as_ref().unwrap().id, "1-2");
            assert_eq!(partial[1].id, "1-2");
        }
        order_episode_queue(&mut queue, &episode(1, 2), &mut next);
        assert_eq!(next.unwrap().id, "2-1");

        for (mut desktop, expected) in [(vec![episode(1, 3)], "1-3"), (vec![], "1-4")] {
            let mut core = Some(episode(1, 4));
            order_episode_queue(&mut desktop, &episode(1, 2), &mut core);
            assert_eq!(desktop[1].id, expected);
            assert_eq!(core.unwrap().id, expected);
            assert_eq!(desktop.last().unwrap().id, "1-4");
        }

        let mut partial = vec![episode(1, 3), episode(1, 1)];
        let mut next = Some(episode(1, 3));
        order_episode_queue(&mut partial, &episode(1, 2), &mut next);
        assert_eq!(
            partial.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["1-1", "1-2", "1-3"]
        );
        assert_eq!(next.unwrap().id, "1-3");

        let mut sparse = episode(5, 6);
        sparse.parent_index_number = None;
        for mut desktop in [vec![], vec![sparse.clone(), episode(6, 1)]] {
            let mut core = Some(sparse.clone());
            order_episode_queue(&mut desktop, &episode(5, 5), &mut core);
            assert_eq!(desktop[1].id, "5-6");
            assert_eq!(desktop[1].parent_index_number, Some(5));
            assert_eq!(core.unwrap().id, "5-6");
        }

        let mut desktop = vec![episode(5, 3)];
        let mut adjacent = vec![episode(6, 1)];
        desktop[0].parent_index_number = None;
        adjacent[0].parent_index_number = None;
        fill_episode_season(&mut desktop, Some(5));
        fill_episode_season(&mut adjacent, Some(6));
        desktop.extend(adjacent);
        let mut core = Some(episode(5, 4));
        order_episode_queue(&mut desktop, &episode(5, 2), &mut core);
        assert_eq!(core.unwrap().id, "5-3");
        assert_eq!(
            desktop
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["5-2", "5-3", "5-4", "6-1"]
        );
    }

    #[test]
    fn shuffle_reports_failures_and_empty_results_separately() {
        use cinlum_core::MediaType;
        let mut artist = search_item("artist");
        artist.media_type = MediaType::Artist;
        let empty = shuffle_result(Some(vec![])).unwrap_err();
        assert_ne!(shuffle_result(None).unwrap_err(), empty);
        assert_eq!(
            shuffle_result(Some(vec![artist.clone()])).unwrap_err(),
            empty
        );
        let mut song = search_item("song");
        song.media_type = MediaType::Track;
        let first = shuffle_result(Some(vec![artist, song, search_item("next")])).unwrap();
        assert_eq!(first.id, "song");
    }

    #[test]
    fn download_visibility_uses_only_the_selected_album_copy() {
        use cinlum_core::MediaType;
        let mut view = DetailViewState::default();
        let mut item = search_item("a");
        item.media_type = MediaType::Artist;
        assert!(!view.can_download(&item));
        item.media_type = MediaType::Track;
        assert!(view.can_download(&item));
        let song = item.clone();
        item.media_type = MediaType::Album;
        view.detail = Some(MediaDetail {
            item: item.clone(),
            children: vec![song.clone()],
            versions: vec![],
            chapters: vec![],
            markers: vec![],
            cast: vec![],
            directors: vec![],
            extras: vec![],
            related: vec![],
            tracker_scores: vec![],
        });
        assert!(view.can_download(&item));
        item.server_id = "other".into();
        assert!(view.download_children(&item).is_none());
        let key = (item.server_id.clone(), item.id.clone());
        assert!(!view.cache_album_tracks(key.clone(), None));
        assert!(!view.cache_album_tracks(key.clone(), view.detail.clone()));
        assert!(
            view.download_children(&item).is_none(),
            "failed lookup must remain retryable"
        );
        let mut recovered = view.detail.clone().unwrap();
        recovered.item = item.clone();
        recovered.children.clear();
        assert!(view.cache_album_tracks(key.clone(), Some(recovered.clone())));
        assert!(!view.can_download(&item));
        assert!(view.download_children(&item).is_none());
        recovered.children = vec![search_item("not a track")];
        assert!(view.cache_album_tracks(key.clone(), Some(recovered.clone())));
        assert!(view.download_children(&item).is_none());
        recovered.children = vec![MediaItem {
            id: "alternate".into(),
            ..song
        }];
        assert!(view.cache_album_tracks(key, Some(recovered)));
        assert!(view.can_download(&item));
        assert_eq!(view.download_children(&item).unwrap()[0].id, "alternate");
        item.id = "different".into();
        assert!(!view.can_download(&item));
    }

    #[test]
    fn detail_visit_survives_retry_but_not_reopening_the_same_season() {
        let mut first = DetailViewState::default();
        let visit = first.visit.clone();
        let token = first.season_refresh.start(1);
        let mut reads = DetailReads::default();
        let _retry = reads.start((first.server_id.clone(), first.item_id.clone()));
        assert!(first.same_visit(&visit));
        let mut next = DetailViewState::default();
        assert_eq!(next.season_refresh.start(1), token);
        assert!(!(next.same_visit(&visit) && next.season_refresh.finish(token)));
        assert!(next.season_refresh.loading());
        let current = next.season_refresh.start(1);
        assert!(!next.season_refresh.finish(token));
        assert!(next.season_refresh.finish(current));
    }

    #[test]
    fn pending_watch_survives_failed_reads_only_for_the_same_owner_and_item() {
        let mut view = DetailViewState {
            item_id: "film".into(),
            ..Default::default()
        };
        let owner = Some(cinlum_core::ProgressOwner {
            profile_id: "p".into(),
            server_id: "s".into(),
            account: "a".into(),
        });
        let busy = || cinlum_core::CinlumError::Storage {
            message: "busy".into(),
        };
        view.request_pending_watch(owner.clone());
        assert!(view.waiting_for_watch_choice());
        view.read_pending_watch(owner.clone(), |_, _| Ok(Some(true)));
        view.read_pending_watch(owner.clone(), |_, _| Err(busy()));
        assert!(view.retry_pending_watch);
        assert!(!view.waiting_for_watch_choice());
        assert!(!view.watched_action(false).1);
        let reversal = cinlum_core::engine::WatchedChoice {
            request_id: "reverse".into(),
            owner: owner.clone().unwrap(),
            item_id: "film".into(),
            watched: false,
        };
        view.install_pending_choice(&reversal);
        let older = cinlum_core::engine::WatchedChoice {
            request_id: "initial".into(),
            ..reversal.clone()
        };
        view.settle_pending_watch(&older, false);
        assert!(!view.finish_pending_watch(Err(busy())));
        assert_eq!(view.watched_action(false), ("Unwatched · Pending", true));
        view.settle_pending_watch(&reversal, false);
        assert!(!view.waiting_for_watch_choice() && view.pending_watched.is_none());
        view.install_pending_choice(&older);
        view.settle_pending_watch(&reversal, true);
        assert!(view.pending_watched.is_none());
        view.install_pending_choice(&older);
        assert!(view.finish_pending_watch(Ok(None)));
        assert!(!view.retry_pending_watch && view.pending_watched.is_none());
        view.read_pending_watch(owner.clone(), |_, _| Ok(Some(true)));
        view.item_id = "other".into();
        view.read_pending_watch(owner.clone(), |_, _| Err(busy()));
        assert!(view.pending_watched.is_none());
        view.read_pending_watch(owner, |_, _| Ok(Some(false)));
        view.read_pending_watch(None, |_, _| unreachable!());
        assert!(view.pending_watched.is_none());
    }

    #[test]
    fn hidden_replay_preserves_season_edition_and_rows_until_replacement() {
        let mut view = DetailViewState {
            server_id: "s".into(),
            item_id: "show".into(),
            selected_season_id: Some("season-3".into()),
            episodes: vec![search_item("episode")],
            playback_chosen_by_user: true,
            selected_playback: Some(DetailPlaybackChoice {
                copy: media_copy_ref(&search_item("show")),
                version_id: Some("cut".into()),
                resolution: None,
                format: String::new(),
            }),
            ..Default::default()
        };
        let visit = view.visit.clone();
        let request = view.season_refresh.start(1);
        view.detail = Some(MediaDetail {
            item: search_item("show"),
            children: vec![],
            versions: vec![],
            chapters: vec![],
            markers: vec![],
            cast: vec![],
            directors: vec![],
            extras: vec![],
            related: vec![],
            tracker_scores: vec![],
        });
        view.defer_watched_refresh(false, true);
        assert!(!view.refresh_on_return && view.refresh_season_on_return);
        assert_eq!(view.detail.as_ref().unwrap().item.id, "show");
        view.defer_watched_refresh(true, false);
        assert!(view.refresh_on_return && view.refresh_season_on_return && view.same_visit(&visit));
        assert_eq!(view.detail.as_ref().unwrap().item.id, "show");
        assert_eq!(view.episodes[0].id, "episode");
        assert!(!view.season_refresh.finish(request));
        assert_eq!(view.selected_season_id.as_deref(), Some("season-3"));
        assert!(view.playback_chosen_by_user);
        assert_eq!(
            view.selected_playback.unwrap().version_id.as_deref(),
            Some("cut")
        );
    }

    #[test]
    fn replay_refreshes_only_the_selected_seasons_episodes_including_in_flight_reads() {
        let mut view = DetailViewState {
            server_id: "s".into(),
            item_id: "show".into(),
            selected_season_id: Some("season".into()),
            episodes: vec![search_item("episode")],
            ..Default::default()
        };
        assert!(view.replay_affects_season("s", "show"));
        assert!(view.replay_affects_season("s", "season"));
        assert!(!view.replay_affects_season("other", "show"));
        assert!(!view.replay_affects_season("other", "episode"));
        assert!(!view.replay_affects_season("s", "other-season-episode"));
        assert!(view.replay_affects_season("s", "episode"));
        let request = view.season_refresh.start(1);
        assert!(view.replay_affects_season("s", "episode"));
        view.episodes.clear();
        assert!(view.replay_affects_season("s", "show"));
        assert!(!view.replay_affects_season("s", "episode"));
        assert!(view.season_refresh.finish(request));
        view.select_season("s", "season");
        assert!(view.season_needs_retry(&[search_item("episode")]));
        assert!(!view.season_needs_retry(&[search_item("episode")]));
        view.season_refresh.start(1);
        assert!(!view.replay_affects_season("s", "other-season-episode"));
        assert!(!view.season_needs_retry(&[search_item("episode")]));
    }

    #[test]
    fn hero_tracks_selected_copy_and_requires_a_resolved_season_episode() {
        let mut view = DetailViewState::default();
        let mut item = search_item("a");
        item.view_offset_ms = 9_000;
        view.set_copy_versions(media_copy_ref(&search_item("b")), &[]);
        assert_eq!(view.playback_target(&item).unwrap().0.view_offset_ms, 0);
        view.copy_offsets.insert(("s".into(), "b".into()), 12_000);
        assert_eq!(
            view.playback_target(&item).unwrap().0.view_offset_ms,
            12_000
        );
        item.media_type = cinlum_core::MediaType::Show;
        view.selected_season_id = Some("s2".into());
        assert!(view.playback_target(&item).is_none());
        let mut first = search_item("s2e1");
        first.is_watched = true;
        view.episodes = vec![first, search_item("s2e2")];
        assert_eq!(view.playback_target(&item).unwrap().0.id, "s2e2");
        view.episodes[1].is_watched = true;
        assert_eq!(view.playback_target(&item).unwrap().0.id, "s2e1");
    }

    #[test]
    fn detail_revisit_and_retry_retire_earlier_responses_even_after_completion() {
        let mut reads = DetailReads::default();
        let key = ("s".into(), "a".into());
        let first = reads.start(key.clone());
        let b = reads.start(("s".into(), "b".into()));
        let current = reads.start(key.clone());
        assert!(!reads.is_current(&first) && !reads.is_current(&b));
        assert!(reads.is_current(&current));
        let retry = reads.start(key);
        assert!(reads.is_current(&retry));
        drop(retry);
        assert!(!reads.is_current(&current) && !reads.is_current(&first));
    }

    #[test]
    fn replay_keeps_visible_confirmation_until_a_new_read_succeeds() {
        let mut reads = DetailReads::default();
        let key = ("s".into(), "movie".into());
        let stale = reads.start(key.clone());
        let mut visible = search_item("movie");
        reads.confirm_watched(&mut visible, "s", "movie", true);
        reads.confirm_watched(&mut visible, "other", "movie", false);
        let fresh = reads.start(key);
        assert!(visible.is_watched);
        let mut metadata = search_item("movie");
        fresh.apply(&mut metadata);
        assert!(!metadata.is_watched);
        reads.confirm_watched(&mut visible, "s", "movie", false);
        let mut stale_response = search_item("movie");
        stale_response.is_watched = true;
        stale.apply(&mut stale_response);
        assert!(!stale_response.is_watched);
        assert!(!visible.is_watched);
    }

    #[test]
    fn confirmed_flags_update_only_older_matching_detail_reads() {
        let mut reads = DetailReads::default();
        let key = ("s".into(), "movie".into());
        let early = reads.start(key.clone());
        let other = reads.start(("other".into(), "movie".into()));
        let mut item = search_item("movie");
        reads.confirm(&item, Some(true), None);
        reads.confirm(&item, None, Some(true));
        let fresh = reads.start(key);
        fresh.apply(&mut item);
        other.apply(&mut item);
        assert!(!item.is_watched && !item.is_favorite);
        item.title = "Updated".into();
        early.apply(&mut item);
        assert!(item.is_watched && item.is_favorite);
        assert_eq!(item.title, "Updated");
        reads.confirm(&item, Some(false), None);
        early.apply(&mut item);
        assert!(!item.is_watched && item.is_favorite);
    }

    #[test]
    fn search_people_require_matching_server_and_nonempty_id() {
        let person = |id: &str| cinlum_core::PersonCredit {
            id: id.into(),
            name: "Alex".into(),
            role: None,
            kind: "actor".into(),
            thumb_url: None,
        };
        let key = |p: &cinlum_core::PersonCredit| person_detail_key(Some("a"), p);
        let mut credit = person("");
        credit.role = Some("Narrator".into());
        assert_ne!(key(&credit), key(&person("")));
        credit.id = "1".into();
        assert_eq!(key(&credit), key(&person("1")));
        assert_eq!(key(&credit), r#"Some("a"):1:Alex"#);
        let rows = SearchResults {
            people: ["1", "2", "1", "", ""].map(person).to_vec(),
            movies: vec![],
            shows: vec![],
            episodes: vec![],
            music: vec![],
            failed_servers: vec![],
        };
        let display = search_display([("a", &rows), ("b", &rows)].into_iter());
        assert_eq!(
            display
                .people
                .iter()
                .map(|(s, p)| (s.as_str(), p.id.as_str()))
                .collect::<Vec<_>>(),
            [
                ("a", "1"),
                ("a", "2"),
                ("a", ""),
                ("a", ""),
                ("b", "1"),
                ("b", "2"),
                ("b", ""),
                ("b", "")
            ]
        );
    }

    #[test]
    fn partial_search_preserves_bridging_aliases_in_every_section() {
        let mut a = search_item("a");
        a.external_ids.imdb = Some("tt1".into());
        let mut b = search_item("b");
        b.external_ids.tmdb = Some("1".into());
        let mut bridge = search_item("c");
        bridge.external_ids.imdb.clone_from(&a.external_ids.imdb);
        bridge.external_ids.tmdb.clone_from(&b.external_ids.tmdb);
        let rows = [a, b, bridge].map(|item| SearchResults {
            movies: vec![item.clone()],
            shows: vec![item.clone()],
            episodes: vec![item.clone()],
            music: vec![item],
            people: vec![],
            failed_servers: vec![],
        });
        for order in [[0, 2, 1], [1, 2, 0], [0, 1, 2]] {
            let mut raw = std::collections::BTreeMap::new();
            for index in order {
                raw.insert(index, &rows[index]);
                let display = search_display(raw.values().map(|&rows| ("server", rows)));
                for group in [
                    display.movies,
                    display.shows,
                    display.episodes,
                    display.music,
                ] {
                    assert_eq!(
                        group
                            .iter()
                            .map(|i| 1 + i.alternate_copies.len())
                            .sum::<usize>(),
                        raw.len()
                    );
                    if raw.len() == 3 {
                        assert_eq!(group.len(), 1);
                        assert_eq!(group[0].id, "a");
                    }
                }
            }
        }
    }

    fn host_room() -> WatchTogetherRoomState {
        serde_json::from_value(serde_json::json!({
            "room_code":"ABCDEF","formatted_code":"ABC-DEF","relay_name":"test","relay_url":"ws://test",
            "self_peer_id":"host","is_connected":true,"is_host":true,"can_control":true,
            "shared_control":false,"is_locked":false,"phase":"playing","playback_rate":1.0,
            "local_offset_ms":0,"current_duration_ms":0,"participants":[],"is_playing":true,"position_ms":0
        })).unwrap()
    }

    #[test]
    fn leaving_before_the_next_poll_releases_the_pending_queue_item() {
        let mut data = SecondaryData::default();
        let mut queue = VideoQueue::default();
        data.sync_room(&mut queue, Some(host_room()));
        queue.enqueue(search_item("queued"), false);
        let id = queue.next().unwrap().id;
        queue.activated(&VideoLaunch::queued(id, false, data.wt_state.as_ref()));
        assert!(queue.next().is_none());
        data.sync_room(&mut queue, None);
        assert!(data.wt_state.is_none());
        assert_eq!(queue.next().map(|entry| entry.id), Some(id));
    }

    #[test]
    fn queued_room_item_waits_for_relay_adoption() {
        let mut room = host_room();
        let mut queue = VideoQueue::default();
        let item = search_item("queued");
        queue.enqueue(item.clone(), false);
        let id = queue.next().unwrap().id;
        let launch = VideoLaunch::queued(id, false, Some(&room));
        queue.activated(&launch);
        queue.reconcile_room(Some(&room));
        assert!(queue.contains(id) && queue.next().is_none());
        queue.reconcile_room(None);
        assert_eq!(queue.next().unwrap().id, id);
        queue.activated(&launch);
        room.media_epoch += 1;
        room.cinlum_server_id = Some(item.server_id);
        room.cinlum_item_id = Some(item.id);
        queue.reconcile_room(Some(&room));
        assert!(!queue.contains(id));
    }

    #[test]
    fn host_can_advance_past_an_unshareable_queued_episode_only_on_next() {
        let mut episode = search_item("missing series");
        episode.media_type = cinlum_core::MediaType::Episode;
        let mut successor = episode.clone();
        successor.id = "next".into();
        successor.grandparent_title = Some("Series".into());
        for advance in [true, false] {
            let mut queue = VideoQueue::default();
            queue.enqueue(episode.clone(), false);
            let id = queue.next().unwrap().id;
            let mut room = host_room();
            let launch = VideoLaunch::queued(id, advance, Some(&room));
            assert!(launch.permits(Some(&room)));
            let error =
                RoomPublication::validate_replacement(Some(&room), None, &episode).unwrap_err();
            queue.failed(id, error.to_string());
            assert!(queue.next().is_none());
            assert!(queue.entries()[0].failed);
            let fallback = launch.session_fallback(Some(&successor));
            assert_eq!(fallback.is_some(), advance);
            if let Some((next, continuation)) = fallback {
                assert!(RoomPublication::validate_replacement(Some(&room), None, next).is_ok());
                assert!(continuation.permits(Some(&room)));
                assert!(continuation.session_fallback(Some(next)).is_none());
            }
            room.is_host = false;
            assert!(!launch.permits(Some(&room)));
            assert!(!VideoLaunch::Direct.permits(Some(&room)));
            room.is_host = true;
            room.can_control = false;
            assert!(!launch.permits(Some(&room)));
            assert!(!VideoLaunch::Direct.permits(Some(&room)));
        }
    }

    #[test]
    fn queued_open_and_successor_stay_in_the_initiating_room_or_solo_session() {
        let room = host_room();
        let next = search_item("next");
        for advance in [false, true] {
            let queued = VideoLaunch::queued(7, advance, Some(&room));
            let solo = VideoLaunch::queued(7, advance, None);
            for launch in std::iter::once(&queued).chain(
                queued
                    .session_fallback(Some(&next))
                    .as_ref()
                    .map(|(_, launch)| launch),
            ) {
                assert!(launch.permits(Some(&room)));
                assert!(!launch.permits(None));
                let mut other = room.clone();
                other.room_code = "NEW123".into();
                assert!(!launch.permits(Some(&other)));
                let mut changed = room.clone();
                changed.media_epoch += 1;
                assert!(!launch.permits(Some(&changed)));
                let mut rejoined = room.clone();
                rejoined.self_peer_id = "new-host".into();
                assert!(!launch.permits(Some(&rejoined)));
            }
            for launch in std::iter::once(&solo).chain(
                solo.session_fallback(Some(&next))
                    .as_ref()
                    .map(|(_, launch)| launch),
            ) {
                assert!(launch.permits(None));
                assert!(!launch.permits(Some(&room)));
            }
        }
    }

    #[test]
    fn play_together_does_not_follow_the_host_into_a_new_room_during_open() {
        let mut room = host_room();
        let launch = VideoLaunch::Together(RoomMedia::from_room(&room));
        room.position_ms += 1000;
        assert!(launch.permits(Some(&room)));
        assert!(!launch.permits(None));
        room.can_control = false;
        assert!(!launch.permits(Some(&room)));
        room.can_control = true;
        room.room_code = "NEW123".into();
        assert!(!launch.permits(Some(&room)));
        assert!(VideoLaunch::Direct.permits(Some(&room)));
        room.room_code = "ABCDEF".into();
        room.media_epoch += 1;
        assert!(!launch.permits(Some(&room)));
    }

    #[test]
    fn room_versions_only_accept_implicit_item_ids_for_empty_jellyfin_or_emby() {
        let mut item = search_item("movie");
        let explicit = [serde_json::from_value(
            serde_json::json!({"id":"cut","part_id":"cut","title":"Cut","streams":[]}),
        )
        .unwrap()];
        assert!(!RoomMedia::version_available(&item, &[], "movie"));
        for provider in [
            cinlum_core::ServerType::Jellyfin,
            cinlum_core::ServerType::Emby,
        ] {
            item.server_type = provider;
            assert!(RoomMedia::version_available(&item, &[], "movie"));
            assert!(!RoomMedia::version_available(&item, &[], "removed"));
            assert!(!RoomMedia::version_available(&item, &explicit, "movie"));
            assert!(RoomMedia::version_available(&item, &explicit, "cut"));
        }
    }

    #[test]
    fn room_search_requires_a_playable_unambiguous_match() {
        let item = |id: &str, title: &str| {
            serde_json::from_value::<MediaItem>(serde_json::json!({
            "id":id,"server_id":"s","server_name":"s","server_type":"Plex","media_type":"Episode",
            "grandparent_title":"Series","parent_index_number":1,"index_number":1,
            "title":title,"year":2011,"duration_ms":1000,"view_offset_ms":0,"is_watched":false,
            "is_favorite":false,"genres":[],"badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{},"alternate_copies":[]
        })).unwrap()
        };
        let mut room: WatchTogetherRoomState = serde_json::from_value(serde_json::json!({
            "room_code":"ABCDEF","formatted_code":"ABC-DEF","relay_name":"test","relay_url":"ws://test",
            "self_peer_id":"guest","is_connected":true,"is_host":false,"can_control":false,
            "shared_control":false,"is_locked":false,"phase":"playing","playback_rate":1.0,
            "local_offset_ms":0,"participants":[],"current_title":"Pilot","current_year":2011,
            "current_duration_ms":1000,"is_playing":true,"position_ms":0
        })).unwrap();
        let mut results = SearchResults {
            failed_servers: vec![],
            music: vec![],
            people: vec![],
            movies: vec![],
            episodes: vec![item("wrong", "Different"), item("right", "Pilot")],
            shows: vec![item("show", "Pilot")],
        };
        assert!(matching_room_item(&room, &results).is_none());
        room.current_kind = Some("episode".into());
        room.current_series_title = Some("Other".into());
        room.current_season = Some(1);
        room.current_episode = Some(1);
        assert!(matching_room_item(&room, &results).is_none());
        room.current_series_title = Some("Series".into());
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "right");
        room.current_episode = Some(2);
        assert!(matching_room_item(&room, &results).is_none());
        room.current_episode = Some(1);
        assert_eq!(RoomMedia::idle_match(true), "matched");
        assert_eq!(RoomMedia::idle_match(false), "unavailable");
        let mut direct = room.clone();
        direct.current_title = None;
        direct.cinlum_server_id = Some("s".into());
        direct.cinlum_item_id = Some("id".into());
        assert!(RoomMedia::available(&direct));
        direct.is_connected = false;
        assert!(!RoomMedia::available(&direct));
        direct.is_connected = true;
        direct.cinlum_item_id = None;
        assert!(!RoomMedia::available(&direct));
        assert!(RoomMedia::available(&room));
        let launch = RoomMedia::from_room(&room);
        assert!(RoomMedia::permits_launch(Some(&launch), Some(&room)));
        assert!(!RoomMedia::permits_launch(None, Some(&room)));
        assert!(!RoomMedia::permits_launch(Some(&launch), None));
        assert!(RoomMedia::permits_launch(None, None));
        room.can_control = true;
        assert!(RoomMedia::permits_transport(Some(&launch), Some(&room)));
        assert!(!RoomMedia::permits_transport(None, Some(&room)));
        assert!(!RoomMedia::permits_launch(None, Some(&room)));
        room.is_host = true;
        assert!(RoomMedia::permits_launch(None, Some(&room)));
        let mut offline = item("download", "Pilot");
        offline.grandparent_title = None;
        offline.subtitle = Some("Season 1".into());
        assert!(RoomPublication::validate_replacement(Some(&room), None, &offline).is_err());
        assert!(RoomPublication::validate_replacement(None, None, &offline).is_ok());
        assert!(
            RoomPublication::validate_replacement(Some(&room), Some(&launch), &offline).is_ok()
        );
        for provider in [
            cinlum_core::ServerType::Jellyfin,
            cinlum_core::ServerType::Emby,
        ] {
            offline.server_type = provider;
            offline.subtitle = Some("Series".into());
            assert!(RoomPublication::validate_replacement(Some(&room), None, &offline).is_ok());
            offline.subtitle = Some("   ".into());
            assert!(RoomPublication::validate_replacement(Some(&room), None, &offline).is_err());
        }
        let pending = RoomPublication::new(&room);
        let now = Instant::now();
        let pending = pending
            .attempt(now, Some(&room), |target| {
                assert_eq!(target, &launch);
                Ok::<_, ()>(false)
            })
            .unwrap()
            .unwrap();
        assert!(!pending.due(now));
        let later = now + std::time::Duration::from_secs(1);
        assert!(pending.due(later));
        assert!(
            pending
                .attempt(later, Some(&room), |_| Ok::<_, ()>(true))
                .unwrap()
                .is_none()
        );
        let stale = RoomPublication::new(&room);
        room.media_epoch += 1;
        assert!(
            stale
                .attempt::<()>(later, Some(&room), |_| panic!("stale publication"))
                .unwrap()
                .is_none()
        );
        room.media_epoch -= 1;
        assert!(
            RoomPublication::new(&room)
                .attempt(later, Some(&room), |_| Err(()))
                .is_err()
        );
        let demoted = RoomPublication::new(&room);
        room.is_host = false;
        assert!(
            demoted
                .attempt::<()>(later, Some(&room), |_| panic!("guest publication"))
                .unwrap()
                .is_none()
        );
        assert!(launch.is_current(Some(&room)));
        assert!(!launch.is_current(None));
        let mut changed = room.clone();
        changed.media_epoch += 1;
        assert!(!launch.is_current(Some(&changed)));
        assert!(!RoomMedia::permits_transport(Some(&launch), Some(&changed)));
        assert!(RoomMedia::permits_transport(Some(&launch), None));
        changed = room.clone();
        changed.relay_url = "ws://different".into();
        assert!(!launch.is_current(Some(&changed)));
        changed = room.clone();
        changed.cinlum_version_id = Some("other-cut".into());
        assert!(!launch.is_current(Some(&changed)));
        results.episodes.push(item("ambiguous", "Pilot"));
        assert!(matching_room_item(&room, &results).is_none());
        let ids = cinlum_core::ExternalIds {
            imdb: Some("tt123".into()),
            tmdb: None,
            tvdb: None,
            plex_guid: None,
        };
        room.current_external_ids = Some(ids.clone());
        results.episodes[1].external_ids = ids;
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "right");
        let mut movie = item("movie", "Pilot");
        movie.media_type = cinlum_core::MediaType::Movie;
        movie.external_ids.tmdb = Some("42".into());
        room.current_external_ids = Some(movie.external_ids.clone());
        results.episodes[1].external_ids = movie.external_ids.clone();
        results.movies.push(movie);
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "right");
        room.current_kind = Some("movie".into());
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "movie");
        room.current_kind = None;
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "right");
        let mut next = room.clone();
        next.position_ms += 300;
        assert!(!room_view_changed(Some(&room), Some(&next)));
        next.is_locked = true;
        assert!(room_view_changed(Some(&room), Some(&next)));
        results.episodes.clear();
        assert!(
            matching_room_item(&room, &results).is_none(),
            "Neither a series nor a movie with an identical title, year and TMDB ID is the requested episode"
        );
        room.current_external_ids = None;
        assert!(matching_room_item(&room, &results).is_none());
        room.current_series_title = None;
        room.current_season = None;
        room.current_episode = None;
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "movie");
        room.current_year = Some(2010);
        assert!(matching_room_item(&room, &results).is_none());
        room.current_year = None;
        assert!(matching_room_item(&room, &results).is_none());
        room.current_external_ids = Some(results.movies[0].external_ids.clone());
        assert_eq!(matching_room_item(&room, &results).unwrap().id, "movie");
    }

    #[test]
    fn replacing_catalog_with_local_detail_preserves_full_back_history() {
        let detail = |id: usize| Destination::MediaDetail {
            server_id: "server".into(),
            item_id: id.to_string(),
        };
        let mut history = NavigationHistory::default();
        for id in 0..25 {
            history.push(detail(id));
        }
        let mut current = Destination::Home;
        history.transition(
            &mut current,
            Destination::CatalogDetail {
                key: "catalog".into(),
            },
            HistoryMode::Record,
        );
        history.transition(&mut current, detail(100), HistoryMode::Preserve);
        let detail_view = DetailViewState {
            catalog_key: Some("catalog".into()),
            ..Default::default()
        };
        let payload = Arc::new("watchlist metadata");
        let mut catalogs = HashMap::from([("catalog".to_string(), payload.clone())]);
        let mut people: HashMap<String, ()> = HashMap::new();
        retain_navigation_views(
            &history,
            &current,
            detail_view.catalog_key.as_deref(),
            &mut people,
            &mut catalogs,
        );
        assert!(Arc::ptr_eq(&catalogs["catalog"], &payload));
        assert_eq!(current, detail(100));
        assert_eq!(history.iter().count(), 25);
        assert_eq!(history.iter().next(), Some(&detail(1)));
        assert_eq!(history.pop(), Some(Destination::Home));
        // A Back load also replaces the current detail without a temporary push.
        let back = history.pop().unwrap();
        history.transition(&mut current, back, HistoryMode::Preserve);
        assert_eq!(current, detail(24));
        assert_eq!(history.iter().count(), 23);
        assert_eq!(history.iter().next(), Some(&detail(1)));
    }

    #[test]
    fn repeated_detail_navigation_releases_unreachable_views_and_bounds_back_history() {
        let mut history = NavigationHistory::default();
        let mut people = HashMap::new();
        let mut catalogs = HashMap::new();
        let old_payload = Arc::new(());
        let old_weak = Arc::downgrade(&old_payload);
        people.insert("old-person".into(), old_payload);
        catalogs.insert("linked".into(), ());
        history.push(Destination::PersonDetail {
            key: "old-person".into(),
        });
        for id in 0..200 {
            history.push(Destination::MediaDetail {
                server_id: "server".into(),
                item_id: id.to_string(),
            });
        }
        people.insert("current-person".into(), Arc::new(()));
        let current = Destination::PersonDetail {
            key: "current-person".into(),
        };
        retain_navigation_views(
            &history,
            &current,
            Some("linked"),
            &mut people,
            &mut catalogs,
        );
        assert!(
            old_weak.upgrade().is_none(),
            "unreachable view data must be released"
        );
        assert!(people.contains_key("current-person"));
        assert!(
            catalogs.contains_key("linked"),
            "current media's watchlist state must survive"
        );
        assert_eq!(history.iter().count(), 25);
        for id in (175..200).rev() {
            assert_eq!(
                history.pop(),
                Some(Destination::MediaDetail {
                    server_id: "server".into(),
                    item_id: id.to_string()
                })
            );
        }
        assert!(history.pop().is_none());

        history.push(Destination::PersonDetail {
            key: "back-person".into(),
        });
        history.push(Destination::CatalogDetail {
            key: "back-catalog".into(),
        });
        people.insert("back-person".into(), Arc::new(()));
        catalogs.insert("back-catalog".into(), ());
        retain_navigation_views(
            &history,
            &current,
            Some("linked"),
            &mut people,
            &mut catalogs,
        );
        assert!(people.contains_key("back-person"));
        assert!(catalogs.contains_key("back-catalog"));
    }

    #[test]
    fn playback_preference_and_manual_library_choice_do_not_replace_details() {
        let copy = |id: &str, resolution: &str| cinlum_core::ServerCopyRef {
            server_id: "plex".into(),
            server_name: "Plex".into(),
            item_id: id.into(),
            library_title: Some(id.into()),
            resolution: Some(resolution.into()),
        };
        let mut view = DetailViewState {
            server_id: "plex".into(),
            item_id: "hd".into(),
            ..Default::default()
        };
        view.set_copy_versions(copy("hd", "1080"), &[]);
        view.set_copy_versions(copy("uhd", "4k"), &[]);
        assert_eq!(view.selected_playback.as_ref().unwrap().copy.item_id, "uhd");
        view.selected_playback = view
            .playback_choices
            .iter()
            .find(|c| c.copy.item_id == "hd")
            .cloned();
        view.playback_chosen_by_user = true;
        let hd_versions = vec![serde_json::from_value(serde_json::json!({
            "id":"hd-file", "part_id":"part", "title":"1080p", "video_resolution":"1080", "streams":[],
        })).unwrap()];
        view.set_copy_versions(copy("hd", "1080"), &hd_versions);
        view.set_copy_versions(copy("uhd", "4k"), &[]);
        let selected = view.selected_playback.as_ref().unwrap();
        assert_eq!(selected.copy.item_id, "hd");
        assert_eq!(selected.version_id.as_deref(), Some("hd-file"));
        let mut replacement = hd_versions;
        replacement[0].id = "replacement".into();
        view.set_copy_versions(copy("hd", "1080"), &replacement);
        assert_eq!(
            view.selected_playback
                .as_ref()
                .unwrap()
                .version_id
                .as_deref(),
            Some("replacement")
        );
        assert_eq!(
            (view.server_id.as_str(), view.item_id.as_str()),
            ("plex", "hd")
        );
        assert!(!view.is_loading);
    }

    #[test]
    fn sidebar_shortcuts_respect_current_and_legacy_visibility_settings() {
        let mut settings = AppSettings::default();
        for shortcut in MAIN_SIDEBAR_SHORTCUTS
            .iter()
            .chain(std::iter::once(&PLAYLISTS_SIDEBAR_SHORTCUT))
            .chain(MORE_SIDEBAR_SHORTCUTS)
        {
            assert!(!matches!(
                shortcut.destination,
                Destination::ServerControls { .. }
            ));
            assert!(is_sidebar_item_visible(shortcut.key, &settings));
            for key in [shortcut.key, shortcut.key.strip_prefix("nav::").unwrap()] {
                settings.hidden_sidebar_items = vec![key.to_string()];
                assert!(!is_sidebar_item_visible(shortcut.key, &settings));
                assert!(is_sidebar_item_visible("nav::unrelated", &settings));
            }
        }
    }

    #[test]
    fn replacement_keeps_cancelled_countdowns_only_for_the_same_title() {
        let original = search_item("episode");
        let cancelled = HashSet::from(["Intro:0:10000".into()]);
        let carry = |next: &MediaItem| replacement_cancellations(&original, next, &cancelled);
        assert_eq!(carry(&original), cancelled.clone());
        assert!(carry(&search_item("another")).is_empty());
        let mut other = original.clone();
        other.server_id = "another".into();
        assert!(carry(&other).is_empty());
        assert!(same_video_item(&original, &original));
        assert!(!same_video_item(&original, &other));
        assert!(!same_video_item(&original, &search_item("another")));
    }

    #[test]
    fn resolves_recap_and_opening_chapter_fallback() {
        let settings = AppSettings {
            skip_intro_mode: Some(SkipMode::AutoSkip),
            skip_recap_mode: Some(SkipMode::ShowButton),
            ..AppSettings::default()
        };

        let chapters = vec![
            Chapter {
                id: "c1".into(),
                title: "Previously On".into(),
                start_ms: 0,
                end_ms: 35_000,
                thumb_url: None,
            },
            Chapter {
                id: "c2".into(),
                title: "Intro".into(),
                start_ms: 35_000,
                end_ms: 120_000,
                thumb_url: None,
            },
        ];

        let skipped = HashSet::new();
        let (_, recap) =
            resolve_active_skip(10_000, &[], &chapters, 1_800_000, true, &settings, &skipped)
                .unwrap();
        assert_eq!(recap.label, "Skip Recap");
        assert_eq!(recap.mode, SkipMode::ShowButton);

        let (_, opening) =
            resolve_active_skip(50_000, &[], &chapters, 1_800_000, true, &settings, &skipped)
                .unwrap();
        assert_eq!(opening.label, "Skip Intro");
        assert_eq!(opening.mode, SkipMode::AutoSkip);
        let markers = [MediaMarker {
            kind: MarkerKind::Intro,
            start_ms: 10_000,
            end_ms: 40_000,
        }];
        let resolve = |duration, skips: &HashSet<String>| {
            resolve_active_skip(12_000, &markers, &[], duration, true, &settings, skips)
        };
        let (key, first) = resolve(30_000, &skipped).unwrap();
        let (corrected, second) = resolve(35_000, &skipped).unwrap();
        assert_eq!(key, corrected);
        assert_eq!((first.target_ms, second.target_ms), (30_000, 35_000));
        assert!(resolve(35_000, &HashSet::from([key])).is_none());
    }

    #[test]
    fn home_and_discover_hubs_are_cleanly_separated() {
        let make_hub = |id: &str, key: &str, title: &str| Hub {
            id: id.into(),
            title: title.into(),
            hub_key: key.into(),
            server_id: Some("s1".into()),
            items: vec![MediaItem {
                library_title: None,
                sort_title: None,
                id: "1".into(),
                server_id: "s1".into(),
                server_name: "Streaming".into(),
                server_type: cinlum_core::ServerType::Plex,
                media_type: cinlum_core::MediaType::Movie,
                title: "Item".into(),
                subtitle: None,
                summary: None,
                tagline: None,
                year: None,
                rating: None,
                audience_rating: None,
                content_rating: None,
                duration_ms: 1000,
                view_offset_ms: 0,
                is_watched: false,
                is_favorite: false,
                thumb_url: None,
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
                genres: vec![],
                badges: cinlum_core::MediaBadges {
                    resolution: None,
                    audio_codec: None,
                    audio_channels: None,
                    is_hdr: false,
                    is_dolby_vision: false,
                    is_atmos: false,
                },
                external_ids: cinlum_core::ExternalIds {
                    imdb: None,
                    tmdb: None,
                    tvdb: None,
                    plex_guid: None,
                },
                added_at: None,
                alternate_copies: vec![],
            }],
        };

        let hubs = vec![
            make_hub(
                "continue_watching",
                "/hubs/continueWatching",
                "Continue Watching",
            ),
            make_hub(
                "recent:s1:5",
                "/library/sections/5/recentlyAdded",
                "Recently Added in Filme 4K",
            ),
            make_hub(
                "seasonal:santa",
                "/hubs/promoted/santa",
                "Santa's Nice List",
            ),
        ];

        let settings = AppSettings::default();
        let home = visible_home_hubs(&hubs, &settings);
        let disc = discover_hubs(&hubs);
        assert_eq!(home.len(), 2);
        assert_eq!(disc.len(), 1);
        assert_eq!(disc[0].title, "Santa's Nice List");
    }
}

/// A new title normally autoplays. A quality change keeps the current state.
/// Explicit controls during preparation override either default.
#[derive(Default, Clone, Copy)]
pub struct TransitionTransport(Option<bool>);

impl TransitionTransport {
    pub fn set(&mut self, playing: bool) {
        self.0 = Some(playing);
    }

    pub fn playing(self, current: bool, new_title: bool) -> bool {
        self.0.unwrap_or(new_title || current)
    }
}

#[test]
fn transition_honors_pause_sleep_and_resume_on_success_and_failure() {
    let mut transport = TransitionTransport::default();
    assert!(transport.playing(false, true));
    assert!(!transport.playing(false, false));
    assert!(transport.playing(true, false));
    // Sleep or Pause while preparing. The same choice applies when
    // re-opening the original stream after a failed switch.
    transport.set(false);
    assert!(!transport.playing(true, false));
    assert!(!transport.playing(true, true));
    transport.set(true);
    assert!(transport.playing(false, false));
    assert!(transport.playing(false, true));
}
