use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
pub enum ServerType {
    Plex,
    Jellyfin,
    Emby,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct ServerConnection {
    pub id: String,
    pub name: String,
    pub server_type: ServerType,
    pub base_url: String,
    pub alternate_urls: Vec<String>,
    pub access_token: String,
    pub user_id: Option<String>,
    pub machine_id: String,
    pub is_owned: bool,
    pub is_online: bool,
    pub profile_id: String,
    /// Derived from the stored link. Ignored when adding a manual server.
    #[serde(default)]
    #[uniffi(default = false)]
    pub plex_linked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct DiscoveredServer {
    pub id: String,
    pub name: String,
    pub address: String,
    pub server_type: ServerType,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct PlexPinAuth {
    pub pin_id: i64,
    pub code: String,
    pub auth_url: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LinkedPlexAccount {
    pub id: String,
    pub account_name: String,
    pub member_id: String,
    pub member_name: String,
    pub server_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct QuickConnectState {
    pub secret: String,
    pub code: String,
    pub authenticated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct UserProfile {
    pub id: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub plex_home_uuid: Option<String>,
    pub is_pin_protected: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
pub enum MediaType {
    Movie,
    Show,
    Season,
    Episode,
    Artist,
    Album,
    Track,
    Collection,
    Playlist,
    Photo,
    PhotoAlbum,
    Clip,
    Folder,
    Channel,
    Unknown,
}

/// Only leaf videos can skip their details page. Explicit play and details
/// actions are independent of this preference.
#[uniffi::export]
pub fn play_selected_video(kind: MediaType, enabled: bool) -> bool {
    enabled
        && matches!(
            kind,
            MediaType::Movie | MediaType::Episode | MediaType::Clip
        )
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct ExternalIds {
    #[serde(default, deserialize_with = "ExternalIds::read_tmdb")]
    pub tmdb: Option<String>,
    pub tvdb: Option<String>,
    pub imdb: Option<String>,
    pub plex_guid: Option<String>,
}

impl ExternalIds {
    // Cached rows can predate normalization in the provider clients.
    fn read_tmdb<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
        Ok(Option::<String>::deserialize(input)?
            .as_deref()
            .map(Self::canonical_tmdb))
    }

    pub(crate) fn normalize_tmdb(&mut self) {
        self.tmdb = self.tmdb.as_deref().map(Self::canonical_tmdb);
    }

    // Providers sometimes pad decimal IDs. Preserve unrecognized values as
    // conflicting evidence rather than dropping them into title-only matching.
    pub(crate) fn canonical_tmdb(value: &str) -> String {
        match value.parse::<i64>() {
            Ok(id) if id > 0 => id.to_string(),
            _ => value.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaBadges {
    pub resolution: Option<String>,
    pub is_hdr: bool,
    pub is_dolby_vision: bool,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<String>,
    pub is_atmos: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct PersonCredit {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub kind: String,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct Chapter {
    pub id: String,
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum MarkerKind {
    Intro,
    Credits,
    Commercial,
    Recap,
    OpeningChapter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum SkipMode {
    Disabled,
    ShowButton,
    AutoSkip,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaMarker {
    pub kind: MarkerKind,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
    Lyrics,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaStream {
    pub id: String,
    pub index: i32,
    pub kind: StreamKind,
    pub codec: String,
    pub display_title: String,
    pub language: Option<String>,
    pub language_code: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_selected: bool,
    pub is_external: bool,
    pub external_url: Option<String>,
    pub bitrate: Option<i64>,
    pub channels: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaVersion {
    pub provider_index: Option<u32>,
    pub id: String,
    pub part_id: String,
    pub part_key: Option<String>,
    pub title: String,
    pub file_path: Option<String>,
    pub container: Option<String>,
    pub size_bytes: Option<i64>,
    pub bitrate: Option<i64>,
    pub video_resolution: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<i32>,
    pub streams: Vec<MediaStream>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaItem {
    #[serde(default)]
    pub library_title: Option<String>,
    pub id: String,
    pub server_id: String,
    pub server_name: String,
    pub server_type: ServerType,
    pub media_type: MediaType,
    pub title: String,
    /// Server ordering key, which can differ from the displayed title.
    #[serde(default)]
    pub sort_title: Option<String>,
    pub subtitle: Option<String>,
    pub summary: Option<String>,
    pub tagline: Option<String>,
    pub year: Option<i32>,
    pub content_rating: Option<String>,
    pub rating: Option<f64>,
    pub audience_rating: Option<f64>,
    pub duration_ms: i64,
    pub view_offset_ms: i64,
    pub is_watched: bool,
    pub is_favorite: bool,
    pub thumb_url: Option<String>,
    pub art_url: Option<String>,
    /// Separate artwork supplied by the server for square or portrait layouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub square_art_url: Option<String>,
    pub clear_logo_url: Option<String>,
    pub parent_id: Option<String>,
    pub parent_title: Option<String>,
    pub grandparent_id: Option<String>,
    pub grandparent_title: Option<String>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub child_count: Option<i32>,
    pub leaf_count: Option<i32>,
    pub viewed_leaf_count: Option<i32>,
    pub studio: Option<String>,
    pub genres: Vec<String>,
    pub badges: MediaBadges,
    pub external_ids: ExternalIds,
    pub added_at: Option<i64>,
    pub alternate_copies: Vec<ServerCopyRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct ServerCopyRef {
    #[serde(default)]
    pub library_title: Option<String>,
    pub server_id: String,
    pub server_name: String,
    pub item_id: String,
    pub resolution: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MediaDetail {
    pub item: MediaItem,
    pub versions: Vec<MediaVersion>,
    pub chapters: Vec<Chapter>,
    pub markers: Vec<MediaMarker>,
    pub cast: Vec<PersonCredit>,
    pub directors: Vec<PersonCredit>,
    pub extras: Vec<MediaItem>,
    pub related: Vec<MediaItem>,
    pub children: Vec<MediaItem>,
    pub tracker_scores: Vec<TrackerScore>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LibrarySection {
    pub id: String,
    pub server_id: String,
    pub server_name: String,
    pub server_type: ServerType,
    pub title: String,
    pub kind: LibraryKind,
    pub item_count: Option<i32>,
    pub art_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum LibraryKind {
    Movies,
    Shows,
    Music,
    HomeVideos,
    Photos,
    Collections,
    Playlists,
    Mixed,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct Hub {
    pub id: String,
    pub title: String,
    pub hub_key: String,
    pub server_id: Option<String>,
    pub items: Vec<MediaItem>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LibraryDiscovery {
    pub sections: Vec<LibrarySection>,
    pub complete: bool,
}

/// A server page, including the total after applying the current filters.
#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LibraryPage {
    pub items: Vec<MediaItem>,
    pub total_count: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LibraryQuery {
    pub server_id: String,
    pub library_id: String,
    pub sort_by: String,
    pub sort_descending: bool,
    pub unwatched_only: bool,
    pub favorites_only: bool,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub letter: Option<String>,
    pub folder_mode: bool,
    pub folder_id: Option<String>,
    pub offset: i32,
    pub limit: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum TranscodeQuality {
    Original,
    P1080Mbps20,
    P1080Mbps12,
    P1080Mbps8,
    P720Mbps4,
    P720Mbps2,
    P480Mbps1_5,
    P360Kbps720,
    P240Kbps320,
}

impl TranscodeQuality {
    pub fn max_bitrate_kbps(&self) -> Option<i32> {
        match self {
            Self::Original => None,
            Self::P1080Mbps20 => Some(20000),
            Self::P1080Mbps12 => Some(12000),
            Self::P1080Mbps8 => Some(8000),
            Self::P720Mbps4 => Some(4000),
            Self::P720Mbps2 => Some(2000),
            Self::P480Mbps1_5 => Some(1500),
            Self::P360Kbps720 => Some(720),
            Self::P240Kbps320 => Some(320),
        }
    }

    pub fn resolution(&self) -> Option<&'static str> {
        match self {
            Self::Original => None,
            Self::P1080Mbps20 | Self::P1080Mbps12 | Self::P1080Mbps8 => Some("1920x1080"),
            Self::P720Mbps4 | Self::P720Mbps2 => Some("1280x720"),
            Self::P480Mbps1_5 => Some("854x480"),
            Self::P360Kbps720 => Some("640x360"),
            Self::P240Kbps320 => Some("426x240"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum AudioQualityPreset {
    Original,
    Kbps320,
    Kbps192,
    Kbps128,
}

/// The same resolved episode/version used to construct the session. Offline
/// downloads can start without fetching metadata from the server.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PreparedPlayback {
    pub detail: Option<MediaDetail>,
    pub session: PlaybackSessionInfo,
}

/// Immutable history destination captured with the provider session. The
/// account digest distinguishes replacement users without storing credentials.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct ProgressOwner {
    pub profile_id: String,
    pub server_id: String,
    pub account: String,
}

impl From<&ServerConnection> for ProgressOwner {
    fn from(server: &ServerConnection) -> Self {
        Self {
            profile_id: server.profile_id.clone(),
            server_id: server.id.clone(),
            account: crate::storage::watch_account(server),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct PlaybackSessionInfo {
    pub stream_url: String,
    pub hls_stream_url: Option<String>,
    pub container: Option<String>,
    pub is_direct_play: bool,
    pub is_offline: bool,
    pub headers: Vec<KeyValue>,
    pub version_id: String,
    pub audio_streams: Vec<MediaStream>,
    pub subtitle_streams: Vec<MediaStream>,
    pub chapters: Vec<Chapter>,
    pub markers: Vec<MediaMarker>,
    pub resume_position_ms: i64,
    pub next_item: Option<MediaItem>,
    pub scrub_bif_url: Option<String>,
    #[serde(default)]
    pub progress_owner: Option<ProgressOwner>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct SubtitleSearchResult {
    pub id: String,
    pub title: String,
    pub language: String,
    pub codec: String,
    pub score: i32,
    pub hearing_impaired: bool,
    pub download_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LyricsLine {
    pub timestamp_ms: Option<i64>,
    pub text: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LiveTvTuner {
    pub server_id: String,
    pub lineup_id: String,
    pub dvr_key: Option<u64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LiveTvLineup {
    pub channels: Vec<LiveTvChannel>,
    pub failed_server_ids: Vec<String>,
    /// Present when the tuner list succeeded but one or more guides failed.
    /// Without a list, a failed server retains its entire cache.
    pub failed_dvr_keys: std::collections::HashMap<String, Vec<u64>>,
    /// Plex lineup identifiers remain available even for DVRs without numeric keys.
    pub failed_lineup_ids: std::collections::HashMap<String, Vec<String>>,
    /// Current tuners whose guide failed during a partial refresh.
    pub failed_tuners: Vec<LiveTvTuner>,
}

impl LiveTvLineup {
    pub fn retain_failed_channels(&mut self, cached: impl IntoIterator<Item = LiveTvChannel>) {
        self.channels.extend(cached.into_iter().filter(|row| {
            self.failed_dvr_keys.get(&row.server_id).map_or_else(
                || self.failed_server_ids.contains(&row.server_id),
                |keys| match &row.lineup_id {
                    Some(id) => self.failed_tuners.iter().any(|tuner| {
                        tuner.server_id == row.server_id
                            && tuner.lineup_id == *id
                            && tuner.dvr_key == row.dvr_key
                    }),
                    // Cached channels from before lineup IDs were recorded.
                    None => row.dvr_key.is_some_and(|key| keys.contains(&key)),
                },
            )
        }));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LiveTvChannel {
    pub id: String,
    pub server_id: String,
    pub server_name: String,
    pub number: String,
    pub call_sign: String,
    pub name: String,
    pub thumb_url: Option<String>,
    pub is_favorite: bool,
    pub current_program: Option<LiveTvProgram>,
    /// Plex DVR that supplied this lineup. Guide IDs are not tuner IDs.
    #[serde(default)]
    pub dvr_key: Option<u64>,
    #[serde(default)]
    pub lineup_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct LiveTvProgram {
    pub id: String,
    pub channel_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub summary: Option<String>,
    pub start_epoch: i64,
    pub end_epoch: i64,
    pub is_live: bool,
    pub is_new: bool,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct DvrRecording {
    pub id: String,
    pub server_id: String,
    pub title: String,
    pub channel_name: String,
    pub start_epoch: i64,
    pub end_epoch: i64,
    pub status: String,
    pub is_series_rule: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum CatalogSource {
    PlexDiscover,
    Trakt,
    MyAnimeList,
    AniList,
    Simkl,
    Seerr,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct CatalogItem {
    pub id: String,
    pub source: CatalogSource,
    pub media_type: MediaType,
    pub title: String,
    pub year: Option<i32>,
    pub summary: Option<String>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub rating: Option<f64>,
    pub external_ids: ExternalIds,
    pub in_watchlist: bool,
    pub seerr_status: Option<String>,
    pub matched_local_items: Vec<ServerCopyRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct CatalogRow {
    pub id: String,
    pub title: String,
    pub source: CatalogSource,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Default, Clone, uniffi::Record)]
pub struct ExploreResult {
    pub rows: Vec<CatalogRow>,
    pub configured: bool,
    pub failed_row_ids: Vec<String>,
}

#[derive(Debug, Default, Clone, uniffi::Record)]
pub struct DvrSchedule {
    pub recordings: Vec<DvrRecording>,
    pub failed_server_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct CatalogDetail {
    pub metadata_error: Option<String>,
    pub item: CatalogItem,
    pub genres: Vec<String>,
    pub cast: Vec<PersonCredit>,
    pub seasons: Vec<i32>,
    pub recommendations: Vec<CatalogItem>,
    pub local_items: Vec<MediaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct PersonDetail {
    pub person: PersonCredit,
    pub biography: Option<String>,
    pub birthday: Option<String>,
    pub birthplace: Option<String>,
    pub movies: Vec<MediaItem>,
    pub shows: Vec<MediaItem>,
    pub known_for: Vec<CatalogItem>,
    #[serde(default)]
    pub library_incomplete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct TrackerScore {
    pub source: String,
    pub value: String,
    pub normalized_percent: Option<i32>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct SeerrRequestPayload {
    pub tmdb_id: i64,
    pub media_type: MediaType,
    pub is_4k: bool,
    pub seasons: Vec<i32>,
    pub server_id: Option<i32>,
    pub profile_id: Option<i32>,
    pub root_folder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum DownloadStatus {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct DownloadItem {
    pub id: String,
    pub server_id: String,
    pub item_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub media_type: MediaType,
    pub thumb_url: Option<String>,
    pub status: DownloadStatus,
    pub progress: f64,
    pub downloaded_bytes: i64,
    pub total_bytes: i64,
    pub local_path: Option<String>,
    pub error_message: Option<String>,
    pub profile_id: String,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub progress_owner: Option<ProgressOwner>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct SyncRule {
    pub id: String,
    pub server_id: String,
    pub item_id: String,
    pub title: String,
    pub keep_unwatched_count: i32,
    pub include_specials: bool,
    pub profile_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct WatchTogetherParticipant {
    pub peer_id: String,
    pub display_name: String,
    pub client: String,
    pub is_host: bool,
    pub is_connected: bool,
    pub player_state: String,
    pub match_state: Option<String>,
    pub offset_ms: i64,
    pub is_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct WatchTogetherRoomState {
    pub room_code: String,
    pub formatted_code: String,
    pub relay_name: String,
    pub relay_url: String,
    pub self_peer_id: String,
    pub is_connected: bool,
    pub is_host: bool,
    pub can_control: bool,
    pub shared_control: bool,
    pub is_locked: bool,
    pub phase: String,
    pub playback_rate: f64,
    pub local_offset_ms: i64,
    pub rtt_ms: Option<i64>,
    pub participants: Vec<WatchTogetherParticipant>,
    #[serde(default)]
    pub media_epoch: i64,
    pub current_kind: Option<String>,
    pub current_series_title: Option<String>,
    pub current_season: Option<i32>,
    pub current_episode: Option<i32>,
    pub cinlum_version_id: Option<String>,
    pub current_title: Option<String>,
    pub current_year: Option<i32>,
    pub current_duration_ms: i64,
    pub current_external_ids: Option<ExternalIds>,
    pub cinlum_server_id: Option<String>,
    pub cinlum_item_id: Option<String>,
    pub is_playing: bool,
    pub position_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct WatchTogetherEvent {
    pub kind: String,
    pub peer_name: Option<String>,
    pub position_ms: Option<i64>,
    pub is_playing: Option<bool>,
    pub rate: Option<f64>,
    pub title: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct RecentWatchRoom {
    pub relay_url: Option<String>,
    pub code: String,
    pub formatted_code: String,
    pub last_title: Option<String>,
    pub last_joined_epoch: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MetadataEditFields {
    pub title: Option<String>,
    pub sort_title: Option<String>,
    pub summary: Option<String>,
    pub tagline: Option<String>,
    pub year: Option<i32>,
    pub content_rating: Option<String>,
    pub genres: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct MetadataEditPayload {
    pub title: String,
    pub sort_title: Option<String>,
    pub summary: Option<String>,
    pub tagline: Option<String>,
    pub year: Option<i32>,
    pub content_rating: Option<String>,
    pub genres: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
    Oled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum AudioChannelLimit {
    Auto,
    Surround51,
    Stereo,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct HotkeyBinding {
    pub action: String,
    pub key: String,
    pub modifiers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum VideoFit {
    Fit,
    Fill,
    Stretch,
}

/// Initial controls for a new playback session. Per-title sync and session restores
/// take precedence over these defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct PlaybackDefaults {
    pub zoom: f64,
    pub fit: VideoFit,
    pub speed: f64,
    pub volume: f64,
    pub audio_delay_ms: i32,
    pub subtitle_delay_ms: i32,
    pub subtitle_position: i32,
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub gamma: f64,
    pub mini_player_width: f64,
}

impl Default for PlaybackDefaults {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            fit: VideoFit::Fit,
            speed: 1.0,
            volume: 1.0,
            audio_delay_ms: 0,
            subtitle_delay_ms: 0,
            subtitle_position: 100,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            gamma: 0.0,
            mini_player_width: 400.0,
        }
    }
}

impl PlaybackDefaults {
    pub fn normalized(&self) -> Self {
        fn bounded(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        }
        Self {
            zoom: bounded(self.zoom, 0.5, 3.0, 1.0),
            fit: self.fit,
            speed: bounded(self.speed, 0.25, 3.0, 1.0),
            volume: bounded(self.volume, 0.0, 1.0, 1.0),
            audio_delay_ms: self.audio_delay_ms.clamp(-10_000, 10_000),
            subtitle_delay_ms: self.subtitle_delay_ms.clamp(-10_000, 10_000),
            subtitle_position: self.subtitle_position.clamp(0, 100),
            brightness: bounded(self.brightness, -100.0, 100.0, 0.0),
            contrast: bounded(self.contrast, -100.0, 100.0, 0.0),
            saturation: bounded(self.saturation, -100.0, 100.0, 0.0),
            gamma: bounded(self.gamma, -100.0, 100.0, 0.0),
            mini_player_width: bounded(self.mini_player_width, 240.0, 3840.0, 400.0),
        }
    }
}

/// Forward buffering target. Native byte limits still take precedence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum CacheAhead {
    ThirtySeconds,
    OneMinute,
    TwoMinutes,
    FiveMinutes,
    #[default]
    #[serde(other)]
    Automatic,
}

#[uniffi::export]
pub fn cache_ahead_seconds(target: CacheAhead) -> Option<i32> {
    match target {
        CacheAhead::Automatic => None,
        CacheAhead::ThirtySeconds => Some(30),
        CacheAhead::OneMinute => Some(60),
        CacheAhead::TwoMinutes => Some(120),
        CacheAhead::FiveMinutes => Some(300),
    }
}

/// Independent desktop rewind cache for previously played packets.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum CacheBehind {
    Off,
    Mib25,
    Mib128,
    Mib256,
    Mib512,
    #[default]
    #[serde(other)]
    Mib50,
}

impl CacheBehind {
    pub fn mib(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Mib25 => 25,
            Self::Mib50 => 50,
            Self::Mib128 => 128,
            Self::Mib256 => 256,
            Self::Mib512 => 512,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AppSettings {
    #[serde(default)]
    pub playback_defaults: PlaybackDefaults,
    pub theme_mode: ThemeMode,
    pub accent_hex: String,
    pub force_tv_mode: bool,
    pub corner_spotlight_backdrop: bool,
    pub language_code: String,
    #[serde(default)]
    #[uniffi(default = false)]
    pub play_on_video_select: bool,
    pub transcode_quality: TranscodeQuality,
    pub audio_quality: AudioQualityPreset,
    pub hdr_enabled: bool,
    #[serde(default)]
    pub cache_ahead: CacheAhead,
    #[serde(default)]
    pub cache_behind: CacheBehind,
    pub hardware_decoding: bool,
    pub refresh_rate_matching: bool,
    pub audio_passthrough: bool,
    pub audio_channel_limit: AudioChannelLimit,
    pub center_channel_boost: bool,
    pub loudness_normalization: bool,
    pub auto_play_next: bool,
    pub auto_skip_intro: bool,
    pub auto_skip_credits: bool,
    pub ambient_lighting: bool,
    pub shader_preset: String,
    pub subtitle_font_size: i32,
    pub subtitle_color_hex: String,
    pub subtitle_bg_opacity: f64,
    pub remember_tracks_per_title: bool,
    pub discord_rpc_enabled: bool,
    pub companion_remote_enabled: bool,
    pub companion_remote_port: u16,
    #[serde(default)]
    pub disabled_plex_timeline_proxies: Vec<String>,
    pub watch_together_relay_url: String,
    pub download_directory: String,
    pub dvr_target_library_id: Option<String>,
    pub trakt_client_id: Option<String>,
    pub trakt_token: Option<String>,
    pub simkl_token: Option<String>,
    pub mal_token: Option<String>,
    pub anilist_token: Option<String>,
    pub seerr_url: Option<String>,
    pub seerr_api_key: Option<String>,
    /// Explicit local consent for this exact unencrypted Seerr endpoint.
    #[serde(default)]
    pub seerr_http_allowed_url: Option<String>,
    pub mdblist_api_key: Option<String>,
    pub hotkeys: Vec<HotkeyBinding>,
    #[serde(default)]
    pub hidden_sidebar_items: Vec<String>,
    #[serde(default)]
    pub sidebar_library_order: Vec<String>,
    #[serde(default)]
    pub hidden_home_sections: Vec<String>,
    #[serde(default)]
    pub home_section_order: Vec<String>,
    #[serde(default)]
    pub skip_intro_mode: Option<SkipMode>,
    #[serde(default)]
    pub skip_recap_mode: Option<SkipMode>,
    #[serde(default)]
    pub skip_credits_mode: Option<SkipMode>,
    #[serde(default)]
    pub auto_skip_delay_seconds: Option<u16>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            playback_defaults: PlaybackDefaults::default(),
            theme_mode: ThemeMode::System,
            accent_hex: "#E5A00D".to_string(),
            force_tv_mode: false,
            corner_spotlight_backdrop: true,
            language_code: "en".to_string(),
            play_on_video_select: false,
            transcode_quality: TranscodeQuality::Original,
            audio_quality: AudioQualityPreset::Original,
            hdr_enabled: true,
            cache_ahead: CacheAhead::Automatic,
            cache_behind: CacheBehind::default(),
            hardware_decoding: true,
            refresh_rate_matching: false,
            audio_passthrough: false,
            audio_channel_limit: AudioChannelLimit::Auto,
            center_channel_boost: false,
            loudness_normalization: false,
            auto_play_next: true,
            auto_skip_intro: false,
            auto_skip_credits: false,
            ambient_lighting: false,
            shader_preset: "none".to_string(),
            subtitle_font_size: 42,
            subtitle_color_hex: "#FFFFFF".to_string(),
            subtitle_bg_opacity: 0.45,
            remember_tracks_per_title: true,
            discord_rpc_enabled: false,
            companion_remote_enabled: false,
            disabled_plex_timeline_proxies: Vec::new(),
            companion_remote_port: 48632,
            watch_together_relay_url: String::new(),
            download_directory: String::new(),
            dvr_target_library_id: None,
            trakt_client_id: None,
            trakt_token: None,
            simkl_token: None,
            mal_token: None,
            anilist_token: None,
            seerr_url: None,
            seerr_api_key: None,
            seerr_http_allowed_url: None,
            mdblist_api_key: None,
            hotkeys: default_hotkeys(),
            hidden_sidebar_items: vec![],
            sidebar_library_order: vec![],
            hidden_home_sections: vec![],
            home_section_order: vec![],
            skip_intro_mode: None,
            skip_recap_mode: None,
            skip_credits_mode: None,
            auto_skip_delay_seconds: None,
        }
    }
}

pub fn default_hotkeys() -> Vec<HotkeyBinding> {
    vec![
        HotkeyBinding {
            action: "play_pause".into(),
            key: "Space".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "seek_forward".into(),
            key: "Right".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "seek_backward".into(),
            key: "Left".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "volume_up".into(),
            key: "Up".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "volume_down".into(),
            key: "Down".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "mute".into(),
            key: "m".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "fullscreen".into(),
            key: "f".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "cycle_subtitles".into(),
            key: "s".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "cycle_audio".into(),
            key: "a".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "skip_marker".into(),
            key: "Enter".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "zoom_in".into(),
            key: "=".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "zoom_out".into(),
            key: "-".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "zoom_reset".into(),
            key: "0".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "speed_up".into(),
            key: "]".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "speed_down".into(),
            key: "[".into(),
            modifiers: vec![],
        },
        HotkeyBinding {
            action: "pip".into(),
            key: "p".into(),
            modifiers: vec![],
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum DeepLinkAction {
    Open {
        profile: Option<String>,
    },
    PlayItem {
        server_id: String,
        item_id: String,
        profile: Option<String>,
    },
    PlayByExternalId {
        media_type: MediaType,
        tmdb: Option<String>,
        tvdb: Option<String>,
        imdb: Option<String>,
        plex: Option<String>,
        mode: String,
        profile: Option<String>,
    },
    TuneLiveChannel {
        channel: String,
        server_id: Option<String>,
        start: String,
        profile: Option<String>,
    },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MediaCopySearch {
    pub matches: Vec<MediaItem>,
    pub complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct SearchResults {
    #[serde(default)]
    pub failed_servers: Vec<String>,
    pub movies: Vec<MediaItem>,
    pub shows: Vec<MediaItem>,
    pub episodes: Vec<MediaItem>,
    pub music: Vec<MediaItem>,
    pub people: Vec<PersonCredit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct ScopedTrackPref {
    pub item_key: String,
    pub audio_stream_id: Option<String>,
    pub subtitle_stream_id: Option<String>,
    pub audio_delay_ms: i32,
    pub subtitle_delay_ms: i32,
}

// ---- Plex Server Admin Models ----

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminActiveSession {
    /// None when Plex did not identify the player.
    #[serde(default)]
    pub current_client: Option<bool>,
    #[serde(default)]
    pub library_title: Option<String>,
    pub session_id: String,
    pub item_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub user_name: String,
    pub user_thumb: Option<String>,
    pub player_name: String,
    pub player_platform: String,
    pub player_state: String,
    pub view_offset_ms: i64,
    pub duration_ms: i64,
    pub is_transcoding: bool,
    pub video_decision: String,
    pub audio_decision: String,
    pub bandwidth_kbps: i64,
    pub location: String,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminActivity {
    pub uuid: String,
    pub title: String,
    pub subtitle: String,
    pub progress: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminHistoryEntry {
    pub history_id: String,
    pub item_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub media_type: String,
    pub user_name: String,
    pub viewed_at_epoch: i64,
    pub thumb_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminSectionAccess {
    pub section_id: i64,
    pub section_key: String,
    pub title: String,
    pub kind: String,
    pub is_shared: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminManagedUser {
    pub user_id: String,
    pub uuid: String,
    pub name: String,
    pub username: String,
    pub thumb_url: Option<String>,
    pub is_admin: bool,
    pub is_managed: bool,
    pub is_restricted: bool,
    pub is_pin_protected: bool,
    pub shared_server_id: Option<String>,
    pub all_libraries: bool,
    pub allow_sync: bool,
    pub allow_channels: bool,
    pub allow_tuners: bool,
    pub allow_camera_upload: bool,
    pub allow_subtitle_admin: bool,
    pub filter_movies: String,
    pub filter_television: String,
    pub filter_music: String,
    pub sections: Vec<AdminSectionAccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminUserAccessUpdate {
    pub shared_server_id: String,
    pub library_section_ids: Vec<i64>,
    pub allow_sync: bool,
    pub allow_channels: bool,
    pub allow_tuners: bool,
    pub allow_camera_upload: bool,
    pub allow_subtitle_admin: bool,
    pub filter_movies: String,
    pub filter_television: String,
    pub filter_music: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct AdminDashboardSnapshot {
    pub server_id: String,
    pub server_name: String,
    pub active_sessions: Vec<AdminActiveSession>,
    pub activities: Vec<AdminActivity>,
    #[serde(default)]
    pub activities_loaded: bool,
    pub recent_history: Vec<AdminHistoryEntry>,
    pub libraries: Vec<LibrarySection>,
    #[serde(default)]
    pub shareable_sections: Vec<AdminSectionAccess>,
    #[serde(default)]
    pub shareable_sections_loaded: bool,
    #[serde(default)]
    pub shared_servers_loaded: bool,
    pub users: Vec<AdminManagedUser>,
    pub total_history_count: i64,
    #[serde(default)]
    pub history_loaded: bool,
}

/// Per-server home data can be displayed as soon as that server responds.
#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct ServerHomeSnapshot {
    pub server: ServerConnection,
    pub libraries: Vec<LibrarySection>,
    pub hubs: Vec<Hub>,
    pub error: Option<String>,
}
