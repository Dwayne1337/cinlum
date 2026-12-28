use crate::clients::plex::item_actions::{
    MetadataScope, WatchlistAssociation, matches_watchlist_target,
};
use crate::clients::{explore::ExploreClient, jellyfin::JellyfinClient, plex::PlexClient};
use crate::error::{CinlumError, Result};
use crate::models::*;
use crate::services::{
    dedup, deep_links,
    discord::DiscordRpc,
    downloads::{DownloadManager, DownloadRequest, RetryMode},
    remote::CompanionRemoteService,
    watch_together::{PublicationTarget, WatchTogetherService},
};
use crate::storage::Storage;
use std::path::PathBuf;
use std::sync::Arc;

#[path = "plex_links.rs"]
mod plex_links;
pub use plex_links::PlexLink;

#[derive(Clone)]
struct ProfileContext {
    id: String,
    revision: u64,
}

enum SignInProvider {
    Plex,
    QuickConnect,
}

#[derive(Clone)]
struct QuickAttempt {
    profile: ProfileContext,
    attempt: u64,
    base_url: String,
    secret: String,
}

fn watchlist_member_key(token: &str) -> String {
    use sha2::{Digest, Sha256};
    crate::encoding::hex_lower(&Sha256::digest(token.as_bytes()))
}

fn changed_plex_match() -> CinlumError {
    CinlumError::InvalidInput {
        message: "The Plex match changed. Reopen the title before editing your Watchlist.".into(),
    }
}

fn cancelled_room_request() -> CinlumError {
    CinlumError::Auth {
        message: "The room request was cancelled.".into(),
    }
}

struct RoomRequest {
    generation: u64,
    profile: ProfileContext,
    relay: String,
    code: Option<String>,
}

#[derive(Default)]
struct ProfileSession {
    pending_room: Option<RoomRequest>,
    latest_room_request: Option<u64>,
    revision: u64,
    plex_attempt: u64,
    pending_plex_pin: Option<(i64, ProfileContext)>,
    quick_attempt: u64,
    pending_quick: Option<QuickAttempt>,
}

// Only preparations that overlap a provider write need to remember it after
// the SQLite row disappears. Dropping the request also retires its offset.
struct ResumeRead {
    owner: ProgressOwner,
    item: String,
    storage: Arc<Storage>,
    slot: Option<i64>,
}

impl ResumeRead {
    fn finish(&mut self) -> Option<i64> {
        if let Some(id) = self.slot.take()
            && let Ok(position) = self.storage.end_resume_read(id)
        {
            return position;
        }
        // A read-only or full database may still have a usable pending row.
        self.storage
            .pending_resume_position(&self.owner, &self.item)
            .ok()
            .flatten()
    }
}

impl Drop for ResumeRead {
    fn drop(&mut self) {
        if let Some(id) = self.slot.take() {
            let _ = self.storage.end_resume_read(id);
        }
    }
}

const PARTIAL_LIBRARIES: &str = "Some libraries could not be refreshed. Please try again.";

fn artwork_route(
    url: &url::Url,
    servers: Vec<ServerConnection>,
) -> Option<(ServerConnection, &str)> {
    servers
        .into_iter()
        .filter(|s| {
            s.server_type == ServerType::Plex
                && url
                    .query_pairs()
                    .any(|(key, value)| key == "X-Plex-Token" && value == s.access_token)
        })
        .filter_map(|server| {
            let path = std::iter::once(&server.base_url)
                .chain(server.alternate_urls.iter())
                .filter_map(|value| url::Url::parse(value).ok())
                .filter(|base| url.origin() == base.origin())
                .filter_map(|base| url.path().strip_prefix(base.path().trim_end_matches('/')))
                .filter(|path| path.starts_with('/'))
                .min_by_key(|path| path.len())?;
            Some((server, path))
        })
        // A shorter relative path means a more specific proxy mount.
        .min_by_key(|(_, path)| path.len())
}

fn next_episode(children: Vec<MediaItem>, current: i32) -> Option<MediaItem> {
    children
        .into_iter()
        .filter(|ep| {
            ep.media_type == MediaType::Episode
                && ep.index_number.is_some_and(|index| index > current)
        })
        .min_by_key(|ep| ep.index_number)
}

// A partial response can add or refresh sections, but cannot confirm removal.
fn omitted_sections(
    current: &[LibrarySection],
    cached: Vec<LibrarySection>,
) -> Vec<LibrarySection> {
    let mut ids: std::collections::HashSet<_> = current.iter().map(|s| s.id.clone()).collect();
    cached
        .into_iter()
        .filter(|s| ids.insert(s.id.clone()))
        .collect()
}

type HomeRefreshLocks = std::sync::Mutex<
    std::collections::HashMap<(String, String), std::sync::Weak<tokio::sync::Mutex<()>>>,
>;

/// A single-use report for clients that stage locally ahead of their network FIFO.
/// The caller cannot accidentally pair a checkpoint with another item's owner.
#[derive(uniffi::Object)]
pub struct PlaybackReport {
    pending: std::sync::Mutex<Option<PendingReport>>,
}

enum PendingReport {
    Progress {
        staged: Option<StagedProgress>,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    },
    Watched(WatchedChange),
}

/// A replacement Plex part cannot be refreshed within the old player session.
#[derive(Debug, thiserror::Error)]
pub enum PlaybackRefreshError {
    #[error(
        "The playing Plex edition or part has changed. Restart playback to load its subtitles."
    )]
    PartChanged,
    #[error(transparent)]
    Request(#[from] CinlumError),
}

/// A manual change can supersede only the checkpoint present at the button press.
pub struct WatchedChange {
    pub request_id: String,
    owner: ProgressOwner,
    item_id: String,
    watched: bool,
    pending: Option<i64>,
}

/// An account-scoped manual choice, distinct from the provider's last
/// confirmed state. A newer unsent choice may replace it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedChoice {
    pub request_id: String,
    pub owner: ProgressOwner,
    pub item_id: String,
    pub watched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchedReplay {
    Accepted(WatchedChoice),
    /// The provider accepted the change, but the journal is still pending.
    ReceiptFailed(WatchedChoice),
    Rejected(WatchedChoice),
}

/// Only the current request's durable journal entry can produce Queued.
/// The original delivery error remains available to clients using Result<()>.
#[derive(Debug)]
pub enum WatchedDelivery {
    Accepted,
    // Provider confirmed, but a missing durable receipt permits a resend.
    ReceiptFailed(CinlumError),
    Queued(CinlumError),
}

/// Owns the live delivery attempt. Dropping it leaves any unsent SQLite row
/// available to recovery, including on cancellation or queue shutdown.
pub struct StagedProgress {
    id: i64,
    path: PathBuf,
    claim: std::fs::File,
}

impl StagedProgress {
    pub fn id(&self) -> i64 {
        self.id
    }
}

impl Drop for StagedProgress {
    fn drop(&mut self) {
        // Row IDs are never reused. If cleanup is interrupted, the OS
        // releases the lock and replay can reclaim the abandoned row.
        let _ = self.claim.unlock();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[derive(uniffi::Object)]
pub struct CinlumEngine {
    storage: Arc<Storage>,
    plex: Arc<PlexClient>,
    jellyfin: JellyfinClient,
    explore: ExploreClient,
    downloads: DownloadManager,
    watch_together: WatchTogetherService,
    discord: DiscordRpc,
    remote: CompanionRemoteService,
    data_dir: PathBuf,
    home_refreshes: HomeRefreshLocks,
    watch_writes: tokio::sync::Mutex<()>,
    watched_replays: tokio::sync::broadcast::Sender<WatchedReplay>,
    profile_switch: tokio::sync::Mutex<()>,
    profile_session: std::sync::Mutex<ProfileSession>,
}

fn linked_plex_client(client: PlexClient, storage: &Arc<Storage>) -> Arc<PlexClient> {
    Arc::new(client.with_storage(Arc::clone(storage)))
}

#[uniffi::export(async_runtime = "tokio")]
impl CinlumEngine {
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Result<Arc<Self>> {
        let dir = PathBuf::from(&data_dir);
        std::fs::create_dir_all(&dir)?;
        let db_path = crate::storage::database_path(&dir);
        let storage = Arc::new(Storage::open(&db_path)?);
        let client_id = format!("cinlum-{}-{}", std::env::consts::OS, uuid::Uuid::new_v4());

        Ok(Arc::new(Self {
            downloads: DownloadManager::new(storage.clone()),
            plex: linked_plex_client(PlexClient::new(client_id.clone()), &storage),
            storage,
            jellyfin: JellyfinClient::new(client_id),
            explore: ExploreClient::new(),
            watch_together: WatchTogetherService::new(),
            discord: DiscordRpc::new(),
            remote: CompanionRemoteService::new(),
            data_dir: dir,
            home_refreshes: Default::default(),
            watch_writes: tokio::sync::Mutex::new(()),
            watched_replays: tokio::sync::broadcast::channel(64).0,
            profile_switch: tokio::sync::Mutex::new(()),
            profile_session: std::sync::Mutex::new(ProfileSession::default()),
        }))
    }

    // ---- Profiles ----

    /// Optional artwork recovery for the currently authenticated profile only.
    pub async fn resolve_image_fallback(&self, image_url: String) -> Result<Option<String>> {
        let profile = self.storage.active_profile()?;

        let Ok(url) = url::Url::parse(&image_url) else {
            return Ok(None);
        };
        let servers = self.storage.list_servers(&profile.id)?;
        let Some((server, relative)) = artwork_route(&url, servers) else {
            return Ok(None);
        };
        let path = if relative == "/photo/:/transcode" {
            url.query_pairs()
                .find(|(key, _)| key == "url")
                .map(|(_, value)| value.into_owned())
        } else {
            Some(relative.into())
        };
        let Some(path) = path else {
            return Ok(None);
        };
        let segments: Vec<_> = path.split('/').collect();
        if segments.len() < 5
            || segments[..3] != ["", "library", "metadata"]
            || !matches!(segments[4], "thumb" | "art")
            || segments[3].is_empty()
        {
            return Ok(None);
        }
        let server = self.ensure_reachable_server(server).await;
        if !server.is_online {
            return Ok(None);
        }
        let Some(token) = self.plex_session(&server)? else {
            return Ok(None);
        };
        self.plex
            .fallback_artwork(&server, segments[3], segments[4], &token)
            .await
    }

    pub fn list_profiles(&self) -> Result<Vec<UserProfile>> {
        self.storage.list_profiles()
    }

    pub fn active_profile(&self) -> Result<UserProfile> {
        self.storage.active_profile()
    }

    pub fn create_profile(
        &self,
        name: String,
        avatar_url: Option<String>,
        plex_home_uuid: Option<String>,
        pin: Option<String>,
    ) -> Result<UserProfile> {
        self.storage
            .create_profile(name, avatar_url, plex_home_uuid, pin)
    }

    pub fn switch_profile(&self, identifier: String, pin: Option<String>) -> Result<UserProfile> {
        let mut session = self.profile_session.lock().unwrap();
        let previous = self.storage.active_profile()?.id;
        let profile = self.storage.switch_profile(&identifier, pin.as_deref())?;
        if previous != profile.id {
            self.retire_profile_session(&mut session);
        }
        Ok(profile)
    }

    pub async fn switch_profile_authenticated(
        &self,
        identifier: String,
        pin: Option<String>,
    ) -> Result<UserProfile> {
        let _guard = self.profile_switch.lock().await;
        let active = self.active_profile()?;
        if active.id == identifier || active.name.eq_ignore_ascii_case(&identifier) {
            return Ok(active);
        }
        self.switch_profile(identifier, pin)
    }

    pub async fn admin_set_profile_pin(
        &self,
        server_id: String,
        profile_uuid: String,
        new_pin: Option<String>,
        current_pin: Option<String>,
    ) -> Result<()> {
        let _guard = self.profile_switch.lock().await;
        let server = self.admin_server(&server_id).await?;
        if new_pin
            .as_ref()
            .is_some_and(|pin| pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(CinlumError::InvalidInput {
                message: "A Plex PIN must contain exactly four digits.".into(),
            });
        }
        let (token, owner_uuid) = self.plex_owner(&server)?.ok_or_else(|| CinlumError::Auth {
            message: "Sign in to Plex first.".into(),
        })?;
        self.plex
            .set_home_pin(
                &token,
                &profile_uuid,
                new_pin.as_deref(),
                current_pin.as_deref(),
                profile_uuid == owner_uuid,
            )
            .await?;
        Ok(())
    }

    pub fn delete_profile(&self, profile_id: String) -> Result<()> {
        let mut session = self.profile_session.lock().unwrap();
        let previous = self.storage.active_profile().ok().map(|p| p.id);
        self.downloads.delete_profile(&profile_id)?;
        if previous != self.storage.active_profile().ok().map(|p| p.id) {
            self.retire_profile_session(&mut session);
        }
        Ok(())
    }

    // ---- Auth & Server Management ----

    pub async fn plex_start_pin_auth(&self) -> Result<PlexPinAuth> {
        let (context, attempt) = self.begin_sign_in(SignInProvider::Plex)?;
        let pin = self.plex.create_pin().await?;
        self.remember_plex_pin(pin.pin_id, context, attempt)?;
        Ok(pin)
    }

    pub async fn discover_local_jellyfin_servers(&self) -> Result<Vec<DiscoveredServer>> {
        self.jellyfin.discover_local_servers().await
    }

    pub async fn connect_jellyfin_or_emby(
        &self,
        base_url: String,
        username: String,
        password: String,
        server_type: ServerType,
    ) -> Result<ServerConnection> {
        let profile = self.profile_context()?;
        let conn = self
            .jellyfin
            .authenticate(&base_url, &username, &password, server_type, &profile.id)
            .await?;
        self.commit_sign_in(&profile, conn, None)
    }

    pub async fn jellyfin_start_quick_connect(
        &self,
        base_url: String,
    ) -> Result<QuickConnectState> {
        let (profile, attempt) = self.begin_sign_in(SignInProvider::QuickConnect)?;
        let state = self.jellyfin.initiate_quick_connect(&base_url).await?;
        let mut session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, &profile)?;
        if session.quick_attempt != attempt {
            return Err(Self::expired_quick());
        }
        session.pending_quick = Some(QuickAttempt {
            profile,
            attempt,
            base_url: base_url.trim_end_matches('/').into(),
            secret: state.secret.clone(),
        });
        Ok(state)
    }

    pub async fn jellyfin_poll_quick_connect(
        &self,
        base_url: String,
        secret: String,
    ) -> Result<Option<ServerConnection>> {
        let pending = {
            let session = self.profile_session.lock().unwrap();
            let pending = session
                .pending_quick
                .as_ref()
                .filter(|q| q.base_url == base_url.trim_end_matches('/') && q.secret == secret)
                .ok_or_else(Self::expired_quick)?;
            self.require_profile_context(&session, &pending.profile)?;
            pending.clone()
        };
        let result = self
            .jellyfin
            .poll_quick_connect_guarded(&pending.base_url, &secret, &pending.profile.id, || {
                let session = self.profile_session.lock().unwrap();
                self.require_profile_context(&session, &pending.profile)?;
                Self::require_quick(&session, pending.attempt)
            })
            .await?;
        result
            .map(|conn| self.commit_sign_in(&pending.profile, conn, Some(pending.attempt)))
            .transpose()
    }

    pub fn add_manual_server(&self, server: ServerConnection) -> Result<()> {
        self.storage.upsert_server(&server)
    }

    pub fn list_servers(&self) -> Result<Vec<ServerConnection>> {
        let profile = self.storage.active_profile()?;
        self.storage.list_servers(&profile.id)
    }

    pub fn remove_server(&self, server_id: String) -> Result<()> {
        self.storage.remove_server(&server_id)
    }

    // ---- Discover, Libraries, Search, Detail ----

    async fn ensure_reachable_server(&self, mut server: ServerConnection) -> ServerConnection {
        if server.server_type == ServerType::Plex {
            if let Some(url) = self.plex.resolve_working_url(&server).await {
                // A concurrent refresh may have added the working endpoint.
                // Never promote it into the older registration's address list.
                if url != server.base_url
                    && server.alternate_urls.contains(&url)
                    && !self.plex.requires_numeric_confirmation(&server, &url)
                {
                    let old = std::mem::replace(&mut server.base_url, url.clone());
                    let old_alternates = server.alternate_urls.clone();
                    server.alternate_urls.retain(|u| *u != url && *u != old);
                    server.alternate_urls.push(old.clone());
                    let _ = self
                        .storage
                        .update_server_route(&server, &old, &old_alternates);
                }
                server.is_online = true;
            } else {
                server.is_online = false;
            }
        }
        server
    }

    async fn media_server(&self, id: &str) -> Result<ServerConnection> {
        self.reachable_media_server(self.storage.get_server(id)?)
            .await
    }

    async fn reachable_media_server(&self, server: ServerConnection) -> Result<ServerConnection> {
        let server = self.ensure_reachable_server(server).await;
        if server.server_type == ServerType::Plex && !server.is_online {
            return Err(CinlumError::Network {
                message: format!("Could not verify a route to {}.", server.name),
            });
        }
        Ok(server)
    }

    pub fn get_cached_home(&self) -> Result<Vec<ServerHomeSnapshot>> {
        Ok(self
            .list_servers()?
            .iter()
            .filter_map(|s| {
                let mut cached = self
                    .storage
                    .cached_home_for_profile(&s.id, &s.profile_id)
                    .ok()
                    .flatten()?;
                if cached.server.profile_id != s.profile_id
                    || cached.server.access_token != s.access_token
                {
                    return None;
                }
                cached.server = s.clone(); // Stored content is not proof of connectivity.
                Some(cached)
            })
            .collect())
    }

    pub async fn get_server_home(&self, server_id: String) -> Result<ServerHomeSnapshot> {
        self.home_for_server(self.storage.get_server(&server_id)?)
            .await
    }
}

impl CinlumEngine {
    /// Cached sections remain useful for matches, but cannot prove absence.
    /// Unrelated Home feed failures do not affect library discovery.
    pub async fn get_libraries_with_completion(&self) -> Result<(Vec<LibrarySection>, bool)> {
        use futures_util::{StreamExt, stream};
        let results = stream::iter(self.list_servers()?)
            .map(|s| self.discover_sections(s))
            .buffered(8)
            .collect::<Vec<_>>()
            .await;
        let mut sections = Vec::new();
        let mut complete = true;
        for result in results {
            match result {
                Ok((libraries, loaded)) => {
                    complete &= loaded;
                    sections.extend(libraries);
                }
                Err(_) => complete = false,
            }
        }
        Ok((sections, complete))
    }

    fn discovery_sources(&self) -> Result<(AppSettings, Vec<ServerConnection>)> {
        let id = self.storage.active_profile()?.id;
        Ok((
            self.storage.get_settings(&id)?,
            self.storage.list_servers(&id)?,
        ))
    }

    fn home_refresh_lock(&self, server: &ServerConnection) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.home_refreshes.lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() > 0);
        let slot = locks
            .entry((server.profile_id.clone(), server.id.clone()))
            .or_default();
        slot.upgrade().unwrap_or_else(|| {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            *slot = Arc::downgrade(&lock);
            lock
        })
    }

    fn home_snapshot(&self, server: &ServerConnection) -> Result<ServerHomeSnapshot> {
        let cached = self
            .storage
            .cached_home_for_profile(&server.id, &server.profile_id)?;
        Ok(Storage::home_for_connection(server, cached))
    }

    async fn library_sections(
        &self,
        server: &ServerConnection,
    ) -> Result<(Vec<LibrarySection>, bool)> {
        let (mut sections, complete) = match server.server_type {
            ServerType::Plex => self.plex.get_libraries_with_completion(server).await?,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_libraries_with_completion(server).await?
            }
        };
        let received = sections.len();
        let mut ids = std::collections::HashSet::new();
        sections.retain(|section| !section.id.trim().is_empty() && ids.insert(section.id.clone()));
        let complete = complete && sections.len() == received;
        Ok((sections, complete))
    }

    async fn discover_sections(
        &self,
        server: ServerConnection,
    ) -> Result<(Vec<LibrarySection>, bool)> {
        // Discovery never waits for a Home feed or publishes over an in-flight
        // refresh. Read the cache after the request so partial results can use
        // the most recently published sections for this account.
        let refresh = self.home_refresh_lock(&server);
        let write = refresh.try_lock().ok();
        let ticket = write
            .as_ref()
            .and_then(|_| self.storage.begin_home_refresh().ok());
        let server = self.ensure_reachable_server(server).await;
        let live = if server.server_type == ServerType::Plex && !server.is_online {
            None
        } else {
            self.library_sections(&server).await.ok()
        };
        let Some((mut sections, complete)) = live else {
            return Ok((self.home_snapshot(&server)?.libraries, false));
        };
        if let Some(ticket) = ticket {
            let saved = self.storage.merge_home(&server, ticket, |mut home| {
                if complete {
                    if home.error.as_deref() == Some(PARTIAL_LIBRARIES) {
                        home.error = None;
                    }
                    let current: std::collections::HashSet<_> = sections
                        .iter()
                        .map(|s| format!("recent_library:{}:{}", server.id, s.id))
                        .collect();
                    home.hubs.retain(|h| {
                        !h.hub_key.starts_with("recent_library:") || current.contains(&h.id)
                    });
                }
                let retained = if complete {
                    vec![]
                } else {
                    omitted_sections(&sections, home.libraries)
                };
                home.libraries = sections.clone();
                home.libraries.extend(retained);
                home
            });
            if let Ok(home) = saved {
                return Ok((home.libraries, complete));
            }
        }
        // Unavailable storage cannot turn a successful provider read into a failure.
        if !complete && let Ok(home) = self.home_snapshot(&server) {
            sections.extend(omitted_sections(&sections, home.libraries));
        }
        Ok((sections, complete))
    }

    async fn home_for_server(&self, server: ServerConnection) -> Result<ServerHomeSnapshot> {
        let refresh = self.home_refresh_lock(&server);
        let _guard = refresh.lock().await;
        let ticket = self.storage.begin_home_refresh();
        let server = self.ensure_reachable_server(server).await;
        if server.server_type == ServerType::Plex && !server.is_online {
            let mut home = self.home_snapshot(&server)?;
            home.error = Some(format!(
                "{} is offline or unreachable. Showing saved library content.",
                server.name
            ));
            return Ok(home);
        }
        let (libraries, hubs) = match server.server_type {
            ServerType::Plex => {
                let (libraries, hubs) =
                    tokio::join!(self.library_sections(&server), self.plex.get_hubs(&server));
                (libraries, hubs.map(|hubs| (hubs, None)))
            }
            ServerType::Jellyfin | ServerType::Emby => {
                let (libraries, refresh) = tokio::join!(
                    self.library_sections(&server),
                    self.jellyfin.get_hubs(&server)
                );
                (libraries, refresh.map(|feed| (feed.hubs, feed.failed_feed)))
            }
        };
        let online = if server.server_type == ServerType::Plex {
            server.is_online
        } else {
            libraries.is_ok() || hubs.is_ok()
        };
        let results = if let Ok((sections, _)) = &libraries {
            use futures_util::{StreamExt, stream};
            let connection = &server;
            stream::iter(sections.clone())
                .map(move |library| async move {
                    let result = match connection.server_type {
                        ServerType::Plex => {
                            self.plex
                                .get_library_recently_added(connection, &library)
                                .await
                        }
                        ServerType::Jellyfin | ServerType::Emby => {
                            self.jellyfin
                                .get_library_recently_added(connection, &library)
                                .await
                        }
                    };
                    (library, result)
                })
                .buffered(4)
                .collect::<Vec<_>>()
                .await
        } else {
            vec![]
        };
        let merge = |mut home: ServerHomeSnapshot| {
            home.server.is_online = online;
            let mut feed_error = None;
            let hubs = hubs.map(|(mut hubs, failed_feed)| {
                if let Some((key, error)) = failed_feed {
                    feed_error = Some(error);
                    if let Some(cached) = home.hubs.iter().find(|h| h.hub_key == key) {
                        if key == "continue_watching" {
                            hubs.insert(0, cached.clone());
                        } else {
                            hubs.push(cached.clone());
                        }
                    }
                }
                hubs
            });
            let libraries_loaded = libraries.is_ok();
            let mut retained_sections = Vec::new();
            let cached_library_hubs: Vec<_> = home
                .hubs
                .iter()
                .filter(|h| h.hub_key.starts_with("recent_library:"))
                .cloned()
                .collect();
            // Section discovery can recover independently. Only its dedicated
            // warning is cleared there, so a failed feed must take priority.
            home.error = hubs
                .as_ref()
                .err()
                .or(feed_error.as_ref())
                .map(ToString::to_string);
            let partial_libraries = !matches!(libraries, Ok((_, true)));
            if let Ok((sections, complete)) = libraries {
                if !complete {
                    retained_sections = omitted_sections(&sections, home.libraries);
                }
                home.libraries = sections;
            }
            if let Ok(hubs) = hubs {
                home.hubs = hubs;
            }
            if libraries_loaded {
                // Keep each library independently configurable, including empty libraries.
                home.hubs.retain(|h| {
                    !h.hub_key.starts_with("recent_library:")
                        && !(h.id.contains(":home.") && h.id.ends_with(".recent"))
                });
                for (library, result) in results {
                    match result {
                        Ok(hub) => home.hubs.push(hub),
                        Err(_) => {
                            let id = format!("recent_library:{}:{}", server.id, library.id);
                            let hub = cached_library_hubs
                                .iter()
                                .find(|h| h.id == id)
                                .cloned()
                                .unwrap_or(Hub {
                                    id: id.clone(),
                                    title: format!(
                                        "Recently Added · {} — {}",
                                        server.name, library.title
                                    ),
                                    hub_key: id,
                                    server_id: Some(server.id.clone()),
                                    items: vec![],
                                });
                            home.hubs.push(hub);
                            if home.error.is_none() {
                                home.error = Some(format!(
                                    "Recently added items from '{}' could not be refreshed. Try again when the library is available.",
                                    library.title
                                ));
                            }
                        }
                    }
                }
                for section in retained_sections {
                    let id = format!("recent_library:{}:{}", server.id, section.id);
                    if let Some(hub) = cached_library_hubs.iter().find(|h| h.id == id) {
                        home.hubs.push(hub.clone());
                    }
                    home.libraries.push(section);
                }
            } else {
                for hub in cached_library_hubs {
                    if !home.hubs.iter().any(|h| h.id == hub.id) {
                        home.hubs.push(hub);
                    }
                }
            }
            // Section-only discovery can clear this warning, but cannot repair
            // a failed feed. Give any feed error priority in the cached banner.
            if partial_libraries && home.error.is_none() {
                home.error = Some(PARTIAL_LIBRARIES.into());
            }
            home
        };
        if online {
            self.storage.merge_home(&server, ticket?, merge)
        } else {
            Ok(merge(self.home_snapshot(&server)?))
        }
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl CinlumEngine {
    pub async fn get_library_discovery(&self) -> Result<LibraryDiscovery> {
        let (sections, complete) = self.get_libraries_with_completion().await?;
        Ok(LibraryDiscovery { sections, complete })
    }

    pub async fn get_libraries(&self) -> Result<Vec<LibrarySection>> {
        self.get_libraries_with_completion()
            .await
            .map(|(libraries, _)| libraries)
    }

    pub async fn get_discover_hubs(&self) -> Result<Vec<Hub>> {
        use futures_util::{StreamExt, stream};
        let results = stream::iter(self.list_servers()?)
            .map(|s| self.home_for_server(s))
            .buffered(8)
            .collect::<Vec<_>>()
            .await;
        Ok(dedup::merge_discover_hubs(
            results
                .into_iter()
                .filter_map(|r| r.ok())
                .flat_map(|h| h.hubs)
                .collect(),
        ))
    }

    pub fn merge_home_hubs(&self, hubs: Vec<Hub>) -> Vec<Hub> {
        dedup::merge_discover_hubs(hubs)
    }

    pub async fn get_library_items(&self, query: LibraryQuery) -> Result<Vec<MediaItem>> {
        Ok(self.get_library_page(query).await?.items)
    }

    pub async fn get_library_page(&self, query: LibraryQuery) -> Result<LibraryPage> {
        let server = self
            .ensure_reachable_server(self.storage.get_server(&query.server_id)?)
            .await;
        if server.server_type == ServerType::Plex && !server.is_online {
            return Err(CinlumError::Network {
                message: format!(
                    "{} is offline. Try again when the server is available.",
                    server.name
                ),
            });
        }
        self.library_page_for_server(&server, query).await
    }

    async fn library_page_for_server(
        &self,
        server: &ServerConnection,
        query: LibraryQuery,
    ) -> Result<LibraryPage> {
        match server.server_type {
            ServerType::Plex => self.plex.get_library_page(server, &query).await,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_library_page(server, &query).await
            }
        }
    }

    /// Return all title metadata as one snapshot; artwork is loaded separately by the UI.
    pub async fn get_complete_library(&self, query: LibraryQuery) -> Result<LibraryPage> {
        self.get_complete_library_with_preview(query, |_| {}).await
    }

    pub async fn shuffle_library(
        &self,
        server_id: String,
        library_id: String,
    ) -> Result<Vec<MediaItem>> {
        self.shuffle_library_scope(server_id, library_id, None)
            .await
    }

    pub async fn shuffle_library_folder(
        &self,
        server_id: String,
        library_id: String,
        folder_id: String,
    ) -> Result<Vec<MediaItem>> {
        if folder_id.trim().is_empty() {
            return Err(CinlumError::InvalidInput {
                message: "Select a folder to shuffle.".into(),
            });
        }
        self.shuffle_library_scope(server_id, library_id, Some(folder_id))
            .await
    }

    async fn shuffle_library_scope(
        &self,
        server_id: String,
        library_id: String,
        folder_id: Option<String>,
    ) -> Result<Vec<MediaItem>> {
        let server = self.media_server(&server_id).await?;
        let query = LibraryQuery {
            server_id,
            library_id,
            sort_by: "title".into(),
            sort_descending: false,
            unwatched_only: false,
            favorites_only: false,
            genre: None,
            year: None,
            letter: None,
            folder_mode: folder_id.is_some(),
            folder_id,
            offset: 0,
            limit: 200,
        };
        let fetch = |offset| {
            self.library_page_for_server(
                &server,
                LibraryQuery {
                    offset,
                    ..query.clone()
                },
            )
        };
        let draw = |count| rand::random_range(0..count);
        if query.folder_mode {
            crate::services::library::shuffle_folder(fetch, draw).await
        } else {
            crate::services::library::shuffle_page(fetch, draw).await
        }
    }

    pub async fn get_collections(
        &self,
        server_id: String,
        library_id: String,
    ) -> Result<Vec<MediaItem>> {
        let server = self.media_server(&server_id).await?;
        match server.server_type {
            ServerType::Plex => self.plex.get_collections(&server, &library_id).await,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_collections(&server, &library_id).await
            }
        }
    }

    pub async fn get_playlists(&self) -> Result<Vec<MediaItem>> {
        let (items, failed) = self.playlists_with_failures().await?;
        if items.is_empty() && !failed.is_empty() {
            return Err(CinlumError::Network {
                message: "Could not load playlists from every Plex server.".into(),
            });
        }
        Ok(items)
    }

    /// Open a series or season without waiting for optional recommendations.
    pub async fn get_series_overview(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<MediaDetail> {
        let profile = self.profile_context()?;
        let server = self
            .storage
            .get_server_for_profile(&server_id, &profile.id)?;
        // The metadata request verifies the route itself. A separate reachability
        // check here would fail before the bounded retry could run.
        let detail = match server.server_type {
            ServerType::Plex => self.plex.series_overview(&server, &item_id).await?,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_detail(&server, &item_id).await?
            }
        };
        self.require_profile_context(&self.profile_session.lock().unwrap(), &profile)?;
        Ok(detail)
    }

    pub async fn get_media_detail(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<MediaDetail> {
        let server = self.media_server(&server_id).await?;
        let mut detail = match server.server_type {
            ServerType::Plex => self.plex.get_detail(&server, &item_id).await?,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_detail(&server, &item_id).await?
            }
        };

        // Enrich with MDBList tracker scores if configured
        let settings = self.storage.get_settings(&server.profile_id)?;
        if let (Some(api_key), Some(imdb)) =
            (&settings.mdblist_api_key, &detail.item.external_ids.imdb)
            && !api_key.is_empty()
            && !imdb.is_empty()
            && let Ok(scores) = self.explore.fetch_mdblist_scores(api_key, imdb).await
        {
            detail.tracker_scores = scores;
        }
        Ok(detail)
    }

    pub async fn search_server(&self, server_id: String, query: String) -> Result<SearchResults> {
        self.search_connection(self.storage.get_server(&server_id)?, &query)
            .await
    }

    async fn search_connection(
        &self,
        server: ServerConnection,
        query: &str,
    ) -> Result<SearchResults> {
        let server = self.reachable_media_server(server).await?;
        let request = async {
            match server.server_type {
                ServerType::Plex => self.plex.search(&server, query).await,
                ServerType::Jellyfin | ServerType::Emby => {
                    self.jellyfin.search(&server, query).await
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(8), request)
            .await
            .map_err(|_| CinlumError::Network {
                message: format!("{} did not respond to search", server.name),
            })?
    }

    pub async fn search_all_servers(&self, query: String) -> Result<SearchResults> {
        self.search_excluding(query, None).await
    }

    /// Exclude only the failed physical copy, before grouping equivalent items.
    /// This keeps the surviving copy's own metadata for room identity checks.
    pub async fn search_room_copies(
        &self,
        query: String,
        failed_server: String,
        failed_item: String,
    ) -> Result<SearchResults> {
        self.search_excluding(query, Some((failed_server, failed_item)))
            .await
    }

    // ---- Playback, Progress, Subtitles, Metadata ----

    pub async fn prepare_playback(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
        quality: TranscodeQuality,
    ) -> Result<PreparedPlayback> {
        let (detail, session) = self
            .prepare_video_playback(server_id, item_id, version_id, quality)
            .await?;
        Ok(PreparedPlayback { detail, session })
    }

    pub async fn start_playback_session(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
        quality: TranscodeQuality,
    ) -> Result<PlaybackSessionInfo> {
        self.prepare_video_playback(server_id, item_id, version_id, quality)
            .await
            .map(|(_, session)| session)
    }

    pub async fn report_progress(
        &self,
        server_id: String,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<()> {
        let profile = self.storage.active_profile()?;
        self.report_progress_for_profile(
            profile.id,
            server_id,
            item_id,
            position_ms,
            duration_ms,
            state,
        )
        .await
    }

    pub async fn report_progress_for_profile(
        &self,
        profile_id: String,
        server_id: String,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<()> {
        let server = self
            .storage
            .get_server_for_profile(&server_id, &profile_id)?;
        self.report_playback_progress((&server).into(), item_id, position_ms, duration_ms, state)
            .await
    }

    pub async fn report_playback_progress(
        &self,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<()> {
        if duration_ms <= 0 && !matches!(state.as_str(), "started" | "stopped") {
            return Ok(());
        }
        let _write = self.watch_writer().await?;
        // Start and the matching stop for an unknown-length stream are
        // session events. Neither should replace a saved resume checkpoint.
        if state == "started" || (state == "stopped" && duration_ms <= 0) {
            if let Some(server) = self.playback_server(&owner)?
                && (server.server_type != ServerType::Plex || state == "stopped")
                && !self
                    .storage
                    .pending_in_other_plex_mode(&owner, &item_id, None)?
            {
                self.send_progress(&server, &item_id, position_ms, duration_ms.max(0), &state)
                    .await?;
            }
            return Ok(());
        }
        let id =
            self.stage_playback_progress(owner.clone(), item_id.clone(), position_ms, duration_ms)?;
        self.send_staged_progress(id, owner, item_id, position_ms, duration_ms, state)
            .await
    }

    pub fn stage_playback_report(
        &self,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<Arc<PlaybackReport>> {
        let staged = if duration_ms > 0 && state != "started" {
            Some(self.stage_playback_progress(
                owner.clone(),
                item_id.clone(),
                position_ms,
                duration_ms,
            )?)
        } else {
            None
        };
        Ok(Arc::new(PlaybackReport {
            pending: std::sync::Mutex::new(Some(PendingReport::Progress {
                staged,
                owner,
                item_id,
                position_ms,
                duration_ms,
                state,
            })),
        }))
    }

    /// Capture the preceding checkpoint in the local staging queue. A later
    /// Stop can then persist while this change waits for provider delivery.
    pub fn stage_watched_report(
        &self,
        owner: ProgressOwner,
        item_id: String,
        watched: bool,
    ) -> Result<Arc<PlaybackReport>> {
        let change = self.prepare_watched_change(owner, item_id, watched)?;
        Ok(Arc::new(PlaybackReport {
            pending: std::sync::Mutex::new(Some(PendingReport::Watched(change))),
        }))
    }

    pub async fn deliver_playback_report(&self, report: Arc<PlaybackReport>) -> Result<()> {
        let pending =
            report
                .pending
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| CinlumError::InvalidInput {
                    message: "This playback report was already submitted.".into(),
                })?;
        match pending {
            PendingReport::Watched(change) => self.deliver_watched_change(change).await,
            PendingReport::Progress {
                staged,
                owner,
                item_id,
                position_ms,
                duration_ms,
                state,
            } => {
                if let Some(staged) = staged {
                    self.deliver_playback_progress(
                        staged,
                        owner,
                        item_id,
                        position_ms,
                        duration_ms,
                        state,
                    )
                    .await
                } else {
                    self.report_playback_progress(owner, item_id, position_ms, duration_ms, state)
                        .await
                }
            }
        }
    }

    pub async fn sync_offline_watch_states(&self) -> Result<i32> {
        self.sync_offline_watch_states_for_profile(self.storage.active_profile()?.id)
            .await
    }

    pub async fn sync_offline_watch_states_for_profile(&self, profile_id: String) -> Result<i32> {
        self.require_active_profile(&profile_id)?;
        // Serialize the snapshot, sends and acknowledgements with live
        // writes. No concurrent replay can restore a superseded position.
        let _write = self.watch_writer().await?;
        self.require_active_profile(&profile_id)?;
        let mut synced = 0;
        // A crash between provider acceptance and local cleanup must never
        // cause an older checkpoint to overwrite the user's explicit choice.
        for (owner, item) in self.storage.manual_watch_items(&profile_id)? {
            if let Some(server) = self.playback_server(&owner)?
                && self
                    .recover_watched_change(&server, &owner, &item)
                    .await
                    .unwrap_or(false)
            {
                synced += 1;
            }
        }
        let entries = self.offline_watch_replay(&profile_id)?;
        for ((id, _, item_id, position_ms, is_watched), server) in entries {
            let owner = ProgressOwner::from(&server);
            if self
                .storage
                .pending_in_other_plex_mode(&owner, &item_id, Some(id))?
                || self
                    .storage
                    .manual_watch_change(&owner, &item_id)?
                    .is_some()
            {
                continue;
            }
            let Some((duration_ms, updated)) = self.storage.watch_timeline(id, &server)? else {
                continue;
            };
            let result = if server.server_type == ServerType::Plex
                && (duration_ms.is_some() || !is_watched)
            {
                self.plex
                    .report_timeline(
                        &server,
                        &item_id,
                        position_ms,
                        duration_ms.unwrap_or_default(),
                        "stopped",
                        Some(updated),
                    )
                    .await
            } else if is_watched && duration_ms.is_none() {
                self.send_watched(&server, &item_id, true, None).await
            } else {
                // A recovered position is a checkpoint, even above the
                // watched threshold. It cannot end a newer live session.
                self.send_progress(
                    &server,
                    &item_id,
                    position_ms,
                    duration_ms.unwrap_or_default(),
                    "paused",
                )
                .await
            };
            if self.acknowledge_offline_watch_state(id, result)? {
                synced += 1;
            }
        }
        Ok(synced)
    }

    pub fn media_action_owner(&self, server: ServerConnection) -> ProgressOwner {
        ProgressOwner::from(&server)
    }

    pub async fn set_watched_for_owner(
        &self,
        owner: ProgressOwner,
        item_id: String,
        watched: bool,
    ) -> Result<()> {
        let change = self.prepare_watched_change(owner, item_id, watched)?;
        self.deliver_watched_change(change).await
    }

    pub async fn set_favorite_for_owner(
        &self,
        owner: ProgressOwner,
        item_id: String,
        favorite: bool,
    ) -> Result<()> {
        let server = self.mutation_server(&owner)?;
        match server.server_type {
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin
                    .set_favorite(&server, &item_id, favorite)
                    .await
            }
            ServerType::Plex => Err(CinlumError::InvalidInput {
                message: "Plex does not support this favorite action.".into(),
            }),
        }?;
        let _ = self
            .storage
            .expire_library_cache(&server.id, &server.profile_id);
        Ok(())
    }

    pub async fn toggle_watchlist_for_profile(
        &self,
        profile_id: String,
        rating_key: String,
        add: bool,
    ) -> Result<()> {
        self.require_active_profile(&profile_id)?;
        let token =
            self.primary_watchlist_token(&profile_id)?
                .ok_or_else(|| CinlumError::Auth {
                    message: "No Plex account connected for watchlist".into(),
                })?;
        self.explore
            .toggle_plex_watchlist(&token, &rating_key, add)
            .await
    }

    pub async fn enqueue_download_for_profile(
        &self,
        profile_id: String,
        item: MediaItem,
        version_id: Option<String>,
    ) -> Result<DownloadItem> {
        let context = self.profile_context()?;
        if context.id != profile_id {
            return Err(CinlumError::Auth {
                message: "Your profile changed. Please try again.".into(),
            });
        }
        self.enqueue_for_profile(context, item, version_id).await
    }

    pub async fn set_watched(
        &self,
        server_id: String,
        item_id: String,
        watched: bool,
    ) -> Result<()> {
        let server = self.storage.get_server(&server_id)?;
        self.set_watched_for_owner((&server).into(), item_id, watched)
            .await
    }

    pub async fn set_favorite(
        &self,
        server_id: String,
        item_id: String,
        favorite: bool,
    ) -> Result<()> {
        let server = self.storage.get_server(&server_id)?;
        self.set_favorite_for_owner((&server).into(), item_id, favorite)
            .await
    }

    pub async fn search_online_subtitles(
        &self,
        server_id: String,
        item_id: String,
        language: String,
        query: Option<String>,
    ) -> Result<Vec<SubtitleSearchResult>> {
        let server = self.media_server(&server_id).await?;
        if server.server_type != ServerType::Plex {
            return Ok(vec![]);
        }
        self.plex
            .search_subtitles(&server, &item_id, &language, query.as_deref())
            .await
    }

    pub async fn download_online_subtitle(
        &self,
        server_id: String,
        item_id: String,
        download_key: String,
    ) -> Result<()> {
        let server = self.storage.get_server(&server_id)?;
        if server.server_type != ServerType::Plex {
            return Err(CinlumError::InvalidInput {
                message: "Online subtitle installation requires a Plex server.".into(),
            });
        }
        self.plex
            .download_subtitle(&server, &item_id, &download_key)
            .await
    }

    pub async fn edit_metadata(
        &self,
        server_id: String,
        item_id: String,
        payload: MetadataEditPayload,
    ) -> Result<()> {
        self.edit_metadata_fields(
            server_id,
            item_id,
            MetadataEditFields {
                title: Some(payload.title),
                sort_title: payload.sort_title,
                summary: payload.summary,
                tagline: payload.tagline,
                year: payload.year,
                content_rating: payload.content_rating,
                genres: Some(payload.genres),
            },
        )
        .await
    }

    pub async fn edit_metadata_fields(
        &self,
        server_id: String,
        item_id: String,
        payload: MetadataEditFields,
    ) -> Result<()> {
        let server = self.storage.get_server(&server_id)?;
        match server.server_type {
            ServerType::Plex => self.plex.edit_metadata(&server, &item_id, &payload).await,
            _ => Err(CinlumError::InvalidInput {
                message: "Metadata editing currently requires a Plex server".into(),
            }),
        }
    }

    pub fn save_scoped_track_pref(&self, pref: ScopedTrackPref) -> Result<()> {
        let profile = self.storage.active_profile()?;
        self.storage.save_scoped_track_pref(&profile.id, &pref)
    }

    pub fn get_scoped_track_pref(&self, item_key: String) -> Result<Option<ScopedTrackPref>> {
        let profile = self.storage.active_profile()?;
        self.storage.get_scoped_track_pref(&profile.id, &item_key)
    }

    // ---- Music ----

    pub async fn get_instant_mix(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<Vec<MediaItem>> {
        let server = self.media_server(&server_id).await?;
        match server.server_type {
            ServerType::Plex => self.plex.get_instant_mix(&server, &item_id).await,
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_instant_mix(&server, &item_id).await
            }
        }
    }

    pub async fn get_track_lyrics(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<Vec<LyricsLine>> {
        let server = self.media_server(&server_id).await?;
        match server.server_type {
            ServerType::Plex => {
                let (detail, resolved) = self.plex.resolved_detail(&server, &item_id).await?;
                self.plex.get_lyrics(&resolved, &detail).await
            }
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin.get_lyrics(&server, &item_id).await
            }
        }
    }

    // ---- Live TV & DVR ----

    pub async fn tune_plex_channel(&self, channel: LiveTvChannel) -> Result<PreparedPlayback> {
        let context = self.profile_context()?;
        let server = self
            .storage
            .get_server_for_profile(&channel.server_id, &context.id)?;
        if server.server_type != ServerType::Plex {
            return Err(CinlumError::InvalidInput {
                message: "Choose a Plex DVR channel.".into(),
            });
        }
        let owner = ProgressOwner::from(&server);
        let playback = self.plex.tune_channel(server, channel).await?;
        self.require_tune_owner(&context, &owner)?;
        Ok(playback)
    }

    pub async fn get_live_tv_channels(&self) -> Result<Vec<LiveTvChannel>> {
        let lineup = self.get_live_tv_lineup().await?;
        if lineup.channels.is_empty() && !lineup.failed_server_ids.is_empty() {
            return Err(CinlumError::Network {
                message: "Could not load channels from every server.".into(),
            });
        }
        Ok(lineup.channels)
    }

    pub async fn get_live_tv_lineup(&self) -> Result<LiveTvLineup> {
        let mut channels = Vec::new();
        let mut failed_server_ids = Vec::new();
        let mut failed_dvr_keys = std::collections::HashMap::new();
        let mut failed_tuners = Vec::new();
        let mut failed_lineup_ids = std::collections::HashMap::new();
        for server in self.list_servers()? {
            let id = server.id.clone();
            let result = match self.reachable_media_server(server).await {
                Ok(s) if s.server_type == ServerType::Plex => {
                    self.plex.live_tv_lineup(&s).await.map(|lineup| {
                        failed_server_ids.extend(lineup.failed_server_ids);
                        failed_dvr_keys.extend(lineup.failed_dvr_keys);
                        failed_lineup_ids.extend(lineup.failed_lineup_ids);
                        failed_tuners.extend(lineup.failed_tuners);
                        lineup.channels
                    })
                }
                Ok(s) => self.jellyfin.get_live_tv_channels(&s).await,
                Err(error) => Err(error),
            };
            match result {
                Ok(rows) => channels.extend(rows),
                Err(_) => failed_server_ids.push(id),
            }
        }
        Ok(LiveTvLineup {
            channels,
            failed_server_ids,
            failed_dvr_keys,
            failed_lineup_ids,
            failed_tuners,
        })
    }

    pub async fn get_dvr_recordings(&self) -> Result<Vec<DvrRecording>> {
        Ok(self.get_dvr_schedule().await?.recordings)
    }

    pub async fn get_dvr_schedule(&self) -> Result<DvrSchedule> {
        let mut schedule = DvrSchedule::default();
        for server in self
            .list_servers()?
            .into_iter()
            .filter(|s| s.server_type == ServerType::Plex)
        {
            let id = server.id.clone();
            let result = match self.reachable_media_server(server).await {
                Ok(server) => self.plex.get_dvr_recordings(&server).await,
                Err(error) => Err(error),
            };
            match result {
                Ok(rows) => schedule.recordings.extend(rows),
                Err(_) => schedule.failed_server_ids.push(id),
            }
        }
        Ok(schedule)
    }

    // ---- Explore, Watchlist & Seerr ----

    pub async fn get_explore_rows(&self) -> Result<Vec<CatalogRow>> {
        Ok(self.get_explore_result().await?.rows)
    }

    pub async fn get_explore_result(&self) -> Result<ExploreResult> {
        let profile = self.storage.active_profile()?.id;
        self.explore_with_member(&profile)
            .await
            .map(|(_, result)| result)
    }

    pub async fn search_catalog(&self, query: String) -> Result<Vec<CatalogItem>> {
        let settings = self.get_settings()?;
        self.explore.seerr_search(&settings, &query).await
    }

    pub async fn get_catalog_detail(&self, seed: CatalogItem) -> Result<CatalogDetail> {
        Ok(self.get_catalog_detail_with_lookup(seed).await?.0)
    }

    /// Detail refreshes may add partial matches, but only a complete lookup
    /// can remove an edition already offered to the viewer.
    pub async fn lookup_media_copies(&self, mut item: MediaItem) -> Result<MediaCopySearch> {
        item.external_ids.normalize_tmdb();
        Ok(self
            .lookup_local_titles(
                self.list_servers()?,
                item.media_type,
                &item.external_ids,
                &item.title,
                item.year,
            )
            .await)
    }

    pub async fn find_media_copies(&self, mut item: MediaItem) -> Result<Vec<MediaItem>> {
        item.external_ids.normalize_tmdb();
        // Preserve each provider's own IDs until the selected title has
        // excluded conflicts. Grouping first can hide a valid fallback copy.
        let results = self.search_ungrouped(item.title.clone()).await?;
        Ok(dedup::deduplicate_continue_watching(
            results
                .movies
                .into_iter()
                .chain(results.shows)
                .filter(|candidate| {
                    crate::services::versions::matches_title(
                        item.media_type,
                        &item.external_ids,
                        &item.title,
                        item.year,
                        candidate,
                    )
                })
                .collect(),
        ))
    }

    pub async fn get_person_detail(
        &self,
        server_id: Option<String>,
        person: PersonCredit,
    ) -> Result<PersonDetail> {
        use futures_util::{StreamExt, stream};
        let (settings, servers) = self.discovery_sources()?;
        let local = stream::iter(servers)
            .map(|server| {
                let person = &person;
                let source = &server_id;
                async move {
                    let server = self.ensure_reachable_server(server).await;
                    if server.server_type == ServerType::Plex && !server.is_online {
                        return Err(CinlumError::Network {
                            message: "Plex server offline.".into(),
                        });
                    }
                    let same_server = source.as_deref() == Some(server.id.as_str());
                    match server.server_type {
                        ServerType::Plex => {
                            let credit = if same_server
                                && !person.id.is_empty()
                                && person.id.chars().all(|c| c.is_ascii_digit())
                            {
                                person.clone()
                            } else {
                                let (results, complete) = self
                                    .plex
                                    .search_with_completion(&server, &person.name)
                                    .await?;
                                results
                                    .people
                                    .into_iter()
                                    .find(|p| p.name.eq_ignore_ascii_case(&person.name))
                                    .ok_or_else(|| {
                                        if complete {
                                            CinlumError::NotFound {
                                                message: "Person is not in this library".into(),
                                            }
                                        } else {
                                            CinlumError::Protocol {
                                                message: "Incomplete Plex person search.".into(),
                                            }
                                        }
                                    })?
                            };
                            let (items, library_incomplete) =
                                self.plex.person_items(&server, &credit).await?;
                            Ok(PersonDetail {
                                person: credit,
                                biography: None,
                                birthday: None,
                                birthplace: None,
                                movies: items
                                    .iter()
                                    .filter(|m| m.media_type == MediaType::Movie)
                                    .cloned()
                                    .collect(),
                                shows: items
                                    .into_iter()
                                    .filter(|m| m.media_type == MediaType::Show)
                                    .collect(),
                                known_for: vec![],
                                library_incomplete,
                            })
                        }
                        ServerType::Jellyfin | ServerType::Emby => {
                            self.jellyfin
                                .person_items(&server, person, !same_server)
                                .await
                        }
                    }
                }
            })
            .buffered(8)
            .collect::<Vec<Result<PersonDetail>>>();
        let remote = self.explore.person_detail(&person, &settings);
        let (local, remote) = tokio::join!(local, remote);
        let mut result = remote.unwrap_or(PersonDetail {
            person,
            biography: None,
            birthday: None,
            birthplace: None,
            movies: vec![],
            shows: vec![],
            known_for: vec![],
            library_incomplete: false,
        });
        let mut success = !result.known_for.is_empty()
            || result.biography.is_some()
            || result.birthday.is_some()
            || result
                .birthplace
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        let mut last_error = None;
        for item in local {
            match item {
                Ok(item) => {
                    success = true;
                    result.library_incomplete |= item.library_incomplete;
                    if result.biography.is_none() {
                        result.biography = item.biography;
                    }
                    if result.birthday.is_none() {
                        result.birthday = item.birthday;
                    }
                    if result.birthplace.is_none() {
                        result.birthplace = item.birthplace;
                    }
                    result.movies.extend(item.movies);
                    result.shows.extend(item.shows);
                }
                Err(CinlumError::NotFound { .. }) => success = true,
                Err(e) => {
                    result.library_incomplete = true;
                    last_error = Some(e);
                }
            }
        }
        if !success && let Some(error) = last_error {
            return Err(error);
        }
        result.movies = dedup::deduplicate_continue_watching(result.movies);
        result.shows = dedup::deduplicate_continue_watching(result.shows);
        Ok(result)
    }

    pub async fn request_on_seerr_if_current(
        &self,
        profile_id: String,
        payload: SeerrRequestPayload,
        expected: &AppSettings,
    ) -> Result<()> {
        self.require_active_profile(&profile_id)?;
        let settings = self.storage.get_settings(&profile_id)?;
        if settings.seerr_url != expected.seerr_url
            || settings.seerr_api_key != expected.seerr_api_key
            || settings.seerr_http_allowed_url != expected.seerr_http_allowed_url
        {
            return Err(CinlumError::InvalidInput {
                message: "Seerr settings changed. Refresh this title before requesting it.".into(),
            });
        }
        self.explore.seerr_request(&settings, &payload).await
    }

    pub async fn request_on_seerr(&self, payload: SeerrRequestPayload) -> Result<()> {
        self.request_on_seerr_for_profile(self.storage.active_profile()?.id, payload)
            .await
    }

    pub async fn toggle_watchlist(&self, rating_key: String, add: bool) -> Result<()> {
        self.toggle_watchlist_for_profile(self.storage.active_profile()?.id, rating_key, add)
            .await
    }

    // ---- Downloads & Sync Rules ----

    pub async fn enqueue_download(&self, item: MediaItem) -> Result<DownloadItem> {
        self.enqueue_download_version(item, None).await
    }

    pub async fn enqueue_download_version(
        &self,
        item: MediaItem,
        version_id: Option<String>,
    ) -> Result<DownloadItem> {
        self.enqueue_for_profile(self.profile_context()?, item, version_id)
            .await
    }

    pub async fn resume_download(&self, download_id: String) -> Result<DownloadItem> {
        self.retry_download(download_id, RetryMode::Resume).await
    }

    /// Discard the partial transfer and fetch this edition again from byte zero.
    pub async fn restart_download(&self, download_id: String) -> Result<DownloadItem> {
        self.retry_download(download_id, RetryMode::Restart).await
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadItem>> {
        let profile = self.storage.active_profile()?;
        let servers = self.storage.list_servers(&profile.id)?;
        let mut rows = self.downloads.list_downloads(&profile.id)?;
        for row in &mut rows {
            // Explicit file playback remains available after an account switch,
            // but a new session must not write either account's history.
            if let Some(owner) = &row.progress_owner
                && let Some(server) = servers.iter().find(|s| s.id == row.server_id)
                && ProgressOwner::from(server) != *owner
            {
                row.progress_owner = None;
            }
        }
        Ok(rows)
    }

    /// Downloads screens select a specific file, independently of provider
    /// availability. Only the active profile and original account may resume.
    pub fn download_resume_position(&self, owner: ProgressOwner, item_id: String) -> i64 {
        if self.require_active_profile(&owner.profile_id).is_err() {
            return 0;
        }
        match self
            .storage
            .get_server_for_profile(&owner.server_id, &owner.profile_id)
        {
            Ok(server) if ProgressOwner::from(&server) != owner => return 0,
            Ok(_) | Err(CinlumError::NotFound { .. }) => {}
            Err(_) => return 0,
        }
        self.storage
            .pending_resume_position(&owner, &item_id)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Resolve a room's provider edition before asking a potentially offline server for metadata.
    pub fn completed_download(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
    ) -> Result<Option<DownloadItem>> {
        let profile = self.storage.active_profile()?;
        self.storage.find_completed_download(
            &profile.id,
            &server_id,
            &item_id,
            version_id.as_deref(),
        )
    }

    pub fn pause_download_checked(&self, download_id: String) -> Result<()> {
        let profile = self.storage.active_profile()?;
        self.downloads.pause_checked(&download_id, &profile.id)
    }

    pub fn pause_download(&self, download_id: String) {
        if let Ok(profile) = self.storage.active_profile() {
            self.downloads.pause(&download_id, &profile.id);
        }
    }

    pub fn delete_download(&self, download_id: String) -> Result<()> {
        let profile = self.storage.active_profile()?;
        self.downloads.cancel_and_delete(&download_id, &profile.id)
    }

    pub fn upsert_sync_rule(&self, mut rule: SyncRule) -> Result<()> {
        let _session = self.profile_session.lock().unwrap();
        rule.profile_id = self.storage.active_profile()?.id;
        self.storage.upsert_sync_rule(&rule)
    }

    pub fn list_sync_rules(&self) -> Result<Vec<SyncRule>> {
        let profile = self.storage.active_profile()?;
        self.storage.list_sync_rules(&profile.id)
    }

    pub fn remove_sync_rule(&self, rule_id: String) -> Result<()> {
        self.storage.remove_sync_rule(&rule_id)
    }

    // ---- Watch Together (Open Watch Party 1.1.0) ----

    /// Reserve in UI order, before a client hands work to an async executor.
    pub fn wt_prepare_room(
        &self,
        room_code: Option<String>,
        relay_url: Option<String>,
    ) -> Result<u64> {
        let mut session = self.profile_session.lock().unwrap();
        let profile = ProfileContext {
            id: self.storage.active_profile()?.id,
            revision: session.revision,
        };
        let relay = match relay_url {
            Some(url) => url,
            None => {
                self.storage
                    .get_settings(&profile.id)?
                    .watch_together_relay_url
            }
        };
        crate::services::watch_together::validate_room_request(&relay, room_code.as_deref())?;
        let generation = self.watch_together.begin_room();
        session.latest_room_request = Some(generation);
        session.pending_room = Some(RoomRequest {
            generation,
            profile,
            relay,
            code: room_code,
        });
        Ok(generation)
    }

    /// Failed handshakes retire their socket before returning the error.
    /// Keep that error visible until the user supersedes or cancels the request.
    pub fn wt_request_latest(&self, request: u64) -> bool {
        self.profile_session.lock().unwrap().latest_room_request == Some(request)
    }

    /// A successful join must still own the socket when its state is published.
    pub fn wt_request_current(&self, request: u64) -> bool {
        self.watch_together.is_current_generation(request)
    }

    pub async fn wt_connect_room(
        &self,
        request: u64,
        display_name: String,
        shared_control: bool,
        create_if_missing: bool,
    ) -> Result<WatchTogetherRoomState> {
        let pending = {
            let mut session = self.profile_session.lock().unwrap();
            let pending = session
                .pending_room
                .take_if(|r| r.generation == request)
                .ok_or_else(cancelled_room_request)?;
            self.require_profile_context(&session, &pending.profile)?;
            pending
        };
        let state = match pending.code {
            Some(code) => {
                self.watch_together
                    .join_room_for_generation(
                        pending.relay,
                        code,
                        display_name,
                        create_if_missing,
                        request,
                    )
                    .await?
            }
            None => {
                self.watch_together
                    .create_room_for_generation(
                        pending.relay,
                        display_name,
                        shared_control,
                        request,
                    )
                    .await?
            }
        };
        self.record_recent_room(
            &pending.profile,
            request,
            &state.room_code,
            state.current_title.as_deref(),
            &state.relay_url,
        )?;
        Ok(state)
    }

    pub async fn wt_create_room(
        &self,
        display_name: String,
        shared_control: bool,
    ) -> Result<WatchTogetherRoomState> {
        let request = self.wt_prepare_room(None, None)?;
        self.wt_connect_room(request, display_name, shared_control, false)
            .await
    }

    pub async fn wt_join_room(
        &self,
        room_code: String,
        display_name: String,
        create_if_missing: bool,
    ) -> Result<WatchTogetherRoomState> {
        let request = self.wt_prepare_room(Some(room_code), None)?;
        self.wt_connect_room(request, display_name, false, create_if_missing)
            .await
    }

    pub async fn wt_rejoin_room(
        &self,
        room_code: String,
        relay_url: String,
        display_name: String,
        create_if_missing: bool,
    ) -> Result<WatchTogetherRoomState> {
        let request = self.wt_prepare_room(Some(room_code), Some(relay_url))?;
        self.wt_connect_room(request, display_name, false, create_if_missing)
            .await
    }

    pub fn wt_set_media(
        &self,
        item: MediaItem,
        version_id: Option<String>,
        position_ms: i64,
    ) -> bool {
        let _session = self.profile_session.lock().unwrap();
        self.watch_together
            .set_media(&item, version_id.as_deref(), position_ms)
            .is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn wt_set_media_for_epoch(
        &self,
        room_code: String,
        relay_url: String,
        self_peer_id: String,
        media_epoch: i64,
        item: MediaItem,
        version_id: Option<String>,
        position_ms: i64,
    ) -> Result<bool> {
        let _session = self.profile_session.lock().unwrap();
        let target = PublicationTarget {
            code: &room_code,
            relay: &relay_url,
            peer: &self_peer_id,
            epoch: media_epoch,
        };
        Ok(self
            .watch_together
            .publish_media(&item, version_id.as_deref(), position_ms, Some(target))?
            .is_some())
    }

    pub fn wt_clear_media(&self) {
        self.watch_together.clear_media();
    }

    pub fn wt_report_status(&self, player_state: String, match_state: Option<String>) {
        self.watch_together
            .report_player_status(&player_state, match_state.as_deref());
    }

    pub fn wt_report_status_for_epoch(
        &self,
        room_code: String,
        relay_url: String,
        self_peer_id: String,
        media_epoch: i64,
        player_state: String,
        match_state: Option<String>,
    ) -> bool {
        self.watch_together.report_status_if_current(
            Some(PublicationTarget {
                code: &room_code,
                relay: &relay_url,
                peer: &self_peer_id,
                epoch: media_epoch,
            }),
            &player_state,
            match_state.as_deref(),
        )
    }

    pub fn wt_play(&self) {
        self.watch_together.send_play();
    }

    pub fn wt_pause(&self, position_ms: i64) {
        self.watch_together.send_pause(position_ms);
    }

    pub fn wt_seek(&self, position_ms: i64) {
        self.watch_together.send_seek(position_ms);
    }

    pub fn wt_set_rate(&self, rate: f64) {
        self.watch_together.send_rate(rate);
    }

    pub fn wt_set_offset(&self, offset_ms: i64) {
        self.watch_together.set_offset(offset_ms);
    }

    pub fn wt_set_shared_control(&self, everyone: bool) {
        self.watch_together.set_shared_control(everyone);
    }

    pub fn wt_transfer_host(&self, target_peer_id: String) {
        self.watch_together.transfer_host(&target_peer_id);
    }

    pub fn wt_kick_participant(&self, target_peer_id: String) {
        self.watch_together.kick_participant(&target_peer_id);
    }

    pub fn wt_toggle_lock(&self, locked: bool) {
        self.watch_together.toggle_room_lock(locked);
    }

    pub fn wt_end_room(&self) {
        let mut session = self.profile_session.lock().unwrap();
        session.pending_room = None;
        session.latest_room_request = None;
        self.watch_together.end_room();
    }

    pub fn wt_leave_room(&self) {
        let mut session = self.profile_session.lock().unwrap();
        session.pending_room = None;
        session.latest_room_request = None;
        self.watch_together.leave_room();
    }

    pub fn wt_state(&self) -> Option<WatchTogetherRoomState> {
        self.watch_together.current_state()
    }

    pub fn wt_drain_events(&self) -> Vec<WatchTogetherEvent> {
        self.watch_together.drain_events()
    }

    pub fn wt_list_recent_rooms(&self) -> Result<Vec<RecentWatchRoom>> {
        self.watch_together.flush_history();
        let profile = self.storage.active_profile()?;
        self.storage.list_recent_watch_rooms(&profile.id)
    }

    pub fn wt_remove_recent_room(&self, code: String, relay_url: Option<String>) -> Result<()> {
        self.watch_together.flush_history();
        let profile = self.storage.active_profile()?;
        self.storage
            .remove_recent_watch_room(&profile.id, &code, relay_url.as_deref())
    }

    // ---- Discord Rich Presence & Companion Remote ----

    pub fn update_discord_presence(
        &self,
        title: String,
        subtitle: Option<String>,
        is_playing: bool,
        remaining_secs: Option<i64>,
    ) {
        let _session = self.profile_session.lock().unwrap();
        if self
            .get_settings()
            .map(|s| s.discord_rpc_enabled)
            .unwrap_or(false)
        {
            self.discord
                .update_presence(&title, subtitle.as_deref(), is_playing, remaining_secs);
        }
    }

    pub fn clear_discord_presence(&self) {
        self.discord.clear_presence();
    }

    pub fn set_companion_remote_enabled(&self, enabled: bool, port: u16) {
        let _ = self.configure_companion_remote(enabled, port);
    }

    pub fn configure_companion_remote(&self, enabled: bool, port: u16) -> Result<Option<String>> {
        let _session = self.profile_session.lock().unwrap();
        if !enabled {
            self.remote.stop();
            return Ok(None);
        }
        if port == 0 {
            self.remote.stop();
            return Err(CinlumError::InvalidInput {
                message: "Choose a nonzero Companion Remote port.".into(),
            });
        }
        Ok(Some(self.remote.start(port)?))
    }

    pub fn drain_remote_commands(&self) -> Vec<String> {
        self.remote.drain_commands()
    }

    // ---- Deep Links ----

    pub fn parse_deep_link(&self, raw_url: String) -> Result<DeepLinkAction> {
        deep_links::parse_deep_link(&raw_url)
    }

    pub fn build_item_deep_link(
        &self,
        server_id: String,
        item_id: String,
        profile: Option<String>,
    ) -> String {
        deep_links::build_item_link(&server_id, &item_id, profile.as_deref())
    }

    pub fn build_profile_deep_link(&self, profile_name: String) -> String {
        deep_links::build_profile_link(&profile_name)
    }

    // ---- Settings ----

    pub fn get_settings(&self) -> Result<AppSettings> {
        let profile = self.storage.active_profile()?;
        self.storage.get_settings(&profile.id)
    }

    pub fn save_settings(&self, settings: AppSettings) -> Result<()> {
        let _session = self.profile_session.lock().unwrap();
        let profile = self.storage.active_profile()?;
        self.storage.save_settings(&profile.id, &settings)?;
        if !settings.discord_rpc_enabled {
            self.discord.clear_presence();
        }
        Ok(())
    }

    pub fn export_settings_json(&self) -> Result<String> {
        let profile = self.storage.active_profile()?;
        self.storage.export_settings_json(&profile.id)
    }

    pub fn import_settings_json(&self, json: String) -> Result<AppSettings> {
        let _session = self.profile_session.lock().unwrap();
        let profile = self.storage.active_profile()?;
        let settings = self.storage.import_settings_json(&profile.id, &json)?;
        if !settings.discord_rpc_enabled {
            self.discord.clear_presence();
        }
        Ok(settings)
    }

    // ---- Plex Server Admin ----

    fn owned_plex_server(&self, server_id: &str) -> Result<ServerConnection> {
        let server = self.storage.get_server(server_id)?;
        if server.server_type != ServerType::Plex || !server.is_owned {
            return Err(CinlumError::Auth {
                message: "Server administration requires a Plex server owner account.".into(),
            });
        }
        Ok(server)
    }

    async fn admin_server(&self, server_id: &str) -> Result<ServerConnection> {
        let server = self.owned_plex_server(server_id)?;
        let server = self.ensure_reachable_server(server).await;
        if !server.is_online {
            return Err(CinlumError::Network {
                message: format!(
                    "{} is offline or unreachable. Try again when the server is available.",
                    server.name
                ),
            });
        }
        Ok(server)
    }

    pub async fn admin_get_dashboard(&self, server_id: String) -> Result<AdminDashboardSnapshot> {
        let server = self.admin_server(&server_id).await?;
        let token = self
            .plex_owner(&server)?
            .map(|(token, _)| token)
            .unwrap_or_else(|| server.access_token.clone());
        self.plex.get_admin_dashboard(&server, &token).await
    }

    pub async fn admin_terminate_session(
        &self,
        server_id: String,
        session_id: String,
        reason: String,
    ) -> Result<()> {
        let server = self.owned_plex_server(&server_id)?;
        self.plex
            .terminate_session(&server, &session_id, &reason)
            .await
    }

    pub async fn admin_update_user_access(
        &self,
        server_id: String,
        update: AdminUserAccessUpdate,
    ) -> Result<()> {
        let mut server = self.admin_server(&server_id).await?;
        if let Some((token, _)) = self.plex_owner(&server)? {
            server.access_token = token;
        }
        self.plex
            .update_shared_server_access(&server, &update)
            .await
    }

    pub async fn admin_create_managed_user(
        &self,
        server_id: String,
        name: String,
        library_section_ids: Vec<i64>,
    ) -> Result<()> {
        self.admin_create_managed_user_with_pin(server_id, name, library_section_ids, None)
            .await
    }

    pub async fn admin_create_managed_user_with_pin(
        &self,
        server_id: String,
        name: String,
        library_section_ids: Vec<i64>,
        pin: Option<String>,
    ) -> Result<()> {
        let _guard = self.profile_switch.lock().await;
        if pin
            .as_ref()
            .is_some_and(|pin| pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(CinlumError::InvalidInput {
                message: "A Plex PIN must contain exactly four digits.".into(),
            });
        }
        if name.trim().is_empty() {
            return Err(CinlumError::InvalidInput {
                message: "Enter a profile name.".into(),
            });
        }
        let mut server = self.admin_server(&server_id).await?;
        let (token, _) = self.plex_owner(&server)?.ok_or_else(|| CinlumError::Auth {
            message: "Sign in to Plex first.".into(),
        })?;
        let profiles = self.plex.get_home_users(&token).await?;
        if profiles
            .iter()
            .any(|profile| profile.name.eq_ignore_ascii_case(name.trim()))
        {
            return Err(CinlumError::InvalidInput {message:"A Plex Home profile with that name already exists. Manage that profile instead.".into()});
        }
        server.access_token = token.clone();
        let result = self
            .plex
            .create_managed_user(&server, name.trim(), &library_section_ids, pin.as_deref())
            .await;
        result.map(|_| ())
    }

    pub async fn admin_create_user_share(
        &self,
        server_id: String,
        user_id: String,
        library_section_ids: Vec<i64>,
    ) -> Result<()> {
        self.admin_create_user_share_with_access(
            server_id,
            user_id,
            AdminUserAccessUpdate::initial_share(library_section_ids),
        )
        .await
    }

    pub async fn admin_delete_managed_user(
        &self,
        server_id: String,
        user_id: String,
    ) -> Result<()> {
        let mut server = self.admin_server(&server_id).await?;
        if let Some((token, _)) = self.plex_owner(&server)? {
            server.access_token = token;
        }
        self.plex.delete_managed_user(&server, &user_id).await?;
        Ok(())
    }

    pub async fn admin_scan_library(
        &self,
        server_id: String,
        library_id: String,
        force_metadata: bool,
    ) -> Result<()> {
        let server = self.owned_plex_server(&server_id)?;
        self.plex
            .scan_library(&server, &library_id, force_metadata)
            .await
    }

    pub async fn admin_empty_trash(&self, server_id: String, library_id: String) -> Result<()> {
        let server = self.owned_plex_server(&server_id)?;
        self.plex.empty_trash(&server, &library_id).await
    }

    pub async fn admin_run_maintenance(&self, server_id: String, action: String) -> Result<()> {
        let server = self.owned_plex_server(&server_id)?;
        self.plex.run_server_maintenance(&server, &action).await
    }
}

// Rust desktop uses this first, then loads extras and tracker scores in the background.
// Keep the complete detail API used by the Apple clients and playback unchanged.
impl CinlumEngine {
    /// Refresh Now Playing without waiting for account, share and history requests.
    pub async fn admin_active_sessions(
        &self,
        server_id: &str,
        libraries: &[LibrarySection],
    ) -> Result<Vec<AdminActiveSession>> {
        let server = self.admin_server(server_id).await?;
        self.plex.active_sessions(&server, libraries).await
    }

    // Serialize provider delivery across launches sharing a database. Keep
    // checkpoint staging independent so a slow request cannot prevent a Stop
    // from reaching SQLite. Each waiter owns a fresh descriptor and dropping
    // the future releases both locks, including on cancellation.
    async fn watch_writer(&self) -> Result<(tokio::sync::MutexGuard<'_, ()>, std::fs::File)> {
        let local = self.watch_writes.lock().await;
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.data_dir.join("watch-delivery.lock"))?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok((local, file)),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }

    pub fn prepare_watched_change(
        &self,
        owner: ProgressOwner,
        item_id: String,
        watched: bool,
    ) -> Result<WatchedChange> {
        let server = self.mutation_server(&owner)?;
        let pending = self.storage.item_watch_update_id(&server, &item_id)?;
        Ok(WatchedChange {
            request_id: uuid::Uuid::new_v4().to_string(),
            owner,
            item_id,
            watched,
            pending,
        })
    }

    pub async fn deliver_watched_change(&self, change: WatchedChange) -> Result<()> {
        match self.deliver_watched_change_outcome(change).await? {
            WatchedDelivery::Accepted => Ok(()),
            WatchedDelivery::Queued(error) | WatchedDelivery::ReceiptFailed(error) => Err(error),
        }
    }

    /// Read the durable intent, including after restart. Once the provider
    /// accepted a change, outstanding local cleanup is no longer a pending edit.
    pub fn pending_watched_choice(
        &self,
        owner: &ProgressOwner,
        item: &str,
    ) -> Result<Option<bool>> {
        Ok(self
            .storage
            .manual_watch_change(owner, item)?
            .and_then(|(watched, _, accepted)| (!accepted).then_some(watched)))
    }

    pub fn pending_watched_request(
        &self,
        owner: &ProgressOwner,
        item: &str,
    ) -> Result<Option<WatchedChoice>> {
        Ok(self
            .storage
            .watch_request(owner, item)?
            .filter(|row| !row.accepted)
            .map(|row| WatchedChoice {
                request_id: row.request_id,
                watched: row.watched,
                owner: owner.clone(),
                item_id: item.to_owned(),
            }))
    }

    /// Replays may finish during periodic sync, a live checkpoint, or another
    /// edit. Notify views to reread the item rather than applying a stale value.
    pub fn subscribe_watched_replays(&self) -> tokio::sync::broadcast::Receiver<WatchedReplay> {
        self.watched_replays.subscribe()
    }

    pub async fn deliver_watched_change_outcome(
        &self,
        change: WatchedChange,
    ) -> Result<WatchedDelivery> {
        let WatchedChange {
            request_id,
            owner,
            item_id,
            watched,
            pending,
        } = change;
        let _write = self.watch_writer().await?;
        let mut server = self.mutation_server(&owner)?;
        let journal = || {
            self.storage
                .journal_watch_request(&owner, &item_id, watched, pending, &request_id)
        };
        if !journal()? {
            // Recover uncertain delivery or finish accepted cleanup before
            // replacing that boundary. Unsent edits were superseded above.
            self.recover_watched_change(&server, &owner, &item_id)
                .await?;
            server = self.mutation_server(&owner)?;
            if !journal()? {
                return Err(CinlumError::Storage {
                    message: "A previous watched change is still pending.".into(),
                });
            }
        }
        if let Err(error) = self
            .send_watched(&server, &item_id, watched, Some(&owner))
            .await
        {
            // The provider may have committed the write before the reply
            // was lost. Keep the boundary until replay settles that request.
            if matches!(
                error,
                CinlumError::Network { .. } | CinlumError::Storage { .. }
            ) {
                if self.storage.manual_watch_change(&owner, &item_id)?
                    == Some((watched, pending, false))
                {
                    return Ok(WatchedDelivery::Queued(error));
                }
            } else {
                self.storage.reject_manual_request(&owner, &item_id)?;
            }
            return Err(error);
        }
        let receipt = self
            .storage
            .acknowledge_watched_change(&owner, &item_id, pending);
        let receipt = match receipt {
            Ok(receipt) => receipt,
            Err(error) => {
                return Ok(WatchedDelivery::ReceiptFailed(
                    CinlumError::WatchedChangeAccepted {
                        message: format!(
                            "The server saved your change. Cinlum may resend it because the confirmation could not be saved. {error}"
                        ),
                    },
                ));
            }
        };
        if let Err(error) = receipt.cleanup_result() {
            return Err(CinlumError::WatchedChangeAccepted {
                message: format!(
                    "The server saved your change. Local playback history still needs to sync. {error}"
                ),
            });
        }
        Ok(WatchedDelivery::Accepted)
    }

    async fn recover_watched_change(
        &self,
        server: &ServerConnection,
        owner: &ProgressOwner,
        item: &str,
    ) -> Result<bool> {
        if let Some(row) = self.storage.watch_request(owner, item)? {
            let crate::storage::WatchRequest {
                request_id,
                watched,
                checkpoint: pending,
                accepted,
            } = row;
            let choice = WatchedChoice {
                request_id,
                watched,
                owner: owner.clone(),
                item_id: item.to_owned(),
            };
            if !accepted
                && let Err(error) = self.send_watched(server, item, watched, Some(owner)).await
            {
                if matches!(
                    error,
                    CinlumError::Network { .. } | CinlumError::Storage { .. }
                ) {
                    return Err(error);
                }
                // A definite rejection retires only the manual request. Let
                // the next action or checkpoint proceed without counting a sync.
                self.storage.reject_manual_request(owner, item)?;
                let _ = self.watched_replays.send(WatchedReplay::Rejected(choice));
                return Ok(false);
            }
            // The provider has accepted this edit even if SQLite cleanup
            // fails. Cleanup-only retries must not publish it a second time.
            // Publish after the receipt attempt so subscribers don't read
            // the old pending value while this writer is committing it.
            let receipt = self
                .storage
                .acknowledge_watched_change(owner, item, pending);
            if !accepted {
                let event = if receipt.is_ok() {
                    WatchedReplay::Accepted(choice)
                } else {
                    WatchedReplay::ReceiptFailed(choice)
                };
                let _ = self.watched_replays.send(event);
            }
            receipt?.cleanup_result()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Desktop persists each callback in order before handing it to the network
    /// worker. A stalled provider cannot block staging the final stop at quit.
    pub fn stage_playback_progress(
        &self,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
    ) -> Result<StagedProgress> {
        let watched =
            duration_ms > 0 && i128::from(position_ms) * 100 >= i128::from(duration_ms) * 90;
        self.storage.stage_watch_timeline_with(
            &owner,
            &item_id,
            position_ms,
            watched,
            Some(duration_ms),
            |id| {
                let path = self.watch_claim_path(id);
                let claim = std::fs::File::options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)?;
                claim.try_lock().map_err(std::io::Error::from)?;
                Ok(StagedProgress { id, path, claim })
            },
        )
    }

    fn watch_claim_path(&self, id: i64) -> PathBuf {
        self.data_dir.join(format!("watch-live-{id}.lock"))
    }

    fn watch_row_is_live(&self, id: i64) -> Result<bool> {
        let path = self.watch_claim_path(id);
        let claim = match std::fs::File::options().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match claim.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
            Ok(()) => {
                drop(claim);
                let _ = std::fs::remove_file(path);
                Ok(false)
            }
        }
    }

    pub async fn deliver_playback_progress(
        &self,
        id: StagedProgress,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<()> {
        let _write = self.watch_writer().await?;
        self.send_staged_progress(id, owner, item_id, position_ms, duration_ms, state)
            .await
    }

    /// Keep a live Plex timeline visible between durable checkpoints. Never
    /// queue a failed heartbeat for offline replay or supersede a user edit.
    pub async fn plex_heartbeat(
        &self,
        owner: &ProgressOwner,
        item: &str,
        position: i64,
        duration: i64,
        playing: bool,
    ) -> Result<()> {
        let _write = self.watch_writer().await?;
        let Some(server) = self.playback_server(owner)? else {
            return Ok(());
        };
        if server.server_type != ServerType::Plex
            || self.storage.pending_in_other_plex_mode(owner, item, None)?
            || self.storage.item_watch_update_id(&server, item)?.is_some()
            || self.storage.manual_watch_change(owner, item)?.is_some()
        {
            return Ok(());
        }
        self.send_progress(
            &server,
            item,
            position,
            duration,
            if playing { "playing" } else { "paused" },
        )
        .await
    }

    fn playback_server(&self, owner: &ProgressOwner) -> Result<Option<ServerConnection>> {
        match self
            .storage
            .get_server_for_profile(&owner.server_id, &owner.profile_id)
        {
            Ok(server) if &ProgressOwner::from(&server) == owner => Ok(Some(server)),
            Ok(_) | Err(CinlumError::NotFound { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn send_staged_progress(
        &self,
        staged: StagedProgress,
        owner: ProgressOwner,
        item_id: String,
        position_ms: i64,
        duration_ms: i64,
        state: String,
    ) -> Result<()> {
        let id = staged.id();
        // A delayed callback can outlive a provider sign-in. Keep the
        // original account's row for replay when that user reconnects.
        let Some(server) = self.playback_server(&owner)? else {
            return Ok(());
        };
        if self
            .storage
            .pending_in_other_plex_mode(&owner, &item_id, Some(id))?
        {
            return Ok(()); // Leave the durable checkpoint queued.
        }
        self.recover_watched_change(&server, &owner, &item_id)
            .await?;
        // Recovery can await a provider while a sign-in replaces the
        // connection. A refreshed session may still belong to this owner.
        let Some(server) = self.playback_server(&owner)? else {
            return Ok(());
        };
        while let Some(next) = self.storage.item_watch_update_id(&server, &item_id)? {
            if next == id {
                let result = self
                    .send_progress(&server, &item_id, position_ms, duration_ms, &state)
                    .await;
                self.acknowledge_offline_watch_state(id, result)?;
                break;
            }
            // A newer live checkpoint supersedes the stored position. Keep
            // pause/stop boundaries in the live provider session FIFO
            // without acknowledging or replaying the replacement here.
            if next <= id || !matches!(state.as_str(), "paused" | "stopped") {
                break;
            }
            if self.watch_row_is_live(next)? {
                self.send_progress(&server, &item_id, position_ms, duration_ms, &state)
                    .await?;
                break;
            }
            // A coalesced tick may have replaced the row and dropped its
            // handle between reads. Check the replacement before giving up.
            if self.storage.item_watch_update_id(&server, &item_id)? == Some(next) {
                break;
            }
        }
        Ok(())
    }

    fn require_active_profile(&self, profile_id: &str) -> Result<()> {
        if self.storage.active_profile()?.id != profile_id {
            return Err(CinlumError::Auth {
                message: "Your profile changed. Please try again.".into(),
            });
        }
        Ok(())
    }

    pub fn plex_watchlist_association(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<WatchlistAssociation> {
        self.watchlist_context(server, item_id)
            .map(|(association, _)| association)
    }

    fn watchlist_context(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<(WatchlistAssociation, String)> {
        let key = MetadataScope::for_server(server).item_key(item_id);
        let token = self.watchlist_token(server)?;
        Ok((
            WatchlistAssociation {
                owner: server.into(),
                item_id: item_id.into(),
                revision: self.storage.plex_match_revision(&key)?,
                key,
                member: watchlist_member_key(&token),
            },
            token,
        ))
    }

    fn watchlist_server(
        &self,
        profile_id: &str,
        expected: &WatchlistAssociation,
    ) -> Result<(ServerConnection, String)> {
        let server = self.mutation_server(&expected.owner)?;
        if server.server_type != ServerType::Plex || expected.owner.profile_id != profile_id {
            return Err(changed_plex_match());
        }
        let (current, token) = self.watchlist_context(&server, &expected.item_id)?;
        if current != *expected {
            return Err(changed_plex_match());
        }
        Ok((server, token))
    }

    fn watchlist_token(&self, server: &ServerConnection) -> Result<String> {
        Ok(self
            .plex_session(server)?
            .unwrap_or_else(|| server.access_token.clone()))
    }

    pub async fn watchlist_for_association(
        &self,
        association: &WatchlistAssociation,
    ) -> Result<Vec<crate::CatalogItem>> {
        let (_, token) = self.watchlist_server(&association.owner.profile_id, association)?;
        self.explore.plex_discover_watchlist(&token).await
    }

    fn primary_watchlist_token(&self, profile_id: &str) -> Result<Option<String>> {
        self.storage
            .list_servers(profile_id)?
            .iter()
            .find(|server| server.server_type == ServerType::Plex)
            .map(|server| self.watchlist_token(server))
            .transpose()
    }

    pub fn explore_member(&self, profile_id: &str) -> Result<Option<String>> {
        Ok(self
            .primary_watchlist_token(profile_id)?
            .as_deref()
            .map(watchlist_member_key))
    }

    /// Derive the cache owner from the same member token used by this request.
    pub async fn explore_with_member(
        &self,
        profile_id: &str,
    ) -> Result<(Option<String>, ExploreResult)> {
        self.require_active_profile(profile_id)?;
        let settings = self.storage.get_settings(profile_id)?;
        let token = self.primary_watchlist_token(profile_id)?;
        let member = token.as_deref().map(watchlist_member_key);
        let result = self
            .explore
            .get_explore_result(&settings, token.as_deref())
            .await;
        Ok((member, result))
    }

    // Coordinate instances sharing this data directory without holding a
    // SQLite transaction over the network. The key is the journal's digest
    // of the metadata scope and rating key. Closing the file releases the
    // lock on reply, cancellation or process exit.
    fn lock_plex_match(&self, key: &str, exclusive: bool) -> Result<std::fs::File> {
        let directory = self.data_dir.join("plex-match-locks");
        std::fs::create_dir_all(&directory)?;
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(key))?;
        let lock = if exclusive {
            file.try_lock()
        } else {
            file.try_lock_shared()
        };
        match lock {
            Ok(()) => Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => Err(CinlumError::InvalidInput {
                message: if exclusive {
                    "Another edit is in progress for this title. Try again when it finishes."
                } else {
                    "The Plex match changed or is being updated. Reopen the title before editing your Watchlist."
                }.into(),
            }),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub async fn toggle_resolved_watchlist(
        &self,
        profile_id: String,
        target: &CatalogItem,
        add: bool,
        association: Option<&WatchlistAssociation>,
        member: &str,
    ) -> Result<()> {
        self.require_active_profile(&profile_id)?;
        // Take the shared lock before checking the journal and retain it
        // through Discover's response. A standalone Discover card has no
        // dependency on a Library match.
        let _match = association
            .map(|a| self.lock_plex_match(&a.key, false))
            .transpose()?;
        let token = if let Some(expected) = association {
            let (server, token) = self.watchlist_server(&profile_id, expected)?;
            if expected.needs_lookup() {
                // Plex may apply an older request after a retry without
                // changing the local journal. Never retarget the user's edit.
                let current = self.plex.get_overview(&server, &expected.item_id).await?;
                if !expected.allows(&current.item)
                    || !matches_watchlist_target(&current.item, target)
                {
                    return Err(changed_plex_match());
                }
                // A local rematch or account switch can race that read.
                self.watchlist_server(&profile_id, expected)?.1
            } else {
                token
            }
        } else {
            self.primary_watchlist_token(&profile_id)?
                .ok_or_else(changed_plex_match)?
        };
        if watchlist_member_key(&token) != member {
            return Err(CinlumError::Auth {
                message: "The Plex member changed. Refresh Watchlist and try again.".into(),
            });
        }
        self.explore
            .toggle_plex_watchlist(&token, &target.id, add)
            .await
    }

    pub fn plex_match_check(
        &self,
        scope: &crate::clients::plex::item_actions::MetadataScope,
        item_id: &str,
    ) -> Result<Option<crate::clients::plex::item_actions::CatalogCheck>> {
        self.storage.plex_match_check(&scope.item_key(item_id))
    }

    /// Desktop context actions use the account which produced the card.
    pub async fn plex_item_action(
        &self,
        owner: ProgressOwner,
        item_id: String,
        action: crate::clients::plex::item_actions::Action,
    ) -> Result<crate::clients::plex::item_actions::Outcome> {
        use crate::clients::plex::item_actions::Action;
        let server = self.mutation_server(&owner)?;
        let _match = if matches!(action, Action::Match { .. } | Action::Unmatch) {
            Some((
                self.lock_plex_match(&MetadataScope::for_server(&server).item_key(&item_id), true)?,
                self.lock_plex_match(&Self::library_match_key(&server), false)?,
            ))
        } else {
            None
        };
        let metadata_write = action.changes_metadata();
        let result = self
            .plex
            .item_action(&server, &item_id, action, &self.storage)
            .await;
        // Plex may have applied the match before the response failed. Keep the
        // offline page, but retire its freshness and any pre-write refreshes.
        let updated = matches!(
            result,
            Ok(crate::clients::plex::item_actions::Outcome::Updated)
        );
        if metadata_write
            && (updated
                || matches!(
                    result,
                    Err(CinlumError::Network { .. } | CinlumError::Protocol { .. })
                ))
        {
            let _ = self.storage.expire_plex_metadata(&server);
        } else if updated {
            let _ = self
                .storage
                .expire_library_cache(&server.id, &server.profile_id);
        }
        result
    }

    fn mutation_server(&self, owner: &ProgressOwner) -> Result<ServerConnection> {
        let _session = self.profile_session.lock().unwrap();
        self.require_active_profile(&owner.profile_id)?;
        let server = self
            .storage
            .get_server_for_profile(&owner.server_id, &owner.profile_id)?;
        if ProgressOwner::from(&server) != *owner {
            return Err(CinlumError::Auth {
                message: "Your server account changed. Please try again.".into(),
            });
        }
        Ok(server)
    }

    pub async fn admin_create_user_share_with_access(
        &self,
        server_id: String,
        user_id: String,
        update: AdminUserAccessUpdate,
    ) -> Result<()> {
        let _guard = self.profile_switch.lock().await;
        let mut server = self.admin_server(&server_id).await?;
        let (token, _) = self.plex_owner(&server)?.ok_or_else(|| CinlumError::Auth {
            message: "Sign in to Plex first.".into(),
        })?;
        server.access_token = token;
        let id = user_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| CinlumError::InvalidInput {
                message: "Select a Plex Home user.".into(),
            })?;
        self.plex
            .create_user_share_with_access(&server, id, &update)
            .await
    }

    /// Allocate a loopback-only listener for desktop integration fixtures.
    pub fn start_ephemeral_companion_remote(&self) -> Result<(u16, String)> {
        let _session = self.profile_session.lock().unwrap();
        Ok(self.remote.start_ephemeral()?)
    }

    pub fn try_drain_remote_commands(&self) -> Result<Vec<String>> {
        Ok(self.remote.try_drain_commands()?)
    }

    pub async fn playlists_with_failures(&self) -> Result<(Vec<MediaItem>, Vec<String>)> {
        let mut items = Vec::new();
        let mut failed = Vec::new();
        for server in self
            .list_servers()?
            .into_iter()
            .filter(|s| s.server_type == ServerType::Plex)
        {
            let id = server.id.clone();
            let result = match self.reachable_media_server(server).await {
                Ok(s) => self.plex.get_playlists(&s).await,
                Err(error) => Err(error),
            };
            match result {
                Ok(rows) => items.extend(rows),
                Err(_) => failed.push(id),
            }
        }
        Ok((items, failed))
    }

    pub async fn request_on_seerr_for_profile(
        &self,
        profile_id: String,
        payload: SeerrRequestPayload,
    ) -> Result<()> {
        let settings = self.storage.get_settings(&profile_id)?;
        self.explore.seerr_request(&settings, &payload).await
    }

    /// Keep any matches from responding servers, but only a complete lookup can confirm absence.
    pub async fn get_catalog_detail_with_lookup(
        &self,
        mut seed: CatalogItem,
    ) -> Result<(CatalogDetail, bool)> {
        seed.external_ids.normalize_tmdb();
        let (settings, servers) = self.discovery_sources()?;
        let session_token = servers
            .iter()
            .find(|s| s.server_type == ServerType::Plex)
            .map(|s| self.plex_session(s))
            .transpose()?
            .flatten();
        let token = session_token.as_deref().or_else(|| {
            servers
                .iter()
                .find(|s| s.server_type == ServerType::Plex)
                .map(|s| s.access_token.as_str())
        });
        let metadata = self.explore.catalog_detail(&seed, &settings, token).await;
        let mut detail = metadata.unwrap_or_else(|error| CatalogDetail {
            metadata_error: Some(error.to_string()),
            item: seed.clone(),
            genres: vec![],
            cast: vec![],
            seasons: vec![],
            recommendations: vec![],
            local_items: vec![],
        });
        let local = self
            .lookup_local_titles(
                servers,
                detail.item.media_type,
                &detail.item.external_ids,
                &seed.title,
                seed.year,
            )
            .await;
        detail.local_items = local.matches;
        Ok((detail, local.complete))
    }

    async fn lookup_local_titles(
        &self,
        servers: Vec<ServerConnection>,
        kind: MediaType,
        ids: &ExternalIds,
        title: &str,
        year: Option<i32>,
    ) -> MediaCopySearch {
        use futures_util::{StreamExt, stream};
        let lookups = stream::iter(servers)
            .map(|server| async move {
                if server.server_type != ServerType::Plex {
                    return self.jellyfin.catalog_candidates(&server, title, ids).await;
                }
                let Ok(server) = self.reachable_media_server(server).await else {
                    return (vec![], false);
                };
                match tokio::time::timeout(
                    std::time::Duration::from_secs(8),
                    self.plex.search_with_completion(&server, title),
                )
                .await
                {
                    Ok(Ok((results, complete))) => (
                        results.movies.into_iter().chain(results.shows).collect(),
                        complete,
                    ),
                    _ => (vec![], false),
                }
            })
            .buffered(8)
            .collect::<Vec<_>>()
            .await;
        let complete = lookups.iter().all(|(_, complete)| *complete);
        let matches = lookups
            .into_iter()
            .flat_map(|(items, _)| items)
            .filter(|m| crate::services::versions::matches_title(kind, ids, title, year, m))
            .collect();
        MediaCopySearch {
            matches: dedup::deduplicate_continue_watching(matches),
            complete,
        }
    }

    fn library_match_key(server: &ServerConnection) -> String {
        format!("library-{}", MetadataScope::for_server(server).item_key(""))
    }

    // Sample after capturing the durable revision. A later write invalidates
    // that revision. A write already in flight makes this fetch stale even
    // if its process exits before the second invalidation.
    pub fn library_match_in_progress(&self, server: &ServerConnection) -> bool {
        server.server_type == ServerType::Plex
            && self
                .lock_plex_match(&Self::library_match_key(server), true)
                .is_err()
    }

    pub fn library_cache_revision(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> u64 {
        self.storage.library_cache_revision(scope)
    }

    pub fn reserve_library_refresh(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        revision: u64,
    ) -> Result<Option<i64>> {
        self.storage.reserve_library_refresh(scope, revision)
    }

    pub fn save_cached_library_if_current(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        page: &LibraryPage,
        saved_at: i64,
        revision: u64,
        ticket: i64,
    ) -> Result<Option<usize>> {
        self.storage.save_library_with_limit(
            scope,
            page,
            saved_at,
            revision,
            ticket,
            crate::services::library_cache::MAX_DISK_BYTES,
        )
    }

    pub fn get_cached_library_saved_at(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> Result<Option<i64>> {
        self.storage.cached_library_saved_at(scope)
    }

    pub fn get_cached_library(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
    ) -> Result<Option<crate::services::library_cache::CachedLibraryPage>> {
        self.storage.cached_library(scope)
    }

    pub fn save_cached_library(
        &self,
        scope: &crate::services::library_cache::LibraryCacheScope,
        page: &LibraryPage,
        saved_at: i64,
    ) -> Result<usize> {
        self.storage.save_library(scope, page, saved_at)
    }

    /// Native clients can warm visible artwork while the remaining metadata loads.
    pub async fn get_complete_library_with_preview(
        &self,
        query: LibraryQuery,
        preview: impl FnOnce(&[MediaItem]) + Send,
    ) -> Result<LibraryPage> {
        let server = self.storage.get_server(&query.server_id)?;
        self.get_library_snapshot_for_server(server, query, false, preview)
            .await
            .map(|(_, page)| page)
    }

    /// Capture authentication before awaiting: switching profiles cannot retarget an in-flight load.
    pub async fn get_library_snapshot_for_server(
        &self,
        server: ServerConnection,
        query: LibraryQuery,
        collections: bool,
        preview: impl FnOnce(&[MediaItem]) + Send,
    ) -> Result<(
        crate::services::library_cache::LibraryCacheScope,
        LibraryPage,
    )> {
        self.get_library_snapshot_for_server_with_concurrency(
            server,
            query,
            collections,
            crate::services::library::DEFAULT_PAGE_CONCURRENCY,
            preview,
        )
        .await
    }

    /// Allow background startup refreshes to use lower page concurrency so they
    /// do not saturate the server or spike peak parsing memory.
    pub async fn get_library_snapshot_for_server_with_concurrency(
        &self,
        server: ServerConnection,
        query: LibraryQuery,
        collections: bool,
        page_concurrency: usize,
        preview: impl FnOnce(&[MediaItem]) + Send,
    ) -> Result<(
        crate::services::library_cache::LibraryCacheScope,
        LibraryPage,
    )> {
        let server = self.ensure_reachable_server(server).await;
        if server.server_type == ServerType::Plex && !server.is_online {
            return Err(CinlumError::Network {
                message: format!(
                    "{} is offline. Try again when the server is available.",
                    server.name
                ),
            });
        }
        let scope =
            crate::services::library_cache::LibraryCacheScope::new(&server, &query, collections);
        if collections {
            let items = match server.server_type {
                ServerType::Plex => {
                    self.plex
                        .get_collections(&server, &query.library_id)
                        .await?
                }
                _ => {
                    self.jellyfin
                        .get_collections(&server, &query.library_id)
                        .await?
                }
            };
            preview(&items);
            return Ok((
                scope,
                LibraryPage {
                    total_count: Some(items.len() as i32),
                    items,
                },
            ));
        }
        let page = crate::services::library::collect_all_pages_with_concurrency(
            2000,
            page_concurrency,
            |offset, limit| {
                let mut query = query.clone();
                query.offset = offset;
                query.limit = limit;
                self.library_page_for_server(&server, query)
            },
            preview,
        )
        .await?;
        Ok((scope, page))
    }

    pub async fn prepare_video_playback(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
        quality: TranscodeQuality,
    ) -> Result<(Option<MediaDetail>, PlaybackSessionInfo)> {
        self.prepare_video_with_part(server_id, item_id, version_id, quality)
            .await
            .map(|(detail, session, _)| (detail, session))
    }

    /// Keep the exact selected Plex mount alongside the native session for
    /// subsequent subtitle refreshes, without exporting it through UniFFI.
    pub async fn prepare_video_with_part(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
        quality: TranscodeQuality,
    ) -> Result<(
        Option<MediaDetail>,
        PlaybackSessionInfo,
        Option<crate::clients::plex::PlexPlaybackPart>,
    )> {
        let (detail, session, part, _) = self
            .prepare_video_source(server_id, item_id, version_id, quality, true)
            .await?;
        Ok((detail, session, part))
    }

    fn begin_resume_read(&self, server: &ServerConnection, item: &str) -> ResumeRead {
        let owner = server.into();
        ResumeRead {
            slot: self.storage.begin_resume_read(&owner, item).ok(),
            storage: self.storage.clone(),
            owner,
            item: item.into(),
        }
    }

    async fn prepare_video_source(
        &self,
        server_id: String,
        item_id: String,
        version_id: Option<String>,
        quality: TranscodeQuality,
        for_playback: bool,
    ) -> Result<(
        Option<MediaDetail>,
        PlaybackSessionInfo,
        Option<crate::clients::plex::PlexPlaybackPart>,
        Option<ServerConnection>,
    )> {
        let profile = self.storage.active_profile()?;
        // A local copy is optional for streaming. Enqueue must confirm its
        // absence before creating a transfer, even if a row is unreadable.
        let local = match self.storage.completed_copy(
            &profile.id,
            &server_id,
            &item_id,
            version_id.as_deref(),
            for_playback,
        ) {
            Ok(row) => row,
            Err(_) if for_playback => {
                tracing::warn!("Could not read downloaded copies, trying online playback");
                None
            }
            Err(error) => return Err(error),
        };
        // Pre-upgrade files remain playable without attributing their history.
        if let Some(dl) = local
            && let Some(local_path) = dl.local_path
        {
            return Ok((
                None,
                PlaybackSessionInfo {
                    stream_url: url::Url::from_file_path(std::path::absolute(local_path)?)
                        .map_err(|_| CinlumError::InvalidInput {
                            message: "Invalid offline file path.".into(),
                        })?
                        .into(),
                    hls_stream_url: None,
                    container: None,
                    is_direct_play: true,
                    is_offline: true,
                    headers: vec![],
                    // The scoped lookup already matched this exact provider
                    // edition. Preserve it for room and track selection.
                    version_id: version_id
                        .or(dl.version_id)
                        .unwrap_or_else(|| "offline".into()),
                    resume_position_ms: dl
                        .progress_owner
                        .as_ref()
                        .and_then(|owner| {
                            self.storage
                                .pending_resume_position(owner, &item_id)
                                .ok()
                                .flatten()
                        })
                        .unwrap_or_default(),
                    progress_owner: dl.progress_owner,
                    audio_streams: vec![],
                    subtitle_streams: vec![],
                    chapters: vec![],
                    markers: vec![],
                    next_item: None,
                    scrub_bif_url: None,
                },
                None,
                None,
            ));
        }

        let server = self.media_server(&server_id).await?;
        let playback_member = if for_playback && server.server_type == ServerType::Plex {
            self.plex.route_member(&server)?
        } else {
            None
        };
        let mut resume = self.begin_resume_read(&server, &item_id);
        let (mut detail, mut resolved, mut resources) =
            self.playback_detail_for_server(&server, &item_id).await?;

        // A container is never a stream. Only the optional up-next lookup
        // below may fail without preventing playback of the selected episode.
        if matches!(detail.item.media_type, MediaType::Show | MediaType::Season) {
            let no_episode = || CinlumError::NotFound {
                message: "No playable episode is available.".into(),
            };
            if detail.item.media_type == MediaType::Show {
                let mut seasons: Vec<_> = detail
                    .children
                    .iter()
                    .filter(|item| item.media_type == MediaType::Season && !item.id.is_empty())
                    .collect();
                seasons.sort_by_key(|item| (item.index_number == Some(0), item.is_watched));
                let mut selected = None;
                for season in seasons {
                    let candidate = self.playback_season(&server, &season.id).await?;
                    if candidate
                        .children
                        .iter()
                        .any(|item| item.media_type == MediaType::Episode && !item.id.is_empty())
                    {
                        selected = Some(candidate);
                        break;
                    }
                }
                detail = selected.ok_or_else(no_episode)?;
            }
            let ep = detail
                .children
                .iter()
                .filter(|item| item.media_type == MediaType::Episode && !item.id.is_empty())
                .min_by_key(|item| item.is_watched)
                .ok_or_else(no_episode)?;
            resume = self.begin_resume_read(&server, &ep.id);
            (detail, resolved, resources) =
                self.playback_detail_for_server(&server, &ep.id).await?;
            if detail.item.media_type != MediaType::Episode || detail.item.id != resume.item {
                return Err(no_episode());
            }
        }

        let version = match version_id.as_deref() {
            Some(id) if Self::implicit_source(&detail) == Some(id) => None,
            Some(id) => Some(detail.versions.iter().find(|v| v.id == id).ok_or_else(|| {
                CinlumError::NotFound {
                    message: "This edition is no longer available.".into(),
                }
            })?),
            None => crate::services::versions::preferred_version(&detail.versions),
        };
        if !for_playback && resolved.plex_linked {
            self.plex.select_download_mount(&mut resolved).await?;
        }
        let mut session =
            self.video_session(&resolved, &detail, version.map(|v| v.id.as_str()), quality)?;

        // Complete optional reads before final route authorization. They can
        // take long enough for Plex or a local account refresh to remove it.
        let next_item = if for_playback
            && detail.item.media_type == MediaType::Episode
            && let (Some(parent_id), Some(cur_idx)) =
                (&detail.item.parent_id, detail.item.index_number)
            && let Ok(season) = self.playback_season(&server, parent_id).await
        {
            next_episode(season.children, cur_idx)
        } else {
            None
        };

        let handoff = if for_playback && server.server_type == ServerType::Plex {
            let member = playback_member.as_deref();
            let route = if session.is_direct_play {
                let version = detail
                    .versions
                    .iter()
                    .find(|v| v.id == session.version_id)
                    .ok_or_else(|| CinlumError::NotFound {
                        message: "The playing edition is no longer available.".into(),
                    })?;
                self.plex
                    .resolve_direct_play_route(
                        &server,
                        &resolved.base_url,
                        version,
                        &session,
                        member,
                    )
                    .await?
            } else {
                self.plex
                    .transcode_route(&server, member, &resolved.base_url)
                    .await?
            };
            if route.use_hls {
                session.stream_url =
                    session
                        .hls_stream_url
                        .clone()
                        .ok_or_else(|| CinlumError::NotFound {
                            message: "No Plex transcode URL is available.".into(),
                        })?;
                session.is_direct_play = false;
            } else if route.base != resolved.base_url {
                resolved.base_url = route.base.clone();
                resources.bind(&mut detail, &resolved);
                let mut recovered =
                    self.video_session(&resolved, &detail, Some(&session.version_id), quality)?;
                if route.keep_hls {
                    recovered.hls_stream_url = session.hls_stream_url;
                }
                session = recovered;
            }
            Some(route)
        } else {
            None
        };
        session.next_item = next_item;
        // Keep the observation alive through parent/next-episode requests.
        if detail.item.id == resume.item
            && session.progress_owner.as_ref() == Some(&resume.owner)
            && let Some(position) = resume.finish()
        {
            detail.item.view_offset_ms = position;
            session.resume_position_ms = position;
        }
        let part = handoff.as_ref().and_then(|route| {
            crate::clients::plex::PlexPlaybackPart::capture(
                &route.base,
                &detail.item.id,
                &detail.versions,
                &session,
            )
        });
        if handoff.is_some() {
            self.plex.identify_playback(&resolved, &mut session);
        }
        Ok((Some(detail), session, part, Some(resolved)))
    }

    pub async fn get_media_playback_detail(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<MediaDetail> {
        let server = self.media_server(&server_id).await?;
        self.playback_detail_for_server(&server, &item_id)
            .await
            .map(|(detail, _, _)| detail)
    }

    /// Prefer the playing route for tracks, with the fresh metadata route
    /// as a fallback for the same account, title and edition.
    pub async fn refresh_playback_detail(
        &self,
        server_id: String,
        item_id: String,
        session: &PlaybackSessionInfo,
        prepared: Option<&crate::clients::plex::PlexPlaybackPart>,
    ) -> std::result::Result<MediaDetail, PlaybackRefreshError> {
        let server = self.media_server(&server_id).await?;
        if session.progress_owner.as_ref() != Some(&ProgressOwner::from(&server)) {
            return Err(CinlumError::Auth {
                message: "Playback account changed.".into(),
            }
            .into());
        }
        let plex_session = server.server_type == ServerType::Plex && !session.is_offline;
        let member = if plex_session {
            self.plex.route_member(&server)?
        } else {
            None
        };
        let (mut detail, mut resolved, resources) =
            self.playback_detail_for_server(&server, &item_id).await?;
        if plex_session {
            if detail.item.id != item_id {
                return Err(CinlumError::Protocol {
                    message: "Plex returned a different title during subtitle refresh.".into(),
                }
                .into());
            }
            if prepared.is_some_and(|part| part.changed(&detail.versions)) {
                return Err(PlaybackRefreshError::PartChanged);
            }
            let part = prepared
                .filter(|part| part.matches(&item_id, session, &detail.versions))
                .ok_or_else(|| CinlumError::Protocol {
                    message: "Plex did not confirm the playing part. Retry refresh.".into(),
                })?;
            let route = self
                .plex
                .session_part_route(&resolved, part, member.as_deref())
                .await?;
            // Keep the registration lock through relative URL construction.
            resolved.base_url = route.base.clone();
            resources.bind(&mut detail, &resolved);
        }
        Ok(detail)
    }

    async fn playback_detail_for_server(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<(
        MediaDetail,
        ServerConnection,
        crate::clients::plex::PlaybackResources,
    )> {
        match server.server_type {
            ServerType::Plex => self.plex.resolved_playback_detail(server, item_id).await,
            _ => Ok((
                self.jellyfin.get_playback_detail(server, item_id).await?,
                server.clone(),
                Default::default(),
            )),
        }
    }

    async fn playback_season(
        &self,
        server: &ServerConnection,
        season_id: &str,
    ) -> Result<MediaDetail> {
        match server.server_type {
            ServerType::Plex => self.plex.get_overview(server, season_id).await,
            _ => self.jellyfin.get_playback_detail(server, season_id).await,
        }
    }

    pub async fn get_media_overview(
        &self,
        server_id: String,
        item_id: String,
    ) -> Result<MediaDetail> {
        let server = self.media_server(&server_id).await?;
        self.overview_for_server(&server, &item_id).await
    }

    async fn overview_for_server(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        match server.server_type {
            ServerType::Plex => self.plex.get_overview(server, item_id).await,
            _ => self.jellyfin.get_overview(server, item_id).await,
        }
    }
}

impl CinlumEngine {
    async fn search_ungrouped(&self, query: String) -> Result<SearchResults> {
        let servers = self.list_servers()?;
        let mut merged = SearchResults {
            failed_servers: vec![],
            movies: vec![],
            shows: vec![],
            episodes: vec![],
            music: vec![],
            people: vec![],
        };
        use futures_util::{StreamExt, stream};
        let names: Vec<_> = servers.iter().map(|s| s.name.clone()).collect();
        let responses = stream::iter(servers)
            .map(|server| self.search_connection(server, &query))
            .buffered(8)
            .collect::<Vec<_>>()
            .await;
        let mut succeeded = false;
        let mut error = None;
        for (name, response) in names.into_iter().zip(responses) {
            match response {
                Ok(mut r) => {
                    succeeded = true;
                    merged.movies.append(&mut r.movies);
                    merged.shows.append(&mut r.shows);
                    merged.episodes.append(&mut r.episodes);
                    merged.music.append(&mut r.music);
                    merged.people.append(&mut r.people);
                }
                Err(e) => {
                    merged.failed_servers.push(name);
                    error = Some(e);
                }
            }
        }
        if !succeeded && let Some(error) = error {
            return Err(error);
        }
        Ok(merged)
    }

    async fn search_excluding(
        &self,
        query: String,
        excluded: Option<(String, String)>,
    ) -> Result<SearchResults> {
        let mut merged = self.search_ungrouped(query).await?;
        if let Some((server, item)) = excluded {
            let other =
                |candidate: &MediaItem| candidate.server_id != server || candidate.id != item;
            merged.movies.retain(other);
            merged.episodes.retain(other);
        }
        merged.movies = dedup::deduplicate_continue_watching(merged.movies);
        merged.shows = dedup::deduplicate_continue_watching(merged.shows);
        merged.episodes = dedup::deduplicate_continue_watching(merged.episodes);
        merged.music = dedup::deduplicate_continue_watching(merged.music);
        let mut seen = std::collections::HashSet::new();
        merged.people.retain(|p| seen.insert(p.name.to_lowercase()));
        Ok(merged)
    }

    // With no MediaSources, Jellyfin and Emby expose the item itself as
    // the source. Never reinterpret a missing explicit edition this way.
    fn implicit_source(detail: &MediaDetail) -> Option<&str> {
        (detail.versions.is_empty()
            && matches!(
                detail.item.server_type,
                ServerType::Jellyfin | ServerType::Emby
            ))
        .then_some(detail.item.id.as_str())
    }

    fn video_session(
        &self,
        server: &ServerConnection,
        detail: &MediaDetail,
        version_id: Option<&str>,
        quality: TranscodeQuality,
    ) -> Result<PlaybackSessionInfo> {
        match server.server_type {
            ServerType::Plex => self
                .plex
                .build_playback_session(server, detail, version_id, quality),
            ServerType::Jellyfin | ServerType::Emby => self
                .jellyfin
                .build_playback_session(server, detail, version_id, quality),
        }
    }

    fn download_directory(&self, profile: &ProfileContext) -> Result<PathBuf> {
        let settings = self.storage.get_settings(&profile.id)?;
        Ok(if settings.download_directory.is_empty() {
            self.data_dir.join("downloads").join(&profile.id)
        } else {
            PathBuf::from(&settings.download_directory)
        })
    }

    // Reconstruct candidates locally. Never contact an alternate to guess
    // where a partial file came from or persist an authenticated source URL.
    fn restore_download_mount(
        &self,
        row: &DownloadItem,
        resolved: &mut ServerConnection,
        detail: &MediaDetail,
        version: &str,
        fingerprint: &str,
    ) -> Result<()> {
        let registered = self
            .storage
            .get_server_for_profile(&row.server_id, &row.profile_id)?;
        for base in std::iter::once(registered.base_url).chain(registered.alternate_urls) {
            let mut candidate = resolved.clone();
            candidate.base_url = base;
            let Ok(session) = self.video_session(
                &candidate,
                detail,
                Some(version),
                TranscodeQuality::Original,
            ) else {
                continue;
            };
            let headers = session
                .headers
                .into_iter()
                .map(|kv| (kv.key, kv.value))
                .collect::<Vec<_>>();
            if crate::services::downloads::source_fingerprint(row, &session.stream_url, &headers)
                == fingerprint
            {
                *resolved = candidate;
                return Ok(());
            }
        }
        Err(CinlumError::InvalidInput {
            message: crate::services::downloads::RESTART_REQUIRED.into(),
        })
    }

    async fn retry_download(&self, download_id: String, mode: RetryMode) -> Result<DownloadItem> {
        let context = self.profile_context()?;
        let missing = || CinlumError::NotFound {
            message: "The paused download or its edition is no longer available.".into(),
        };
        let row = self
            .downloads
            .list_downloads(&context.id)?
            .into_iter()
            .find(|d| {
                d.id == download_id
                    && matches!(d.status, DownloadStatus::Paused | DownloadStatus::Failed)
            })
            .ok_or_else(missing)?;
        let (server, owner) = {
            let session = self.profile_session.lock().unwrap();
            self.require_profile_context(&session, &context)?;
            let server = self
                .storage
                .get_server_for_profile(&row.server_id, &context.id)?;
            let owner = ProgressOwner::from(&server);
            if row.progress_owner.as_ref().is_some_and(|saved| {
                *saved != owner && !crate::storage::legacy_plex_download_owner(saved, &owner)
            }) {
                return Err(CinlumError::InvalidInput {
                    message: "Reconnect the original account to retry this download.".into(),
                });
            }
            // Only a worker-verified completion for this account and exact
            // edition can finish locally. Restart always requests new bytes.
            if mode == RetryMode::Resume
                && row.progress_owner.as_ref() == Some(&owner)
                && let Some(version) = row.version_id.as_deref().filter(|v| !v.is_empty())
                && crate::storage::matches_download_edition(
                    &row,
                    &crate::storage::scoped_download_id(
                        &context.id,
                        &row.server_id,
                        &row.item_id,
                        version,
                    ),
                )
                && let Some(completed) = self.downloads.recover_completion(&row)?
            {
                return Ok(completed);
            }
            (server, owner)
        };
        let server = self.reachable_media_server(server).await?;
        let (detail, mut resolved, _) = self
            .playback_detail_for_server(&server, &row.item_id)
            .await?;
        if detail.item.id != row.item_id {
            return Err(missing());
        }
        let version = detail
            .versions
            .iter()
            .map(|v| v.id.as_str())
            .chain(Self::implicit_source(&detail))
            .find(|id| {
                let edition = crate::storage::scoped_download_id(
                    &context.id,
                    &row.server_id,
                    &row.item_id,
                    id,
                );
                crate::storage::matches_download_edition(&row, &edition)
            })
            .map(str::to_owned)
            .ok_or_else(|| CinlumError::NotFound {
                message: "The original edition is unavailable. Select an edition again to start a new download.".into(),
            })?;
        if resolved.plex_linked {
            if mode == RetryMode::Resume
                && let Some(state) = self
                    .storage
                    .download_resume_state(&row.id, &row.profile_id)?
            {
                self.restore_download_mount(
                    &row,
                    &mut resolved,
                    &detail,
                    &version,
                    &state.source_fingerprint,
                )?;
            } else {
                self.plex.select_download_mount(&mut resolved).await?;
            }
        }
        let session = self.video_session(
            &resolved,
            &detail,
            Some(&version),
            TranscodeQuality::Original,
        )?;
        let profile_session = self.profile_session.lock().unwrap();
        self.require_profile_context(&profile_session, &context)?;
        if session.version_id != version
            || session.progress_owner.as_ref() != Some(&owner)
            || ProgressOwner::from(
                &self
                    .storage
                    .get_server_for_profile(&row.server_id, &context.id)?,
            ) != owner
        {
            return Err(missing());
        }
        self.downloads.retry(
            row,
            session,
            detail.item.duration_ms,
            self.download_directory(&context)?,
            mode,
            resolved
                .plex_linked
                .then(|| (Arc::clone(&self.plex), resolved)),
        )
    }

    async fn enqueue_for_profile(
        &self,
        profile: ProfileContext,
        item: MediaItem,
        version_id: Option<String>,
    ) -> Result<DownloadItem> {
        let (detail, session, _, source) = self
            .prepare_video_source(
                item.server_id.clone(),
                item.id.clone(),
                version_id.clone(),
                TranscodeQuality::Original,
                false,
            )
            .await?;
        let profile_session = self.profile_session.lock().unwrap();
        self.require_profile_context(&profile_session, &profile)?;
        if session.is_offline {
            return self
                .storage
                .completed_copy(
                    &profile.id,
                    &item.server_id,
                    &item.id,
                    version_id.as_deref(),
                    false,
                )?
                .ok_or_else(|| CinlumError::NotFound {
                    message: "The downloaded file is no longer available.".into(),
                });
        }
        let item = detail.map(|d| d.item).unwrap_or(item);
        if version_id
            .as_ref()
            .is_some_and(|id| id != &session.version_id)
        {
            return Err(CinlumError::NotFound {
                message: "This edition is no longer available.".into(),
            });
        }
        let owner = session
            .progress_owner
            .ok_or_else(|| CinlumError::InvalidInput {
                message: "Download source has no provider account.".into(),
            })?;
        let current = self
            .storage
            .get_server_for_profile(&item.server_id, &profile.id)?;
        if ProgressOwner::from(&current) != owner {
            return Err(CinlumError::InvalidInput {
                message: "The download account changed. Please retry.".into(),
            });
        }
        let dl_dir = self.download_directory(&profile)?;
        let headers: Vec<(String, String)> = session
            .headers
            .into_iter()
            .map(|kv| (kv.key, kv.value))
            .collect();
        let source = source.ok_or_else(|| CinlumError::InvalidInput {
            message: "Download source is unavailable.".into(),
        })?;
        self.downloads.enqueue(
            &item,
            DownloadRequest {
                url: session.stream_url,
                headers,
                linked_source: source.plex_linked.then(|| (Arc::clone(&self.plex), source)),
            },
            dl_dir,
            owner,
            &session.version_id,
        )
    }

    fn require_tune_owner(&self, context: &ProfileContext, owner: &ProgressOwner) -> Result<()> {
        let session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, context)?;
        if self.playback_server(owner)?.is_none() {
            return Err(CinlumError::Auth {
                message: "The channel's server or account changed. Please tune again.".into(),
            });
        }
        Ok(())
    }

    fn profile_context(&self) -> Result<ProfileContext> {
        let session = self.profile_session.lock().unwrap();
        Ok(ProfileContext {
            id: self.storage.active_profile()?.id,
            revision: session.revision,
        })
    }

    fn require_profile_context(
        &self,
        session: &ProfileSession,
        context: &ProfileContext,
    ) -> Result<()> {
        if session.revision != context.revision || self.storage.active_profile()?.id != context.id {
            return Err(CinlumError::Auth {
                message: "Your profile changed. Please try again.".into(),
            });
        }
        Ok(())
    }

    fn retire_profile_session(&self, session: &mut ProfileSession) {
        session.revision = session.revision.wrapping_add(1);
        session.pending_room = None;
        session.latest_room_request = None;
        session.pending_quick = None;
        session.pending_plex_pin = None;
        self.remote.stop();
        self.discord.clear_presence();
        self.watch_together.leave_room();
    }

    fn begin_sign_in(&self, provider: SignInProvider) -> Result<(ProfileContext, u64)> {
        let mut session = self.profile_session.lock().unwrap();
        let context = ProfileContext {
            id: self.storage.active_profile()?.id,
            revision: session.revision,
        };
        let attempt = if matches!(provider, SignInProvider::Plex) {
            session.pending_plex_pin = None;
            &mut session.plex_attempt
        } else {
            session.pending_quick = None;
            &mut session.quick_attempt
        };
        *attempt = attempt.wrapping_add(1);
        Ok((context, *attempt))
    }

    fn expired_quick() -> CinlumError {
        CinlumError::Auth {
            message: "Quick Connect expired. Please start again.".into(),
        }
    }

    fn require_quick(session: &ProfileSession, attempt: u64) -> Result<()> {
        if !session
            .pending_quick
            .as_ref()
            .is_some_and(|q| q.attempt == attempt)
        {
            return Err(Self::expired_quick());
        }
        Ok(())
    }

    fn commit_sign_in(
        &self,
        profile: &ProfileContext,
        conn: ServerConnection,
        quick: Option<u64>,
    ) -> Result<ServerConnection> {
        let mut session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, profile)?;
        if let Some(attempt) = quick {
            Self::require_quick(&session, attempt)?;
        }
        self.storage.upsert_server(&conn)?;
        if quick.is_some() {
            session.pending_quick = None;
        }
        Ok(conn)
    }

    fn remember_plex_pin(&self, pin_id: i64, context: ProfileContext, attempt: u64) -> Result<()> {
        let mut session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, &context)?;
        if session.plex_attempt != attempt {
            return Err(CinlumError::Auth {
                message: "This Plex sign-in was replaced.".into(),
            });
        }
        session.pending_plex_pin = Some((pin_id, context));
        Ok(())
    }

    fn pending_plex_context(&self, pin_id: i64) -> Result<(ProfileContext, u64)> {
        let session = self.profile_session.lock().unwrap();
        let context = session
            .pending_plex_pin
            .as_ref()
            .filter(|(pending, _)| *pending == pin_id)
            .map(|(_, context)| context)
            .ok_or_else(|| CinlumError::Auth {
                message: "This Plex sign-in expired. Please start again.".into(),
            })?;
        self.require_profile_context(&session, context)?;
        Ok((context.clone(), session.plex_attempt))
    }

    fn finish_plex_pin(&self, pin_id: i64, context: &ProfileContext, attempt: u64) -> Result<()> {
        let mut session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, context)?;
        if session.plex_attempt != attempt
            || !session
                .pending_plex_pin
                .as_ref()
                .is_some_and(|(pending, _)| *pending == pin_id)
        {
            return Err(CinlumError::Auth {
                message: "This Plex sign-in expired. Please start again.".into(),
            });
        }
        session.pending_plex_pin = None;
        Ok(())
    }

    fn offline_watch_replay(
        &self,
        profile_id: &str,
    ) -> Result<Vec<(crate::storage::OfflineWatchEntry, ServerConnection)>> {
        let mut replay = Vec::new();
        for entry in self.storage.take_offline_watch_queue(profile_id)? {
            if self.watch_row_is_live(entry.0)? {
                continue;
            }
            match self.storage.get_server_for_profile(&entry.1, profile_id) {
                Ok(server) if self.storage.watch_entry_matches(entry.0, &server)? => {
                    replay.push((entry, server))
                }
                Ok(_) => {}
                Err(CinlumError::NotFound { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(replay)
    }

    // Plex resolves the route once at the request boundary. For temporary
    // addresses linked_plex_client rechecks the owner and current token after
    // the identity probe, including during offline replay.
    async fn send_progress(
        &self,
        server: &ServerConnection,
        item_id: &str,
        position_ms: i64,
        duration_ms: i64,
        state: &str,
    ) -> Result<()> {
        match server.server_type {
            ServerType::Plex => {
                self.plex
                    .report_progress(server, item_id, position_ms, duration_ms, state)
                    .await
            }
            ServerType::Jellyfin | ServerType::Emby => {
                self.jellyfin
                    .report_progress(server, item_id, position_ms, state)
                    .await
            }
        }
    }

    async fn send_watched(
        &self,
        server: &ServerConnection,
        item_id: &str,
        watched: bool,
        manual: Option<&ProgressOwner>,
    ) -> Result<()> {
        let before_send = || {
            if let Some(owner) = manual {
                self.storage.mark_watch_attempt(owner, item_id)?;
            }
            Ok(())
        };
        match server.server_type {
            ServerType::Plex => {
                self.plex
                    .set_watched_after_route(server, item_id, watched, before_send)
                    .await
            }
            ServerType::Jellyfin | ServerType::Emby => {
                before_send()?;
                self.jellyfin.set_watched(server, item_id, watched).await
            }
        }?;
        let _ = self
            .storage
            .expire_library_cache(&server.id, &server.profile_id);
        Ok(())
    }

    fn acknowledge_offline_watch_state(&self, id: i64, result: Result<()>) -> Result<bool> {
        if result.is_err() {
            return Ok(false);
        }
        self.storage.delete_offline_watch_entry(id)?;
        Ok(true)
    }

    fn record_recent_room(
        &self,
        context: &ProfileContext,
        generation: u64,
        code: &str,
        title: Option<&str>,
        relay: &str,
    ) -> Result<()> {
        let session = self.profile_session.lock().unwrap();
        self.require_profile_context(&session, context)?;
        let storage = self.storage.clone();
        let profile = context.id.clone();
        let code = code.to_owned();
        let relay = relay.to_owned();
        if !self.watch_together.track_history(
            generation,
            title,
            Box::new(move |confirmed| {
                storage.upsert_recent_watch_room(&profile, &code, confirmed, &relay)
            }),
        ) {
            return Err(cancelled_room_request());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "profile_isolation_tests.rs"]
mod profile_isolation_tests;

#[cfg(test)]
mod home_tests {
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn mock_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let path = request.split_whitespace().nth(1).unwrap_or("");
                    let body = if path.starts_with("/identity") {
                        r#"{"MediaContainer":{"machineIdentifier":"test"}}"#
                    } else if path.starts_with("/playlists") {
                        r#"{"MediaContainer":{"Metadata":[{"ratingKey":"list","type":"playlist","title":"My list"}]}}"#
                    } else if path.starts_with("/livetv/dvrs") {
                        r#"{"MediaContainer":{"Dvr":[{"key":17,"lineup":"demo"}]}}"#
                    } else if path.starts_with("/livetv/epg/channels") {
                        r#"{"MediaContainer":{"Channel":[{"identifier":"news","title":"News"}]}}"#
                    } else if path.contains("/recentlyAdded") {
                        r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","title":"Example Movie","type":"movie","year":2026}]}}"#
                    } else if path.starts_with("/library/sections") {
                        r#"{"MediaContainer":{"Directory":[{"key":"1","title":"Movies","type":"movie"}]}}"#
                    } else if path.starts_with("/hubs") {
                        r#"{"MediaContainer":{"Hub":[{"hubIdentifier":"home.movies.recent","title":"Recently Added Movies","Metadata":[{"ratingKey":"1","title":"Example Movie","type":"movie","year":2026}]}]}}"#
                    } else if path.starts_with("/butler/OptimizeDatabase") {
                        assert!(request.starts_with("POST /butler/OptimizeDatabase "));
                        assert!(request.to_lowercase().contains("content-length: 0"));
                        ""
                    } else {
                        "{}"
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        (url, handle)
    }
    #[test]
    fn watchlist_association_tracks_attempts_across_instances() {
        let dir = tempfile::tempdir().unwrap();
        let open = || CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let reader = open();
        let writer = open();
        let plex = server("http://fixture.invalid".into(), "fixture");
        let capture = || reader.plex_watchlist_association(&plex, "42").unwrap();
        let initial = capture();
        let scope = MetadataScope::for_server(&plex);
        let different = writer
            .storage
            .begin_plex_match(&scope, "unrelated", None)
            .unwrap();
        assert_eq!(capture(), initial);
        writer.storage.reject_plex_match(different).unwrap();
        let first = writer
            .storage
            .begin_plex_match(&scope, "42", Some("new"))
            .unwrap();
        assert_ne!(capture(), initial);
        writer.storage.reject_plex_match(first).unwrap();
        assert_eq!(capture(), initial);

        let confirmed = || {
            let attempt = writer
                .storage
                .begin_plex_match(&scope, "42", Some("selected"))
                .unwrap();
            writer.storage.finish_plex_match(attempt, true).unwrap();
            capture()
        };
        let old = confirmed();
        assert!(old.needs_lookup());
        // Both are FreshLookup. The attempt number distinguishes them.
        assert_ne!(old, confirmed());
        let before_unmatch = capture();
        writer.storage.begin_plex_match(&scope, "42", None).unwrap();
        assert_ne!(capture(), before_unmatch);
    }

    fn server(url: String, id: &str) -> ServerConnection {
        ServerConnection {
            plex_linked: false,
            id: id.into(),
            name: id.into(),
            server_type: ServerType::Plex,
            base_url: url,
            alternate_urls: vec![],
            access_token: "test".into(),
            user_id: None,
            machine_id: "test".into(),
            is_owned: true,
            is_online: true,
            profile_id: "default".into(),
        }
    }

    #[tokio::test]
    async fn resume_promotes_only_the_verified_account_and_edition_while_offline() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut connection = server(format!("http://{}", listener.local_addr().unwrap()), "plex");
        connection.user_id = Some("original".into());
        engine.add_manual_server(connection.clone()).unwrap();
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_final BEFORE UPDATE OF status ON downloads
             WHEN NEW.status='completed' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
        let item: MediaItem = serde_json::from_value(serde_json::json!({
            "server_id":"plex","server_name":"Fixture","server_type":"Plex","id":"movie",
            "media_type":"Movie","title":"Movie","duration_ms":90000,"view_offset_ms":0,
            "is_watched":false,"is_favorite":false,"genres":[],"external_ids":{},"alternate_copies":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false}
        })).unwrap();
        let row = engine
            .downloads
            .enqueue(
                &item,
                DownloadRequest {
                    url: format!("{}/part", connection.base_url),
                    headers: vec![],
                    linked_source: None,
                },
                dir.path().to_owned(),
                ProgressOwner::from(&connection),
                "edition",
            )
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            assert!(request.starts_with("GET /part "), "{request}");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew")
                .await
                .unwrap();
        })
        .await
        .expect("Expected GET /part was not received or completed in time");
        drop(listener);
        tokio::time::timeout(Duration::from_secs(5), async {
            while engine.list_downloads().unwrap()[0].status != DownloadStatus::Failed {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        db.execute_batch("DROP TRIGGER reject_final").unwrap();
        let mut other = connection.clone();
        other.user_id = Some("other".into());
        engine.add_manual_server(other).unwrap();
        assert!(matches!(
            engine.resume_download(row.id.clone()).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        engine.add_manual_server(connection).unwrap();
        let mut changed = row.clone();
        changed.version_id = Some("other".into());
        engine.storage.upsert_download(&changed).unwrap();
        assert!(engine.resume_download(row.id.clone()).await.is_err());
        engine.storage.upsert_download(&row).unwrap();
        assert!(engine.restart_download(row.id.clone()).await.is_err());
        let completed = engine.resume_download(row.id.clone()).await.unwrap();
        assert_eq!(completed.status, DownloadStatus::Completed);
        assert_eq!(completed.version_id, row.version_id);
        assert_eq!(completed.progress_owner, row.progress_owner);
        assert_eq!(completed.downloaded_bytes, 3);
        assert_eq!(
            std::fs::read(completed.local_path.unwrap()).unwrap(),
            b"new"
        );
        assert_eq!(
            engine.list_downloads().unwrap()[0].status,
            DownloadStatus::Completed
        );
    }

    fn linked_numeric_fixture(
        dir: &tempfile::TempDir,
        listener: &TcpListener,
        alias: &str,
        numeric: &str,
    ) -> (Arc<CinlumEngine>, ServerConnection) {
        let mut engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        Arc::get_mut(&mut engine).unwrap().plex = linked_plex_client(
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap())),
            &engine.storage,
        );
        // Even a legacy ID without the discovery prefix is account-linked.
        let mut saved = server(alias.into(), "legacy-linked-test");
        saved.alternate_urls = vec![numeric.into()];
        let saved = store_linked_server(&engine, &saved);
        (engine, saved)
    }

    fn store_linked_server(engine: &CinlumEngine, saved: &ServerConnection) -> ServerConnection {
        let profile = engine.active_profile().unwrap();
        engine
            .storage
            .commit_plex_link(crate::storage::PlexLinkUpdate {
                local: &profile.id,
                owner: &profile,
                member: &profile,
                account_token: "account",
                member_token: "member",
                servers: std::slice::from_ref(saved),
                expected_revision: None,
            })
            .unwrap();
        // Committing the link assigns the provider user ID used by history.
        engine.storage.get_server(&saved.id).unwrap()
    }

    #[tokio::test]
    async fn linked_file_probe_serializes_credential_changes_across_engines() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let (engine, saved) = linked_numeric_fixture(&dir, &listener, alias, numeric);
        let other = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile = other.active_profile().unwrap();
        let mut replacement = saved.clone();
        replacement.access_token = "replacement".into();
        for user in [saved.user_id.clone(), Some("other".into())] {
            let mut manual = replacement.clone();
            manual.user_id = user;
            assert!(matches!(
                other.add_manual_server(manual),
                Err(CinlumError::InvalidInput { .. })
            ));
        }
        let relink = || {
            other
                .storage
                .commit_plex_link(crate::storage::PlexLinkUpdate {
                    local: &profile.id,
                    owner: &profile,
                    member: &profile,
                    account_token: "account",
                    member_token: "renewed",
                    servers: std::slice::from_ref(&replacement),
                    expected_revision: None,
                })
        };
        let edition =
            serde_json::from_value(json!({"id":"1","part_id":"2","title":"Edition","streams":[]}))
                .unwrap();
        let session = serde_json::from_value(json!({
            "stream_url":format!("{alias}/library/parts/2/file"),"version_id":"1","headers":[],
            "audio_streams":[],"subtitle_streams":[],"chapters":[],"markers":[],
            "resume_position_ms":0,"is_direct_play":true,"is_offline":false
        }))
        .unwrap();
        let provider = async {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                if request.starts_with("CONNECT ") {
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                    continue;
                }
                let body = if request.starts_with("GET http://account.invalid/api/v2/resources?") {
                    json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                        "httpsRequired":false,"connections":[{"uri":alias},{"uri":numeric}]}])
                    .to_string()
                } else if request.starts_with(&format!("GET {numeric}/identity ")) {
                    json!({"MediaContainer":{"machineIdentifier":"test"}}).to_string()
                } else {
                    assert!(request.starts_with(&format!("GET {numeric}/library/parts/2/file?")));
                    assert!(matches!(relink(), Err(CinlumError::Network { .. })));
                    assert!(matches!(
                        other.remove_server(saved.id.clone()),
                        Err(CinlumError::Network { .. })
                    ));
                    assert_eq!(
                        engine.plex.route_member(&saved).unwrap().as_deref(),
                        Some("member")
                    );
                    "x".to_owned()
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let route = tokio::select! {
            _ = provider => unreachable!(),
            route = engine.plex.resolve_direct_play_route(&saved, alias, &edition, &session, Some("member")) => route.unwrap(),
            _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("file probe did not complete"),
        };
        assert_eq!(route.base, numeric);
        assert!(matches!(relink(), Err(CinlumError::Network { .. })));
        drop(route);
        relink().unwrap();
        assert!(engine.plex.route_member(&saved).is_err());
        other.remove_server(saved.id.clone()).unwrap();
        other.add_manual_server(saved.clone()).unwrap();
        assert!(engine.plex.route_member(&saved).is_err());
        let manual = engine.storage.get_server(&saved.id).unwrap();
        assert_eq!(engine.plex.route_member(&manual).unwrap(), None);
    }

    #[tokio::test]
    async fn subtitle_refresh_rechecks_registration_after_the_playing_route_probe() {
        use serde_json::json;
        use std::cell::Cell;
        let metadata = "http://metadata.invalid:32400";
        let numeric = "http://10.20.30.40:32400";
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        for case in ["unchanged", "remove_playing", "remove_both"] {
            let dir = tempfile::tempdir().unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (engine, mut saved) = linked_numeric_fixture(&dir, &listener, metadata, numeric);
            saved.alternate_urls.push(alias.into());
            let saved = store_linked_server(&engine, &saved);
            let other = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let probed = Cell::new(false);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let url = request.split_whitespace().nth(1).unwrap();
                    let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                        json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                            "httpsRequired":false,"connections":[{"uri":alias},{"uri":numeric}]}])
                    } else if url.ends_with("/identity") {
                        if url.starts_with(numeric) {
                            assert!(!request.to_ascii_lowercase().contains("x-plex-token"));
                            probed.set(true);
                            if case != "unchanged" {
                                let mut replacement = saved.clone();
                                replacement.alternate_urls.retain(|route| route != numeric);
                                if case == "remove_both" {
                                    replacement.base_url = alias.into();
                                    replacement.alternate_urls.clear();
                                }
                                store_linked_server(&other, &replacement);
                                assert!(engine.plex.route_link_current(&saved, Some("member")));
                            }
                        }
                        json!({"MediaContainer":{"machineIdentifier":"test"}})
                    } else {
                        assert!(url.starts_with(&format!("{metadata}/library/metadata/42?")));
                        json!({"MediaContainer":{"Metadata":[{"ratingKey":"42","type":"movie","title":"Film",
                            "Media":[{"id":1,"Part":[{"id":2,"key":"/parts/movie","Stream":[
                                {"streamType":3,"key":"/captions"}]}]}]}]}})
                    }.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let refresh = async {
                let detail = engine
                    .get_media_playback_detail(saved.id.clone(), "42".into())
                    .await
                    .unwrap();
                let mut playing = saved.clone();
                playing.base_url = numeric.into();
                let session = engine
                    .video_session(&playing, &detail, None, TranscodeQuality::Original)
                    .unwrap();
                let part = crate::clients::plex::PlexPlaybackPart::capture(
                    numeric,
                    "42",
                    &detail.versions,
                    &session,
                )
                .unwrap();
                engine
                    .refresh_playback_detail(saved.id.clone(), "42".into(), &session, Some(&part))
                    .await
            };
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = refresh => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("subtitle refresh stalled during {case}"),
            };
            assert!(probed.get());
            if case == "remove_both" {
                assert!(matches!(
                    result,
                    Err(crate::engine::PlaybackRefreshError::Request(
                        CinlumError::Network { .. }
                    ))
                ));
            } else {
                let expected = if case == "unchanged" {
                    numeric
                } else {
                    metadata
                };
                assert_eq!(
                    result.unwrap().versions[0].streams[0].external_url,
                    Some(format!("{expected}/captions?X-Plex-Token=test"))
                );
            }
        }
    }

    // Dispatch is protected through response headers. Pause the body so a
    // second engine can refresh the registration during the Up Next read.
    async fn begin_season_response(
        socket: &mut tokio::net::TcpStream,
        other: &CinlumEngine,
        profile: &str,
    ) {
        assert!(other.storage.plex_link_lock(profile, true).is_err());
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        while other.storage.plex_link_lock(profile, true).is_err() {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn playback_rechecks_the_registration_after_up_next_and_before_handoff() {
        use serde_json::json;
        use std::cell::Cell;
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let alternate = "http://alternate.invalid:32400";
        for case in [
            "withdraw",
            "recover",
            "new_alternate",
            "reclassify_original",
            "reclassify_transcode",
            "reclassify_denied",
            "new_alias",
            "new_alias_withdraw_hls",
            "new_alias_withdraw_file",
            "new_alias_withdraw_both",
            "after_probe",
            "unchanged",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let new_alias = case.starts_with("new_alias");
            let metadata = if new_alias { alternate } else { numeric };
            let (engine, mut saved) = linked_numeric_fixture(&dir, &listener, metadata, alias);
            let reclassify = case.starts_with("reclassify");
            if new_alias || reclassify {
                saved.alternate_urls.clear();
                saved = store_linked_server(&engine, &saved);
            }
            if case == "recover" {
                saved.alternate_urls.push(alternate.into());
                saved = store_linked_server(&engine, &saved);
            }
            let other = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let withdraw = || {
                let mut replacement = saved.clone();
                replacement.base_url = alias.into();
                replacement.alternate_urls.retain(|url| url != alias);
                if case == "new_alternate" {
                    replacement.alternate_urls.push(alternate.into());
                }
                store_linked_server(&other, &replacement);
                assert!(engine.plex.route_link_current(&saved, Some("member")));
            };
            let season = Cell::new(false);
            let probed = Cell::new(false);
            let hls_identity = Cell::new(false);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let url = request.split_whitespace().nth(1).unwrap();
                    let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                        if case == "after_probe" && probed.get() {
                            withdraw();
                        }
                        if new_alias {
                            let mut connections = vec![
                                json!({"uri":alias,"address":"10.20.30.40","port":32400,"local":true,"relay":false}),
                            ];
                            if case != "new_alias_withdraw_hls" || !probed.get() {
                                connections.push(json!({"uri":alternate}));
                            }
                            if hls_identity.get() {
                                match case {
                                    "new_alias_withdraw_file" => {
                                        connections.retain(|c| c["uri"] != alias)
                                    }
                                    "new_alias_withdraw_both" => connections.clear(),
                                    _ => {}
                                }
                            }
                            json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                                "httpsRequired":false,"connections":connections}]).to_string()
                        } else {
                            // Plex still lists the address. Only local registration changed.
                            json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                            "httpsRequired":case == "reclassify_denied","connections":[{"uri":alias},{"uri":numeric},{"uri":alternate}]}])
                        .to_string()
                        }
                    } else if url.ends_with("/identity") {
                        if probed.get() && url == format!("{alternate}/identity") {
                            hls_identity.set(true);
                        }
                        json!({"MediaContainer":{"machineIdentifier":"test"}}).to_string()
                    } else if url.starts_with(&format!("{metadata}/library/metadata/episode?")) {
                        json!({"MediaContainer":{"Metadata":[{"ratingKey":"episode","type":"episode",
                            "title":"Episode","parentRatingKey":"season","index":1,
                            "Media":[{"id":1,"container":"mp4","Part":[{"id":7,"key":"/parts/7/file.mp4","Stream":[]}]}]}]}}).to_string()
                    } else if url.starts_with(&format!("{metadata}/library/metadata/season?")) {
                        assert!(!probed.get());
                        season.set(true);
                        begin_season_response(&mut socket, &other, &saved.profile_id).await;
                        if new_alias || reclassify {
                            let mut replacement = saved.clone();
                            replacement.alternate_urls.push(alias.into());
                            store_linked_server(&other, &replacement);
                        } else if matches!(case, "withdraw" | "recover" | "new_alternate") {
                            withdraw();
                        }
                        socket.write_all(b"{}").await.unwrap();
                        continue;
                    } else if new_alias
                        && url.starts_with(&format!("{alternate}/parts/7/file.mp4?"))
                    {
                        socket.write_all(b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    } else {
                        assert!(season.get());
                        assert_ne!(case, "withdraw");
                        let expected = if matches!(case, "recover" | "new_alternate") {
                            alternate
                        } else {
                            numeric
                        };
                        assert!(url.starts_with(&format!("{expected}/parts/7/file.mp4?")));
                        probed.set(true);
                        "x".to_owned()
                    };
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let quality = if case == "reclassify_transcode" {
                TranscodeQuality::P720Mbps4
            } else {
                TranscodeQuality::Original
            };
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = engine.prepare_video_playback(saved.id.clone(), "episode".into(), None, quality) => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("playback stalled during {case}"),
            };
            assert!(season.get());
            assert_eq!(
                probed.get(),
                !matches!(
                    case,
                    "withdraw" | "reclassify_denied" | "reclassify_transcode"
                ),
                "{case}"
            );
            if matches!(
                case,
                "withdraw" | "after_probe" | "new_alias_withdraw_both" | "reclassify_denied"
            ) {
                assert!(matches!(result, Err(CinlumError::Network { .. })));
            } else {
                let (_, session) = result.unwrap();
                assert_eq!(
                    hls_identity.get(),
                    matches!(case, "new_alias" | "new_alias_withdraw_file")
                );
                let expected = if matches!(
                    case,
                    "recover" | "new_alternate" | "new_alias_withdraw_file"
                ) {
                    alternate
                } else {
                    numeric
                };
                assert!(session.stream_url.starts_with(expected));
                let hls = if case == "new_alias" {
                    alternate
                } else {
                    expected
                };
                assert!(session.hls_stream_url.unwrap().starts_with(hls));
            }
        }
    }

    #[tokio::test]
    async fn linked_numeric_library_rechecks_each_page_before_metadata_delivery() {
        use crate::clients::plex::read_fixture_headers;
        use std::cell::Cell;
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let (engine, saved) = linked_numeric_fixture(&dir, &listener, alias, numeric);
        let query = LibraryQuery {
            server_id: saved.id.clone(),
            library_id: "1".into(),
            sort_by: "title".into(),
            sort_descending: false,
            unwatched_only: false,
            favorites_only: false,
            genre: None,
            year: None,
            letter: None,
            folder_mode: false,
            folder_id: None,
            offset: 0,
            limit: 2000,
        };
        let other = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        for change in [
            "require_https",
            "withdraw",
            "identity",
            "unchanged",
            "deregister",
            "replace",
            "lose_alias",
        ] {
            let fallback = "http://replacement.invalid:32400";
            let pages = Cell::new(0);
            let rechecks = Cell::new(0);
            let identities = Cell::new(0);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let url = request.split_whitespace().nth(1).unwrap();
                    let later = pages.get() > 0;
                    let response = if url.starts_with("http://account.invalid/api/v2/resources?") {
                        if later {
                            rechecks.set(rechecks.get() + 1);
                            if change == "lose_alias" && rechecks.get() == 1 {
                                let mut replacement = saved.clone();
                                replacement.base_url = numeric.into();
                                replacement.alternate_urls = vec![fallback.into()];
                                store_linked_server(&other, &replacement);
                            }
                        }
                        let mut connections = vec![serde_json::json!({"uri":alias})];
                        if !later || change != "withdraw" {
                            connections.push(
                                serde_json::json!({"uri":numeric,"local":true,"relay":false}),
                            );
                        }
                        serde_json::json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                            "httpsRequired":later && matches!(change, "require_https" | "lose_alias"),"connections":connections}])
                    } else if url == format!("{numeric}/identity") {
                        if later {
                            identities.set(identities.get() + 1);
                            if matches!(change, "deregister" | "replace") && identities.get() == 1 {
                                let mut replacement = saved.clone();
                                replacement.alternate_urls.clear();
                                if change == "replace" {
                                    replacement.base_url = fallback.into();
                                }
                                store_linked_server(&other, &replacement);
                            }
                        }
                        let machine = if later && change == "identity" {
                            "different"
                        } else {
                            "test"
                        };
                        serde_json::json!({"MediaContainer":{"machineIdentifier":machine}})
                    } else if url == format!("{fallback}/identity") {
                        assert!(later && matches!(change, "replace" | "lose_alias"));
                        serde_json::json!({"MediaContainer":{"machineIdentifier":"test"}})
                    } else {
                        let expected = if later && matches!(change, "replace" | "lose_alias") {
                            fallback
                        } else {
                            numeric
                        };
                        assert!(url.starts_with(&format!("{expected}/library/sections/1/all?")));
                        assert!(
                            other
                                .storage
                                .plex_link_lock(&saved.profile_id, true)
                                .is_err()
                        );
                        assert!(
                            !later || matches!(change, "unchanged" | "replace" | "lose_alias"),
                            "unauthorized second page after {change}"
                        );
                        let index = pages.get();
                        pages.set(index + 1);
                        let first =
                            serde_json::json!({"type":"movie","ratingKey":"1","title":"One"});
                        let second =
                            serde_json::json!({"type":"movie","ratingKey":"2","title":"Two"});
                        let rows = match index {
                            0 => vec![first],
                            1 => vec![second],
                            2 => vec![first, second],
                            _ => panic!("unexpected library page"),
                        };
                        serde_json::json!({"MediaContainer":{"totalSize":2,"Metadata":rows}})
                    };
                    let body = response.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = engine.get_complete_library(query.clone()) => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("numeric library fixture timed out"),
            };
            if matches!(change, "replace" | "lose_alias") {
                assert_eq!(result.unwrap().items.len(), 2);
                assert_eq!(pages.get(), 3);
                store_linked_server(&other, &saved);
            } else if change == "unchanged" {
                assert_eq!(result.unwrap().items.len(), 2);
                // Page two and the final page boundary check both revalidate.
                assert_eq!((pages.get(), rechecks.get(), identities.get()), (3, 2, 2));
            } else {
                assert!(matches!(result, Err(CinlumError::Network { .. })));
                assert_eq!((pages.get(), rechecks.get()), (1, 1));
                assert_eq!(
                    identities.get(),
                    i32::from(matches!(change, "identity" | "deregister"))
                );
                if change == "deregister" {
                    store_linked_server(&other, &saved);
                }
            }
        }
        let stored = engine.storage.get_server(&saved.id).unwrap();
        assert_eq!(stored.base_url, saved.base_url);
        assert_eq!(stored.alternate_urls, saved.alternate_urls);
    }

    #[tokio::test]
    async fn manual_plex_prefix_does_not_change_configured_transport() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        let manual = server(url, "plex-manual");
        engine.add_manual_server(manual.clone()).unwrap();
        assert_eq!(engine.plex.route_member(&manual).unwrap(), None);
        engine
            .admin_run_maintenance(manual.id.clone(), "optimize".into())
            .await
            .unwrap();
        engine
            .set_watched(manual.id.clone(), "42".into(), true)
            .await
            .unwrap();
        engine.remove_server(manual.id.clone()).unwrap();
        assert!(engine.plex.route_member(&manual).is_err());
        assert!(engine.plex.set_watched(&manual, "42", false).await.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn linked_owner_and_subtitle_writes_never_use_the_numeric_media_fallback() {
        use crate::clients::plex::read_fixture_headers;
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let (engine, saved) = linked_numeric_fixture(&dir, &listener, alias, numeric);
        let provider = async {
            // Only the HTTPS alias can be tried. Neither account discovery nor
            // an HTTP server request belongs to these operations.
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("CONNECT 10-20-30-40.certificate.plex.direct:32400 "));
                socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            }
        };
        let exercise = async {
            let id = &saved.id;
            let edit = serde_json::from_value(serde_json::json!({"title":"Film"})).unwrap();
            for result in [
                engine
                    .admin_terminate_session(id.clone(), "a".into(), "test".into())
                    .await,
                engine
                    .admin_scan_library(id.clone(), "1".into(), true)
                    .await,
                engine.admin_empty_trash(id.clone(), "1".into()).await,
                engine
                    .download_online_subtitle(id.clone(), "1".into(), "subtitle".into())
                    .await,
                engine
                    .admin_run_maintenance(id.clone(), "optimize".into())
                    .await,
                engine
                    .edit_metadata_fields(id.clone(), "1".into(), edit)
                    .await,
            ] {
                assert!(
                    matches!(result, Err(CinlumError::Network { message }) if message.contains("HTTPS"))
                );
            }
            assert_eq!(engine.storage.get_server(id).unwrap().base_url, alias);
        };
        tokio::select! {
            _ = exercise => {}
            _ = provider => unreachable!(),
            _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("owner route fixture timed out"),
        }
    }

    #[tokio::test]
    #[ignore = "run via python3 scripts/tests/plex_history_https.py for a disposable TLS endpoint"]
    async fn linked_download_https_recovery() {
        use serde_json::json;
        let port = std::env::var("CINLUM_TEST_TLS_PORT").unwrap();
        let cert = std::fs::read(std::env::var_os("CINLUM_TEST_TLS_CERT").unwrap()).unwrap();
        let alternate = format!("https://127-0-0-1.fixture.plex.direct:{port}");
        let original = "http://metadata.invalid";
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let mut engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        Arc::get_mut(&mut engine).unwrap().plex = linked_plex_client(
            PlexClient::with_fixture_certificate(&cert, Some(&proxy)),
            &engine.storage,
        );
        let mut saved = server(original.into(), "download");
        saved.alternate_urls = vec![alternate.clone()];
        let saved = store_linked_server(&engine, &saved);
        let provider = async {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let url = request.split_whitespace().nth(1).unwrap();
                let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                    json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                        "httpsRequired":true,"connections":[{"uri":original},{"uri":alternate}]}])
                } else if url == format!("{original}/identity") {
                    json!({"MediaContainer":{"machineIdentifier":"test"}})
                } else {
                    assert!(url.starts_with(&format!("{original}/library/metadata/movie?")));
                    json!({"MediaContainer":{"Metadata":[{"ratingKey":"movie","type":"movie","title":"Fixture",
                        "Media":[{"id":1,"Part":[{"id":1,"key":"/wrong"}]},
                                 {"id":2,"Part":[{"id":7,"key":"/download/7","Stream":[]}]}]}]}})
                }.to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let (detail, session, _, source) = tokio::select! {
            _ = provider => unreachable!(),
            result = engine.prepare_video_source(saved.id.clone(), "movie".into(), Some("2".into()), TranscodeQuality::Original, false) => result.unwrap(),
            _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("download selection stalled"),
        };
        assert_eq!(session.version_id, "2");
        assert!(
            session
                .stream_url
                .starts_with(&format!("{alternate}/download/7?"))
        );
        let detail = detail.unwrap();
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute(
            r#"INSERT INTO downloads(id,server_id,item_id,title,media_type_json,status,profile_id,local_path,version_id)
             VALUES('partial',?1,'movie','Fixture','"Movie"','paused',?2,'movie.mp4','2')"#,
            rusqlite::params![saved.id, saved.profile_id],
        ).unwrap();
        let row = engine
            .storage
            .list_downloads(&saved.profile_id)
            .unwrap()
            .remove(0);
        let headers = session
            .headers
            .iter()
            .map(|h| (h.key.clone(), h.value.clone()))
            .collect::<Vec<_>>();
        let digest =
            crate::services::downloads::source_fingerprint(&row, &session.stream_url, &headers);
        let mut resolved = saved.clone();
        let restore = |server: &mut ServerConnection, fingerprint: &str| {
            engine.restore_download_mount(&row, server, &detail, "2", fingerprint)
        };
        assert!(restore(&mut resolved, "different").is_err());
        restore(&mut resolved, &digest).unwrap();
        assert_eq!(resolved.base_url, alternate);
        let mut removed = saved.clone();
        removed.alternate_urls.clear();
        store_linked_server(&engine, &removed);
        assert!(restore(&mut resolved, &digest).is_err());
        assert_eq!(source.unwrap().base_url, alternate);
        assert_eq!(
            engine.storage.get_server(&saved.id).unwrap().base_url,
            original
        );
    }

    #[tokio::test]
    #[ignore = "run via python3 scripts/tests/plex_history_https.py for a disposable TLS endpoint"]
    async fn linked_hls_https_recovery() {
        use serde_json::json;
        use std::cell::Cell;
        let port: u16 = std::env::var("CINLUM_TEST_TLS_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let cert = std::fs::read(std::env::var_os("CINLUM_TEST_TLS_CERT").unwrap()).unwrap();
        let alternate = format!("https://127-0-0-1.fixture.plex.direct:{port}");
        let numeric = "http://10.20.30.40:32400";
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        for case in ["available", "missing", "new_https", "relinked"] {
            let dir = tempfile::tempdir().unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = format!("http://{}", listener.local_addr().unwrap());
            let mut engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            Arc::get_mut(&mut engine).unwrap().plex = linked_plex_client(
                PlexClient::with_fixture_certificate(&cert, Some(&proxy)),
                &engine.storage,
            );
            let mut saved = server(numeric.into(), "fixture");
            saved.alternate_urls = vec![alias.into(), "http://stale.invalid".into()];
            if case == "available" {
                saved.alternate_urls.push(alternate.clone());
            }
            let saved = store_linked_server(&engine, &saved);
            let other = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let season = Cell::new(false);
            let reconfirmed = Cell::new(false);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let url = request.split_whitespace().nth(1).unwrap();
                    let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                        reconfirmed.set(reconfirmed.get() || season.get());
                        let refreshed = matches!(case, "new_https" | "relinked");
                        let mut connections = vec![json!({"uri":alias}),json!({"uri":"http://stale.invalid"})];
                        if !refreshed || !season.get() {
                            connections.push(json!({"uri":numeric}));
                        }
                        if !refreshed || season.get() {
                            connections.push(json!({"uri":alternate}));
                        }
                        json!([{"provides":"server","clientIdentifier":"test","accessToken":"test",
                            "httpsRequired":season.get() && !refreshed,"connections":connections}])
                    } else if url == format!("{numeric}/identity") {
                        assert!(!season.get());
                        json!({"MediaContainer":{"machineIdentifier":"test"}})
                    } else if url.starts_with(&format!("{numeric}/library/metadata/episode?")) {
                        json!({"MediaContainer":{"Metadata":[{"ratingKey":"episode","type":"episode",
                            "title":"Episode","parentRatingKey":"season","index":1,
                            "Media":[{"id":1,"Part":[{"id":7,"key":"/parts/7/file.mp4","Stream":[
                                {"streamType":3,"key":"/captions"}]}]}]}]}})
                    } else {
                        // A transcode must never issue a direct file probe.
                        assert!(url.starts_with(&format!("{numeric}/library/metadata/season?")));
                        season.set(true);
                        if matches!(case, "new_https" | "relinked") {
                            begin_season_response(&mut socket, &other, &saved.profile_id).await;
                            // A second engine replaces the numeric registration
                            // while this engine is still reading the season.
                            let mut replacement = saved.clone();
                            replacement.base_url = alternate.clone();
                            replacement.alternate_urls = vec![alias.into()];
                            if case == "relinked" {
                                replacement.access_token = "replacement".into();
                            }
                            store_linked_server(&other, &replacement);
                            socket.write_all(b"{}").await.unwrap();
                            continue;
                        }
                        json!({"MediaContainer":{"Metadata":[]}})
                    }.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = async {
                    let result = engine.prepare_video_with_part(saved.id.clone(), "episode".into(), None, TranscodeQuality::P720Mbps4).await;
                    if case == "available" {
                        let (_, session, part) = result.as_ref().unwrap();
                        season.set(false);
                        let refreshed = engine.refresh_playback_detail(saved.id.clone(), "episode".into(), session, part.as_ref()).await.unwrap();
                        assert_eq!(refreshed.versions[0].streams[0].external_url, session.subtitle_streams[0].external_url);
                        season.set(true);
                    }
                    result
                } => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("HLS recovery stalled"),
            };
            assert!(season.get());
            assert_eq!(reconfirmed.get(), case != "relinked");
            if matches!(case, "available" | "new_https") {
                let (_, session, _) = result.unwrap();
                assert!(!session.is_direct_play);
                assert!(
                    session
                        .stream_url
                        .starts_with(&format!("{alternate}/video/:/transcode/"))
                );
                assert!(session.stream_url.contains("maxVideoBitrate=4000&"));
                assert_eq!(session.hls_stream_url.as_ref(), Some(&session.stream_url));
                assert_eq!(
                    session.subtitle_streams[0].external_url,
                    Some(format!("{alternate}/captions?X-Plex-Token=test"))
                );
            } else {
                assert!(matches!(result, Err(CinlumError::Network { .. })));
            }
        }
    }

    #[tokio::test]
    #[ignore = "run via python3 scripts/tests/plex_history_https.py for a disposable TLS endpoint"]
    async fn linked_history_https_proxy_replay() {
        let dir = tempfile::tempdir().unwrap();
        let port: u16 = std::env::var("CINLUM_TEST_TLS_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let cert = std::fs::read(std::env::var_os("CINLUM_TEST_TLS_CERT").unwrap()).unwrap();
        let open = || {
            let mut engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            Arc::get_mut(&mut engine).unwrap().plex = linked_plex_client(
                PlexClient::with_fixture_certificate(&cert, None),
                &engine.storage,
            );
            engine
        };
        let engine = open();
        let mut saved =
            store_linked_server(&engine, &server("http://127.0.0.1:1".into(), "fixture"));
        let owner = ProgressOwner::from(&saved);
        let old = engine
            .storage
            .stage_watch_timeline(&owner, "42", 22, false, Some(100))
            .unwrap();
        assert!(
            engine
                .set_watched(saved.id.clone(), "42".into(), false)
                .await
                .is_err()
        );
        let queued = engine
            .pending_watched_request(&owner, "42")
            .unwrap()
            .unwrap();
        assert!(!queued.request_id.is_empty() && !queued.watched);
        drop(engine);
        let engine = open();
        let mut replays = engine.subscribe_watched_replays();
        let change = engine
            .prepare_watched_change(owner.clone(), "42".into(), true)
            .unwrap();
        assert!(matches!(
            engine.deliver_watched_change_outcome(change).await,
            Ok(WatchedDelivery::Queued(CinlumError::Network { .. }))
        ));
        let replacement = engine
            .pending_watched_request(&owner, "42")
            .unwrap()
            .unwrap();
        assert_ne!(queued.request_id, replacement.request_id);
        assert!(replacement.watched);
        saved.alternate_urls = vec![format!("https://127.0.0.1:{port}")];
        store_linked_server(&engine, &saved);
        let edit = |json| serde_json::from_value::<MetadataEditFields>(json).unwrap();
        engine
            .edit_metadata_fields(saved.id.clone(), "42".into(), edit(serde_json::json!({})))
            .await
            .unwrap();
        // A read-only genre comparison can use the metadata proxy.
        engine
            .edit_metadata_fields(
                saved.id.clone(),
                "42".into(),
                edit(serde_json::json!({"genres":[]})),
            )
            .await
            .unwrap();
        for result in [
            engine
                .edit_metadata_fields(
                    saved.id.clone(),
                    "42".into(),
                    edit(serde_json::json!({"genres":[],"title":"Film"})),
                )
                .await,
            engine
                .edit_metadata_fields(
                    saved.id.clone(),
                    "42".into(),
                    edit(serde_json::json!({"year":2024})),
                )
                .await,
            engine
                .download_online_subtitle(saved.id.clone(), "42".into(), "fixture".into())
                .await,
            engine.admin_empty_trash(saved.id.clone(), "1".into()).await,
        ] {
            assert!(
                matches!(result, Err(CinlumError::Network { message }) if message.contains("Plex Direct HTTPS"))
            );
        }
        // A custom HTTPS alternate is never a fallback for the saved HTTP base.
        let standalone = engine
            .storage
            .stage_watch_timeline(&owner, "standalone", 31, false, Some(100))
            .unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
        assert_eq!(
            engine
                .storage
                .item_watch_update_id(&saved, "standalone")
                .unwrap(),
            Some(standalone)
        );
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "42").unwrap(),
            Some((true, Some(old), false))
        );
        let proxy_only = saved.clone();
        saved
            .alternate_urls
            .push(format!("https://127-0-0-1.fixture.plex.direct:{port}"));
        store_linked_server(&engine, &saved);
        // A second engine withdraws only the endpoint while the first
        // engine awaits /identity. Neither member nor credentials change.
        let other = open();
        {
            let sync = engine.sync_offline_watch_states();
            tokio::pin!(sync);
            assert!(futures_util::poll!(&mut sync).is_pending());
            store_linked_server(&other, &proxy_only);
            assert_eq!(sync.await.unwrap(), 0);
        }
        // The verified route is cached, but no longer registered.
        assert!(
            engine
                .plex
                .report_timeline(&saved, "stale", 1, 100, "paused", None)
                .await
                .is_err()
        );
        assert!(
            engine
                .plex
                .download_subtitle(&saved, "42", "stale")
                .await
                .is_err()
        );
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "42").unwrap(),
            Some((true, Some(old), false))
        );
        assert_eq!(
            engine
                .storage
                .item_watch_update_id(&saved, "standalone")
                .unwrap(),
            Some(standalone)
        );
        // Reordering a still-registered endpoint does not invalidate it.
        let mut reordered = saved.clone();
        reordered.alternate_urls.reverse();
        store_linked_server(&other, &reordered);
        engine
            .plex
            .download_subtitle(&saved, "42", "fixture")
            .await
            .unwrap();
        engine
            .admin_empty_trash(saved.id.clone(), "1".into())
            .await
            .unwrap();
        // Keep ordinary metadata on the proxy while directing only the
        // validated legacy title update to the verified write endpoint.
        let mut metadata_first = reordered.clone();
        let proxy = format!("https://127.0.0.1:{port}");
        metadata_first.alternate_urls.retain(|url| url != &proxy);
        metadata_first.base_url = proxy;
        store_linked_server(&other, &metadata_first);
        engine
            .edit_metadata_fields(
                saved.id.clone(),
                "42".into(),
                edit(serde_json::json!({"genres":[],"title":"Film"})),
            )
            .await
            .unwrap();
        store_linked_server(&other, &reordered);
        // The first actual delivery gets an unmarked 404. A generic
        // protocol header on the next 404 cannot establish rejection either.
        let change = engine
            .prepare_watched_change(owner.clone(), "42".into(), true)
            .unwrap();
        let attempted = WatchedChoice {
            request_id: change.request_id.clone(),
            owner: owner.clone(),
            item_id: "42".into(),
            watched: true,
        };
        assert_ne!(replacement.request_id, attempted.request_id);
        assert!(matches!(
            engine.deliver_watched_change_outcome(change).await,
            Ok(WatchedDelivery::Queued(CinlumError::Network { .. }))
        ));
        // Only the unrelated standalone checkpoint succeeds.
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        assert_eq!(
            engine
                .storage
                .item_watch_update_id(&saved, "standalone")
                .unwrap(),
            None
        );
        // A later click blocked by the earlier attempt is not itself queued.
        let change = engine
            .prepare_watched_change(owner.clone(), "42".into(), false)
            .unwrap();
        assert!(matches!(
            engine.deliver_watched_change_outcome(change).await,
            Err(CinlumError::Network { .. })
        ));
        assert!(replays.try_recv().is_err());
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "42").unwrap(),
            Some((true, Some(old), false))
        );
        assert_eq!(
            engine.storage.item_watch_update_id(&saved, "42").unwrap(),
            Some(old)
        );
        drop(engine);
        let engine = open();
        let mut replays = engine.subscribe_watched_replays();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        assert_eq!(
            replays.try_recv().unwrap(),
            WatchedReplay::Accepted(attempted)
        );
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "42").unwrap(),
            None
        );
        assert_eq!(
            engine.storage.item_watch_update_id(&saved, "42").unwrap(),
            None
        );
        // A direct rejection identified by the expected Plex machine
        // does retire the request.
        let change = engine
            .prepare_watched_change(owner.clone(), "42".into(), false)
            .unwrap();
        assert!(matches!(
            engine.deliver_watched_change_outcome(change).await,
            Err(CinlumError::Protocol { .. })
        ));
        assert!(replays.try_recv().is_err());
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "42").unwrap(),
            None
        );

        // A saved HTTPS base works automatically for live and queued timelines.
        let both = metadata_first.clone();
        metadata_first.alternate_urls.clear();
        let proxy = store_linked_server(&engine, &metadata_first);
        engine
            .plex_heartbeat(&owner, "live", 25, 100, true)
            .await
            .unwrap();
        engine
            .storage
            .stage_watch_timeline(&owner, "resume", 51, false, Some(100))
            .unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        use crate::clients::plex::item_actions::{Action, Outcome};
        engine
            .set_watched_for_owner(owner.clone(), "43".into(), true)
            .await
            .unwrap();
        engine
            .set_watched_for_owner(owner.clone(), "43".into(), false)
            .await
            .unwrap();
        for action in [
            Action::Dismiss,
            Action::Refresh,
            Action::Analyze,
            Action::AddToPlaylist("5".into()),
            Action::AddToCollection("6".into()),
            Action::Optimize {
                profile: "Mobile".into(),
                title: "Film".into(),
                playlist: "7".into(),
                tag: "8".into(),
                section: "section".into(),
            },
            Action::Match {
                guid: "plex://movie/test".into(),
                name: "Film".into(),
            },
            Action::Unmatch,
        ] {
            assert!(
                matches!(
                    engine
                        .plex_item_action(owner.clone(), "43".into(), action.clone())
                        .await
                        .unwrap(),
                    Outcome::Updated
                ),
                "{action:?}"
            );
        }
        let id = &proxy.id;
        engine
            .edit_metadata_fields(
                id.clone(),
                "43".into(),
                edit(serde_json::json!({"title":"Film"})),
            )
            .await
            .unwrap();
        engine
            .download_online_subtitle(id.clone(), "43".into(), "fixture".into())
            .await
            .unwrap();
        engine
            .admin_terminate_session(id.clone(), "session".into(), "test".into())
            .await
            .unwrap();
        for force in [false, true] {
            engine
                .admin_scan_library(id.clone(), "1".into(), force)
                .await
                .unwrap();
        }
        engine
            .admin_empty_trash(id.clone(), "1".into())
            .await
            .unwrap();
        for action in ["optimize", "clean_bundles"] {
            engine
                .admin_run_maintenance(id.clone(), action.into())
                .await
                .unwrap();
        }
        let both = store_linked_server(&engine, &both);
        engine
            .plex_heartbeat(&owner, "prefer-direct", 25, 100, true)
            .await
            .unwrap();
        assert_eq!(both.plex_write_proxy_key(), proxy.plex_write_proxy_key());
        store_linked_server(&engine, &proxy);
        // An opt-out must also disable a cached proxy.
        let mut settings = engine.get_settings().unwrap();
        settings
            .disabled_plex_timeline_proxies
            .push(proxy.plex_write_proxy_key().unwrap());
        engine.save_settings(settings).unwrap();
        assert!(
            engine
                .set_watched_for_owner(owner.clone(), "44".into(), false)
                .await
                .is_err()
        );
        assert!(
            engine
                .pending_watched_request(&owner, "44")
                .unwrap()
                .is_some()
        );
        assert!(
            engine
                .plex_item_action(owner.clone(), "44".into(), Action::Dismiss)
                .await
                .is_err()
        );
        assert!(
            engine
                .plex
                .report_timeline(&proxy, "live", 26, 100, "paused", None)
                .await
                .is_err()
        );

        assert!(
            engine
                .admin_empty_trash(id.clone(), "1".into())
                .await
                .is_err()
        );
        assert!(
            engine
                .plex_item_action(owner.clone(), "44".into(), Action::Refresh)
                .await
                .is_err()
        );

        // A previously blocked edit can replay once the proxy is trusted again.
        let mut settings = engine.get_settings().unwrap();
        settings.disabled_plex_timeline_proxies.clear();
        engine.save_settings(settings).unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        assert!(
            engine
                .pending_watched_request(&owner, "44")
                .unwrap()
                .is_none()
        );
    }

    // Reproduce the merge-base reader independently of the new owner code.
    fn legacy_plex_owner(server: &ServerConnection) -> ProgressOwner {
        use sha2::{Digest, Sha256};
        let identity = ("user", server.user_id.as_deref().unwrap());
        let bytes = serde_json::to_vec(&(ServerType::Plex, &server.machine_id, identity)).unwrap();
        ProgressOwner {
            server_id: server.id.clone(),
            profile_id: server.profile_id.clone(),
            account: crate::encoding::hex_lower(&Sha256::digest(bytes)),
        }
    }

    #[test]
    fn rollback_cannot_stage_a_competing_bare_plex_history() {
        for linked in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let open = || CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let engine = open();
            let mut saved = server("http://127.0.0.1:1".into(), "fixture");
            if linked {
                saved = store_linked_server(&engine, &saved);
            } else {
                saved.user_id = Some("viewer".into());
                engine.add_manual_server(saved.clone()).unwrap();
            }
            let old = legacy_plex_owner(&saved);
            let current = ProgressOwner::from(&saved);
            let row = engine
                .storage
                .stage_watch_timeline(&current, "movie", 25, false, Some(100))
                .unwrap();
            engine
                .storage
                .journal_watched_change(&current, "show", true, None)
                .unwrap();
            drop(engine);

            // Execute the previous build's statements on a separate connection.
            let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
            for item in ["movie", "show"] {
                for sql in [
                    "INSERT OR REPLACE INTO offline_watch_queue(profile_id,server_id,account,item_id,position_ms,is_watched,updated_at)
                     VALUES(?1,?2,?3,?4,50,0,1)",
                    "INSERT INTO manual_watch_changes(profile_id,server_id,account,item_id,watched,checkpoint_id)
                     VALUES(?1,?2,?3,?4,0,NULL)",
                ] {
                    let err = db.execute(sql, rusqlite::params![old.profile_id,old.server_id,old.account,item]).unwrap_err();
                    assert!(err.to_string().contains("Pending Plex history"));
                }
            }
            drop(db);
            let engine = open();
            assert_eq!(
                engine
                    .storage
                    .item_watch_update_id(&saved, "movie")
                    .unwrap(),
                Some(row)
            );
            assert_eq!(
                engine.pending_watched_choice(&current, "show").unwrap(),
                Some(true)
            );
            assert_eq!(engine.pending_watched_choice(&old, "show").unwrap(), None);
            assert!(
                engine
                    .storage
                    .journal_watched_change(&current, "show", false, None)
                    .unwrap()
            );
        }
    }

    #[test]
    fn linked_history_upgrade_preserves_checkpoint_boundary_and_download_identity() {
        let dir = tempfile::tempdir().unwrap();
        let open = || CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let engine = open();
        let saved = store_linked_server(&engine, &server("http://127.0.0.1:1".into(), "fixture"));
        let old = legacy_plex_owner(&saved);
        let current = ProgressOwner::from(&saved);
        let row = engine
            .storage
            .stage_watch_timeline(&old, "42", 25, false, Some(100))
            .unwrap();
        engine
            .storage
            .journal_watched_change(&old, "42", true, Some(row))
            .unwrap();
        let download_id = crate::storage::account_download_id("edition", &old);
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute(
            r#"INSERT INTO downloads(id,server_id,item_id,title,media_type_json,status,profile_id,progress_account)
             VALUES(?1,?2,'42','Fixture','"Movie"','paused',?3,?4)"#,
            rusqlite::params![download_id, old.server_id, old.profile_id, old.account],
        ).unwrap();
        db.pragma_update(None, "user_version", 0).unwrap();
        drop(engine);
        let engine = open();
        assert_eq!(
            engine.storage.item_watch_update_id(&saved, "42").unwrap(),
            Some(row)
        );
        assert_eq!(
            engine.storage.manual_watch_change(&current, "42").unwrap(),
            Some((true, Some(row), false))
        );
        assert_eq!(
            engine
                .storage
                .pending_resume_position(&current, "42")
                .unwrap(),
            Some(25)
        );
        let downloads = engine.storage.list_downloads(&current.profile_id).unwrap();
        assert_eq!(downloads[0].progress_owner.as_ref(), Some(&current));
        assert_eq!(downloads[0].id, download_id);
        assert!(crate::storage::matches_download_edition(
            &downloads[0],
            "edition"
        ));
        // A later old-reader write must not acquire linked authority on reopen.
        engine
            .storage
            .stage_watch_timeline(&old, "43", 29, false, Some(100))
            .unwrap();
        drop(engine);
        assert!(
            open()
                .storage
                .item_watch_update_id(&saved, "43")
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn manual_plex_upgrade_preserves_history_and_offline_edition_without_claiming_other_users()
     {
        let dir = tempfile::tempdir().unwrap();
        let open = || CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let engine = open();
        let mut saved = server("http://127.0.0.1:1".into(), "fixture");
        saved.user_id = Some("viewer".into());
        engine.add_manual_server(saved.clone()).unwrap();
        let old = legacy_plex_owner(&saved);
        let current = ProgressOwner::from(&saved);
        let mut other = saved.clone();
        other.user_id = Some("other".into());
        let other_owner = legacy_plex_owner(&other);
        engine
            .storage
            .stage_watch_timeline(&other_owner, "43", 20, false, Some(100))
            .unwrap();
        let row = engine
            .storage
            .stage_watch_timeline(&old, "42", 25, false, Some(100))
            .unwrap();
        engine
            .storage
            .journal_watched_change(&old, "42", true, Some(row))
            .unwrap();
        let edition = crate::storage::scoped_download_id("default", &saved.id, "42", "cut");
        let download_id = crate::storage::account_download_id(&edition, &old);
        let path = dir.path().join("offline.mp4");
        std::fs::write(&path, b"fixture").unwrap();
        drop(engine);
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute(
            r#"INSERT INTO downloads(id,server_id,item_id,title,media_type_json,status,profile_id,progress_account,local_path,version_id)
             VALUES(?1,?2,'42','Fixture','"Movie"','completed',?3,?4,?5,'cut')"#,
            rusqlite::params![download_id, old.server_id, old.profile_id, old.account, path.to_str().unwrap()],
        ).unwrap();
        db.pragma_update(None, "user_version", 0).unwrap();
        drop(db);
        let engine = open();
        assert_eq!(
            engine.storage.manual_watch_change(&current, "42").unwrap(),
            Some((true, Some(row), false))
        );
        assert_eq!(
            engine.storage.item_watch_update_id(&saved, "42").unwrap(),
            Some(row)
        );
        let (_, session) = engine
            .prepare_video_playback(
                saved.id.clone(),
                "42".into(),
                Some("cut".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(session.is_offline);
        assert_eq!(session.resume_position_ms, 25);
        assert_eq!(session.progress_owner.as_ref(), Some(&current));
        // A still-running older worker writes its cached digest on completion.
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute(
            "UPDATE downloads SET downloaded_bytes=7, progress_account=?1 WHERE id=?2",
            rusqlite::params![old.account, download_id],
        )
        .unwrap();
        let download = engine.storage.list_downloads("default").unwrap().remove(0);
        assert_eq!(download.downloaded_bytes, 7);
        assert_eq!(download.progress_owner.as_ref(), Some(&current));
        assert_eq!(download.id, download_id);
        let mut linked_user = saved.clone();
        linked_user.plex_linked = true;
        let peer = ProgressOwner::from(&linked_user);
        db.execute(
            "UPDATE downloads SET progress_account=?1 WHERE id=?2",
            rusqlite::params![peer.account, download_id],
        )
        .unwrap();
        let local = engine
            .completed_download(saved.id.clone(), "42".into(), Some("cut".into()))
            .unwrap()
            .unwrap();
        assert_eq!(local.id, download_id);
        assert!(local.progress_owner.is_none());
        assert!(
            engine
                .storage
                .completed_copy("default", &saved.id, "42", Some("cut"), false)
                .unwrap()
                .is_none()
        );
        // Simulate a file left unclassified by a disconnected upgrade.
        db.execute(
            "UPDATE downloads SET progress_account=NULL WHERE id=?1",
            [&download_id],
        )
        .unwrap();
        db.execute(
            "UPDATE downloads SET progress_account=?1 WHERE id=?2",
            rusqlite::params![old.account, download_id],
        )
        .unwrap();
        let local = engine
            .completed_download(saved.id.clone(), "42".into(), Some("cut".into()))
            .unwrap()
            .unwrap();
        assert_eq!(local.id, download_id);
        assert!(local.progress_owner.is_none());
        let (_, offline) = engine
            .prepare_video_playback(
                saved.id.clone(),
                "42".into(),
                Some("cut".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(offline.is_offline && offline.progress_owner.is_none());
        let item = crate::clients::plex::parse_plex_item(
            &saved,
            &serde_json::json!({"ratingKey":"42","title":"Fixture","type":"movie"}),
        );
        let existing = engine
            .enqueue_download_version(item, Some("cut".into()))
            .await
            .unwrap();
        assert_eq!(existing.id, download_id);
        assert!(existing.progress_owner.is_none());
        assert_eq!(engine.storage.list_downloads("default").unwrap().len(), 1);
        assert!(!crate::storage::matches_download_edition(
            &download,
            "different"
        ));
        engine.add_manual_server(other.clone()).unwrap();
        drop(engine);
        let engine = open();
        assert_eq!(
            engine.storage.item_watch_update_id(&other, "43").unwrap(),
            None
        );
        assert!(
            engine
                .storage
                .find_completed_download("default", &saved.id, "42", Some("cut"))
                .unwrap()
                .is_none()
        );
        let mut linked = saved;
        linked.plex_linked = true;
        assert_ne!(
            crate::storage::account_download_id(&edition, &current),
            crate::storage::account_download_id(&edition, &ProgressOwner::from(&linked))
        );
    }

    #[tokio::test]
    async fn linked_history_never_replays_to_a_manual_registration_with_the_same_ids() {
        let dir = tempfile::tempdir().unwrap();
        let open = || CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let engine = open();
        let linked = store_linked_server(
            &engine,
            &server(
                format!("http://{}", listener.local_addr().unwrap()),
                "shared",
            ),
        );
        let owner = ProgressOwner::from(&linked);
        let id = engine
            .storage
            .stage_watch_timeline(&owner, "42", 22, false, Some(100))
            .unwrap();
        assert!(
            engine
                .set_watched(linked.id.clone(), "43".into(), true)
                .await
                .is_err()
        );
        engine.remove_server(linked.id.clone()).unwrap();
        // Even a caller passing the entire previous record cannot carry
        // over its registration mode or its history.
        engine.add_manual_server(linked.clone()).unwrap();
        drop(engine);
        let engine = open();
        let manual = engine.storage.get_server(&linked.id).unwrap();
        assert!(!manual.plex_linked);
        assert_ne!(ProgressOwner::from(&manual), owner);
        assert!(matches!(
            engine.set_watched(manual.id.clone(), "42".into(), true).await,
            Err(CinlumError::InvalidInput { message }) if message.contains("previous Plex connection")
        ));
        // The manual registration cannot submit a competing edit before
        // a relink would make the original pending choice eligible again.
        assert!(matches!(
            engine.set_watched(manual.id.clone(), "43".into(), false).await,
            Err(CinlumError::InvalidInput { message }) if message.contains("previous Plex connection")
        ));
        assert_eq!(
            engine
                .pending_watched_choice(&(&manual).into(), "43")
                .unwrap(),
            None
        );
        assert!(
            engine
                .storage
                .journal_watched_change(&(&manual).into(), "other", false, None)
                .unwrap()
        );
        engine
            .storage
            .reject_manual_request(&(&manual).into(), "other")
            .unwrap();
        let manual_owner = ProgressOwner::from(&manual);
        let receipt_id = engine
            .storage
            .stage_watch_timeline(&owner, "receipt", 15, false, Some(100))
            .unwrap();
        engine
            .storage
            .journal_watched_change(&owner, "receipt", true, Some(receipt_id))
            .unwrap();
        let receipt_db =
            rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        receipt_db.execute_batch("CREATE TRIGGER defer_checkpoint BEFORE DELETE ON offline_watch_queue WHEN OLD.item_id='receipt' BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
        assert!(matches!(
            engine
                .storage
                .acknowledge_watched_change(&owner, "receipt", Some(receipt_id))
                .unwrap(),
            crate::storage::WatchReceipt::CleanupPending(_)
        ));
        assert!(
            !engine
                .storage
                .pending_in_other_plex_mode(&manual_owner, "receipt", None)
                .unwrap()
        );
        receipt_db
            .execute_batch("DROP TRIGGER defer_checkpoint")
            .unwrap();
        engine
            .storage
            .stage_watch_timeline(&owner, "receipt", 35, false, Some(100))
            .unwrap();
        assert!(
            engine
                .storage
                .pending_in_other_plex_mode(&manual_owner, "receipt", None)
                .unwrap()
        );
        let later = engine
            .storage
            .stage_watch_timeline(&manual_owner, "ordered", 18, false, Some(100))
            .unwrap();
        let latest = engine
            .storage
            .stage_watch_timeline(&owner, "ordered", 38, false, Some(100))
            .unwrap();
        assert!(
            !engine
                .storage
                .pending_in_other_plex_mode(&manual_owner, "ordered", Some(later))
                .unwrap()
        );
        assert!(
            engine
                .storage
                .pending_in_other_plex_mode(&owner, "ordered", Some(latest))
                .unwrap()
        );
        engine.storage.delete_offline_watch_entry(later).unwrap();
        assert!(
            !engine
                .storage
                .pending_in_other_plex_mode(&owner, "ordered", Some(latest))
                .unwrap()
        );
        engine.storage.delete_offline_watch_entry(latest).unwrap();
        tokio::select! {
            _ = listener.accept() => panic!("a competing timeline was delivered"),
            result = engine.report_playback_progress(manual_owner, "43".into(), 98, 100, "stopped".into()) => result.unwrap(),
        }
        assert!(
            engine
                .storage
                .item_watch_update_id(&manual, "43")
                .unwrap()
                .is_some()
        );
        let legacy = legacy_plex_owner(&manual);
        assert_ne!(legacy, owner);
        assert_eq!(
            engine.storage.manual_watch_change(&legacy, "43").unwrap(),
            None
        );
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        assert!(
            !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM offline_watch_queue WHERE id=?1 AND account=?2)",
                rusqlite::params![id, legacy.account],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
        );
        assert!(engine.plex.route_member(&linked).is_err());
        tokio::select! {
            _ = listener.accept() => panic!("a manual endpoint received linked history"),
            result = engine.sync_offline_watch_states() => assert_eq!(result.unwrap(), 0),
        }
        assert_eq!(
            engine.storage.item_watch_update_id(&manual, "42").unwrap(),
            None
        );
        engine.remove_server(manual.id).unwrap();
        let restored = store_linked_server(&engine, &linked);
        assert_eq!(
            engine
                .storage
                .item_watch_update_id(&restored, "42")
                .unwrap(),
            Some(id)
        );
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "43").unwrap(),
            Some((true, None, false))
        );
    }

    #[tokio::test]
    async fn linked_history_stays_pending_without_https_even_if_http_is_advertised() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let (engine, saved) = linked_numeric_fixture(&dir, &listener, numeric, alias);
        let owner = ProgressOwner::from(&saved);
        let provider = async {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                // The HTTP endpoint must never receive a history request, so
                // neither success nor refusal there can consume a journal row.
                assert!(request.starts_with("CONNECT 10-20-30-40.certificate.plex.direct:32400 "));
                socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            }
        };
        let exercise = async {
            engine
                .report_progress(saved.id.clone(), "live".into(), 42, 100, "playing".into())
                .await
                .unwrap();
            let live = engine
                .storage
                .item_watch_update_id(&saved, "live")
                .unwrap()
                .unwrap();
            for (item, watched) in [("watched", true), ("unwatched", false)] {
                let old = engine
                    .storage
                    .stage_watch_timeline(&owner, item, 22, false, Some(100))
                    .unwrap();
                let result = engine
                    .set_watched(saved.id.clone(), item.into(), watched)
                    .await;
                assert!(
                    matches!(result, Err(CinlumError::Network { message }) if message.contains("HTTPS"))
                );
                assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
                assert_eq!(
                    engine.storage.manual_watch_change(&owner, item).unwrap(),
                    Some((watched, Some(old), false))
                );
                assert_eq!(
                    engine.storage.item_watch_update_id(&saved, item).unwrap(),
                    Some(old)
                );
                // No authenticated request was sent. The second choice
                // replaces both the earlier intent and its checkpoint ID.
                let next = engine
                    .storage
                    .stage_watch_timeline(&owner, item, 44, false, Some(100))
                    .unwrap();
                assert!(
                    engine
                        .set_watched(saved.id.clone(), item.into(), !watched)
                        .await
                        .is_err()
                );
                assert_eq!(
                    engine.storage.manual_watch_change(&owner, item).unwrap(),
                    Some((!watched, Some(next), false))
                );
            }
            assert_eq!(
                engine.storage.item_watch_update_id(&saved, "live").unwrap(),
                Some(live)
            );
            assert_eq!(engine.download_resume_position(owner, "live".into()), 42);
        };
        tokio::select! {
            _ = provider => unreachable!(),
            _ = exercise => {},
            _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("linked history fixture timed out"),
        }
    }

    #[tokio::test]
    async fn offline_plex_candidate_keeps_progress_queued_until_identity_is_available() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        let mut connection = server(url, "fixture");
        connection.machine_id = "offline".into();
        engine.add_manual_server(connection.clone()).unwrap();
        assert!(
            engine
                .get_media_overview(connection.id.clone(), "1".into())
                .await
                .is_err()
        );
        engine
            .report_progress(connection.id.clone(), "1".into(), 10, 100, "playing".into())
            .await
            .unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
        assert_eq!(
            engine
                .storage
                .take_offline_watch_queue("default")
                .unwrap()
                .len(),
            1
        );
        assert!(
            engine
                .set_favorite(connection.id, "1".into(), true)
                .await
                .is_err()
        );
        task.abort();
    }

    #[tokio::test]
    async fn concurrent_home_and_link_discovery_publish_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut server = server(
            format!("http://{}", listener.local_addr().unwrap()),
            "jellyfin",
        );
        server.server_type = ServerType::Jellyfin;
        server.user_id = Some("fixture".into());
        engine.add_manual_server(server.clone()).unwrap();
        let (ready, wait) = tokio::sync::oneshot::channel();
        let (release, blocked) = tokio::sync::oneshot::channel();
        let provider = async {
            let mut gate = Some((ready, blocked));
            for call in 0..6 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let body = if request.contains("/Views ") {
                    if let Some((ready, blocked)) = gate.take() {
                        ready.send(()).unwrap();
                        blocked.await.unwrap();
                        r#"{"Items":[{"Id":"B"}],"TotalRecordCount":2}"#
                    } else {
                        r#"{"Items":[{"Id":"B"},{"Id":"C"}],"TotalRecordCount":2}"#
                    }
                } else {
                    assert!(call > 0, "discovery must request only Views");
                    r#"{"Items":[]}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        };
        let home = async {
            wait.await.unwrap();
            let request = engine.get_server_home(server.id.clone());
            tokio::pin!(request);
            assert!(futures_util::poll!(&mut request).is_pending());
            // The newer operation must not even start a provider read until
            // the older refresh can publish its partial result.
            let lock = engine
                .home_refreshes
                .lock()
                .unwrap()
                .values()
                .next()
                .unwrap()
                .upgrade()
                .unwrap();
            assert_eq!(Arc::strong_count(&lock), 3);
            release.send(()).unwrap();
            request.await.unwrap()
        };
        let (lookup, latest, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(engine.get_libraries_with_completion(), home, provider)
        })
        .await
        .unwrap();
        assert!(!lookup.unwrap().1);
        for snapshot in [latest, engine.get_cached_home().unwrap().remove(0)] {
            assert!(snapshot.error.is_none());
            assert_eq!(
                snapshot
                    .libraries
                    .iter()
                    .map(|s| s.id.as_str())
                    .collect::<Vec<_>>(),
                ["B", "C"]
            );
        }
    }

    #[tokio::test]
    async fn home_and_discovery_reject_late_publication_across_engines() {
        // Time each refresh independently while we control the order of completion
        // so earlier loopback requests and SQLite commits cannot consume its budget.
        async fn exchange<T>(
            refresh: impl Future<Output = T>,
            listener: &TcpListener,
            count: usize,
            section: &str,
        ) -> T {
            let mut served = 0;
            let respond = async {
                for _ in 0..count {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let body = if req.contains("/Views ") {
                        match section {
                            "failed" => "{}".to_owned(),
                            "partial" => {
                                r#"{"Items":[{"Id":"extra"}],"TotalRecordCount":2}"#.to_owned()
                            }
                            _ => format!(
                                r#"{{"Items":[{{"Id":"{section}"}}],"TotalRecordCount":1}}"#
                            ),
                        }
                    } else {
                        r#"{"Items":[]}"#.to_owned()
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    served += 1;
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(refresh, respond)
            })
            .await
            .unwrap_or_else(|_| {
                panic!("refresh {section} timed out after {served}/{count} responses")
            });
            result
        }
        let dir = tempfile::tempdir().unwrap();
        let first = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let second = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fast = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut source = server(format!("http://{}", slow.local_addr().unwrap()), "jf");
        source.server_type = ServerType::Jellyfin;
        source.user_id = Some("fixture".into());
        first.add_manual_server(source.clone()).unwrap();
        let mut newer = source.clone();
        newer.base_url = format!("http://{}", fast.local_addr().unwrap());
        for home_first in [true, false] {
            let older = async {
                if home_first {
                    first
                        .home_for_server(source.clone())
                        .await
                        .unwrap()
                        .libraries
                } else {
                    first.discover_sections(source.clone()).await.unwrap().0
                }
            };
            tokio::pin!(older);
            assert!(futures_util::poll!(&mut older).is_pending());
            let latest = if home_first { "discovery" } else { "home" };
            if home_first {
                let live =
                    exchange(second.discover_sections(newer.clone()), &fast, 1, latest).await;
                assert!(live.unwrap().1);
            } else {
                let live = exchange(second.home_for_server(newer.clone()), &fast, 4, latest).await;
                assert_eq!(live.unwrap().libraries[0].id, latest);
            }
            let live = exchange(older, &slow, if home_first { 4 } else { 1 }, "old").await;
            assert_eq!(live[0].id, "old");
            assert_eq!(
                first.home_snapshot(&source).unwrap().libraries[0].id,
                latest
            );
        }
        // Home starts later, but its missing rows are not newer evidence.
        // Discovery commits while the Home feeds are still outstanding.
        for (status, count, ids) in [
            ("failed", 3, vec!["fresh"]),
            ("partial", 4, vec!["extra", "next"]),
        ] {
            let fresh = *ids.last().unwrap();
            let discovery = first.discover_sections(source.clone());
            tokio::pin!(discovery);
            assert!(futures_util::poll!(&mut discovery).is_pending());
            let home = second.home_for_server(newer.clone());
            tokio::pin!(home);
            assert!(futures_util::poll!(&mut home).is_pending());
            let live = exchange(discovery, &slow, 1, fresh).await;
            assert!(live.unwrap().1);
            let result = exchange(home, &fast, count, status).await;
            for snapshot in [result.unwrap(), first.home_snapshot(&source).unwrap()] {
                assert_eq!(snapshot.error.as_deref(), Some(PARTIAL_LIBRARIES));
                assert_eq!(
                    snapshot
                        .libraries
                        .iter()
                        .map(|s| s.id.as_str())
                        .collect::<Vec<_>>(),
                    ids
                );
            }
        }
    }

    #[tokio::test]
    async fn link_discovery_needs_neither_home_feeds_nor_a_writable_cache() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut server = server(format!("http://{}", listener.local_addr().unwrap()), "jf");
        server.server_type = ServerType::Jellyfin;
        server.user_id = Some("fixture".into());
        engine.add_manual_server(server.clone()).unwrap();
        let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_cache BEFORE INSERT ON home_cache
             BEGIN SELECT RAISE(ABORT,'cache unavailable'); END;",
        )
        .unwrap();
        let provider = async {
            for call in 0..7 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let views = request.contains("/Views ");
                if call < 3 {
                    assert!(views, "Unexpected feed request during discovery");
                }
                let body = if views {
                    r#"{"Items":[{"Id":"movies"}],"TotalRecordCount":1}"#
                } else {
                    r#"{"Items":[]}"#
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let client = async {
            let lock = engine.home_refresh_lock(&server);
            for busy in [true, false] {
                let _guard = busy.then(|| lock.try_lock().unwrap());
                let result = engine.get_library_discovery().await.unwrap();
                assert!(result.complete);
                assert_eq!(result.sections[0].id, "movies");
            }
            db.execute_batch(
                "CREATE TRIGGER reject_ticket BEFORE INSERT ON home_refresh_sequence
                 BEGIN SELECT RAISE(ABORT,'no ticket'); END;",
            )
            .unwrap();
            let result = engine.get_library_discovery().await.unwrap();
            assert!(result.complete);
            assert_eq!(result.sections[0].id, "movies");
            db.execute_batch("DROP TRIGGER reject_ticket").unwrap();
            assert!(engine.get_cached_home().unwrap().is_empty());
            let error = engine.get_server_home(server.id).await.unwrap_err();
            assert!(error.to_string().contains("cache unavailable"), "{error}");
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(provider, client);
        })
        .await
        .unwrap();
    }

    #[test]
    fn artwork_uses_most_specific_matching_proxy_mount() {
        let mut source = server("https://example.test/plex".into(), "plex");
        source.alternate_urls = vec!["https://example.test/plex/nested/".into()];
        let path = |prefix: &str, token: &str| {
            let url = url::Url::parse(&format!(
                "https://example.test/{prefix}/photo/:/transcode?X-Plex-Token={token}"
            ))
            .unwrap();
            artwork_route(&url, vec![source.clone()]).map(|(_, p)| p.to_owned())
        };
        assert_eq!(
            path("plex/nested", "test").as_deref(),
            Some("/photo/:/transcode")
        );
        assert_eq!(path("plex", "test").as_deref(), Some("/photo/:/transcode"));
        assert!(path("plex2", "test").is_none());
        assert!(path("plex/nested", "other").is_none());
    }

    #[tokio::test]
    async fn complete_discovery_only_clears_the_library_warning() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        engine.add_manual_server(server(url, "plex")).unwrap();
        let source = engine.list_servers().unwrap().remove(0);
        let mut home = engine.home_snapshot(&source).unwrap();
        for (warning, expected) in [
            (PARTIAL_LIBRARIES, None),
            ("Feed failed", Some("Feed failed")),
        ] {
            home.error = Some(warning.into());
            engine.storage.save_home(&home).unwrap();
            assert!(engine.get_library_discovery().await.unwrap().complete);
            assert_eq!(
                engine.home_snapshot(&source).unwrap().error.as_deref(),
                expected
            );
        }
        task.abort();
    }

    #[tokio::test]
    async fn partial_library_discovery_keeps_cached_sections_until_confirmed_removal() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut server = server(
            format!("http://{}", listener.local_addr().unwrap()),
            "jellyfin",
        );
        server.server_type = ServerType::Jellyfin;
        server.user_id = Some("fixture".into());
        engine.add_manual_server(server.clone()).unwrap();
        for (section, total, complete) in [
            ("movies", 1, true),
            ("music", 2, false),
            ("music", 2, false),
            ("music", 1, true),
        ] {
            let provider = async {
                for _ in 0..4 {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let body = if request.contains("/Views ") {
                        serde_json::json!({"Items":[{"Id":section,"CollectionType":section}],"TotalRecordCount":total})
                    } else if request.contains("ParentId=") {
                        assert!(request.contains(&format!("ParentId={section}&")));
                        serde_json::json!({"Items":[{"Id":section,"Type":"Movie","Name":"Title"}]})
                    } else {
                        serde_json::json!({"Items":[]})
                    }.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(engine.get_server_home(server.id.clone()), provider)
            })
            .await
            .unwrap();
            let sections = result.unwrap().libraries;
            let expected = if complete {
                vec![section]
            } else {
                vec!["music", "movies"]
            };
            assert_eq!(
                sections.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
                expected
            );
            let discovery = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.contains("/Views "));
                let body = serde_json::json!({"Items":[{"Id":section}],"TotalRecordCount":total})
                    .to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            };
            let (live, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(engine.get_library_discovery(), discovery)
            })
            .await
            .unwrap();
            let live = live.unwrap();
            assert_eq!(live.complete, complete);
            assert_eq!(
                live.sections
                    .iter()
                    .map(|s| s.id.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            let cached = engine.get_cached_home().unwrap().remove(0);
            assert_eq!(cached.error.is_none(), complete);
            assert_eq!(
                cached
                    .hubs
                    .iter()
                    .map(|hub| hub.items[0].id.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn section_retry_clears_failed_request_but_keeps_feed_failure() {
        for fail_feed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut source = server(
                format!("http://{}", listener.local_addr().unwrap()),
                "jellyfin",
            );
            source.server_type = ServerType::Jellyfin;
            source.user_id = Some("fixture".into());
            engine.add_manual_server(source.clone()).unwrap();
            let serve = async {
                for call in 0..4 {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let views = req.contains("/Views ");
                    let status = if call == 3 {
                        assert!(views);
                        "200 OK"
                    } else if views || (fail_feed && req.contains("/Resume?")) {
                        "503 Unavailable"
                    } else {
                        "200 OK"
                    };
                    let body = r#"{"Items":[],"TotalRecordCount":0}"#;
                    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let refresh = async {
                let initial = engine
                    .get_server_home(source.id)
                    .await
                    .unwrap()
                    .error
                    .unwrap();
                assert_eq!(initial == PARTIAL_LIBRARIES, !fail_feed);
                assert!(engine.get_library_discovery().await.unwrap().complete);
                let cached = engine.get_cached_home().unwrap().remove(0);
                assert_eq!(cached.error, fail_feed.then_some(initial));
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(serve, refresh)
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn home_preserves_only_the_failed_jellyfin_feed() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut server = server(
            format!("http://{}", listener.local_addr().unwrap()),
            "jellyfin",
        );
        server.server_type = ServerType::Jellyfin;
        server.user_id = Some("fixture".into());
        engine.add_manual_server(server.clone()).unwrap();
        let fixture = tokio::spawn(async move {
            for call in 0..6 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let resume = request.contains("/Resume?");
                let next = request.contains("/NextUp?");
                let status = if call >= 3 && resume {
                    "503 Unavailable"
                } else {
                    "200 OK"
                };
                let body = if call < 3 && (resume || next) {
                    r#"{"Items":[{"Id":"movie","Type":"Movie","Name":"Title"}]}"#
                } else {
                    r#"{"Items":[]}"#
                };
                socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let first = engine.get_server_home(server.id.clone()).await.unwrap();
        assert_eq!(first.hubs.len(), 2);
        let refreshed = engine.get_server_home(server.id.clone()).await.unwrap();
        assert!(refreshed.error.is_some());
        assert_eq!(refreshed.hubs.len(), 1);
        assert_eq!(refreshed.hubs[0].hub_key, "continue_watching");
        assert_eq!(
            engine
                .storage
                .cached_home(&server.id)
                .unwrap()
                .unwrap()
                .hubs
                .len(),
            1
        );
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn catalog_lookup_keeps_partial_matches_and_requires_exhaustion() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut server = server(
            format!("http://{}", listener.local_addr().unwrap()),
            "jellyfin",
        );
        server.server_type = ServerType::Jellyfin;
        server.user_id = Some("fixture".into());
        engine.add_manual_server(server).unwrap();
        let fixture = tokio::spawn(async move {
            for call in 0..6 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let body = if request.contains("AnyProviderIdEquals=Imdb.tt42") {
                    assert!(call < 3);
                    serde_json::json!({"Items":[{"Id":"translated","Name":"Titre","Type":"Movie","ProviderIds":{"Imdb":"tt42"}}],"TotalRecordCount":1})
                } else if request.contains("AnyProviderIdEquals=Tmdb.42") {
                    assert!(call >= 3);
                    serde_json::json!({"Items":[{"Id":"translated","Name":"Titre","Type":"Movie","ProviderIds":{"Tmdb":"0042"}}],"TotalRecordCount":1})
                } else if request.contains("StartIndex=40") {
                    if call < 3 { serde_json::json!({"Items":[],"TotalRecordCount":41}) }
                    else { serde_json::json!({"Items":[{"Id":"41","Type":"Movie","Name":"Title"}],"TotalRecordCount":41}) }
                } else {
                    assert!(request.contains("SearchTerm=Title"));
                    let items = (0..40).map(|i| serde_json::json!({"Id":i.to_string(),"Name":"Similar","Type":"Movie"})).collect::<Vec<_>>();
                    serde_json::json!({"Items":items,"TotalRecordCount":41})
                }.to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let mut seed: CatalogItem = serde_json::from_value(serde_json::json!({
            "id":"42","source":"Seerr","media_type":"Movie","title":"Title",
            "external_ids":{"tmdb":"042"},"in_watchlist":false,"matched_local_items":[]
        }))
        .unwrap();
        assert_eq!(seed.external_ids.tmdb.as_deref(), Some("42"));
        let mut imdb = seed.clone();
        imdb.external_ids.tmdb = None;
        imdb.external_ids.imdb = Some("tt42".into());
        let (partial, complete) = engine.get_catalog_detail_with_lookup(imdb).await.unwrap();
        assert!(!complete);
        assert_eq!(partial.local_items[0].id, "translated");
        // A pre-upgrade client can also pass an unnormalized seed over FFI.
        seed.external_ids.tmdb = Some("042".into());
        let (full, complete) = engine.get_catalog_detail_with_lookup(seed).await.unwrap();
        assert!(complete);
        assert!(full.local_items.iter().any(|item| item.id == "translated"));
        assert!(full.local_items.iter().any(|item| item.id == "41"));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn person_metadata_survives_incomplete_library_and_confirmed_absence() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut local = server(url.clone(), "local");
        local.server_type = ServerType::Jellyfin;
        local.user_id = Some("fixture".into());
        engine.add_manual_server(local).unwrap();
        engine
            .save_settings(AppSettings {
                seerr_url: Some(url.clone()),
                seerr_http_allowed_url: Some(url),
                seerr_api_key: Some("fixture".into()),
                ..Default::default()
            })
            .unwrap();
        let lookup = async |page: &str, metadata: &str| {
            let person = PersonCredit {
                id: "tmdb:42".into(),
                name: "Actor".into(),
                role: None,
                kind: "Actor".into(),
                thumb_url: None,
            };
            let serve = async {
                for _ in 0..3 {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let body = if req.starts_with("GET /Persons?") {
                        page
                    } else if req.starts_with("GET /api/v1/person/42 ") {
                        metadata
                    } else {
                        assert!(req.starts_with("GET /api/v1/person/42/combined_credits "));
                        "{}"
                    };
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let (detail, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(engine.get_person_detail(None, person), serve)
            })
            .await
            .unwrap();
            detail
        };
        for (page, incomplete) in [
            (r#"{}"#, true),
            (r#"{"Items":[],"TotalRecordCount":1}"#, true),
            (r#"{"Items":[]}"#, false),
        ] {
            let detail = lookup(page, r#"{"id":42,"biography":"Biography"}"#)
                .await
                .unwrap();
            assert_eq!(detail.biography.as_deref(), Some("Biography"));
            assert_eq!(detail.library_incomplete, incomplete);
        }
        for metadata in [r#"{"id":42}"#, r#"{"id":42,"placeOfBirth":"  "}"#] {
            assert!(matches!(
                lookup("{}", metadata).await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        let detail = lookup("{}", r#"{"id":42,"placeOfBirth":"Paris"}"#)
            .await
            .unwrap();
        assert_eq!(detail.birthplace.as_deref(), Some("Paris"));
        assert!(detail.library_incomplete);
    }

    #[tokio::test]
    async fn detail_filters_conflicting_copies_before_grouping_in_either_order() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        engine
            .add_manual_server(server(
                format!("http://{}", listener.local_addr().unwrap()),
                "plex",
            ))
            .unwrap();
        let serve = async {
            crate::clients::plex::serve_test_identity(&listener, "test").await;
            let mut rows = [
                serde_json::json!({"ratingKey":"wrong","type":"movie","title":"Film","year":2025,"Guid":[{"id":"imdb://tt999"}]}),
                serde_json::json!({"ratingKey":"valid","type":"movie","title":"Film","year":2025}),
            ];
            for _ in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("GET /hubs/search?query=Film"));
                let body = serde_json::json!({"MediaContainer":{"Hub":[{"type":"movie","Metadata":rows}]}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                rows.reverse();
            }
        };
        let search = async {
            let mut selected = engine
                .search_all_servers("Film".into())
                .await
                .unwrap()
                .movies
                .remove(0);
            selected.external_ids.imdb = Some("tt123".into());
            for _ in 0..2 {
                let matches = engine.find_media_copies(selected.clone()).await.unwrap();
                assert_eq!(matches.len(), 1);
                assert_eq!(matches[0].id, "valid");
                assert!(matches[0].alternate_copies.is_empty());
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(serve, search)
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn search_queries_servers_concurrently_and_groups_resolution_copies() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut tasks = vec![];
        for (index, resolution) in [(0, "1080"), (1, "4k")] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            engine
                .add_manual_server(server(
                    format!("http://{}", listener.local_addr().unwrap()),
                    &format!("server-{index}"),
                ))
                .unwrap();
            let barrier = barrier.clone();
            tasks.push(tokio::spawn(async move {
                crate::clients::plex::serve_test_identity(&listener, "test").await;
                for _ in 0..2 {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    assert!(request.starts_with("GET /hubs/search?query=Film"));
                    barrier.wait().await;
                    let body = serde_json::json!({"MediaContainer":{"Hub":[{"type":"movie","Metadata":[{
                        "ratingKey":"1","type":"movie","title":"Film","year":2025,
                        "Guid":[{"id":"imdb://tt123"}],"Media":[{"videoResolution":resolution}]
                    }]}]}}).to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
                }
            }));
        }
        let results = tokio::time::timeout(
            Duration::from_secs(2),
            engine.search_all_servers("Film".into()),
        )
        .await
        .expect("Both requests must reach the barrier concurrently")
        .unwrap();
        assert_eq!(results.movies.len(), 1);
        let source = &results.movies[0];
        let fallback = engine
            .search_room_copies("Film".into(), source.server_id.clone(), source.id.clone())
            .await
            .unwrap();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(fallback.movies.len(), 1);
        let alternate = &source.alternate_copies[0];
        assert_eq!(fallback.movies[0].server_id, alternate.server_id);
        assert_eq!(fallback.movies[0].id, alternate.item_id);
        assert_eq!(fallback.movies[0].badges.resolution, alternate.resolution);
        assert!(fallback.movies[0].alternate_copies.is_empty());
        assert_eq!(results.movies[0].alternate_copies.len(), 1);
        assert_ne!(
            results.movies[0].badges.resolution,
            results.movies[0].alternate_copies[0].resolution
        );
    }

    #[tokio::test]
    async fn direct_play_checks_the_selected_part_and_keeps_failover_session_local() {
        use crate::clients::plex::read_fixture_headers;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Both routes can serve metadata. Vary what they return for edition 2.
        #[derive(Clone, Copy)]
        enum Part {
            Error,
            Byte,
            WrongRange,
            MissingRange,
            Full,
            Empty,
            Html,
        }
        use Part::*;
        async fn endpoint(
            prefix: &'static str,
            machine: &'static str,
            part: Part,
        ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}{prefix}", listener.local_addr().unwrap());
            let signed = format!("{base}/external.vtt?signature=independent&X-Plex-Token=test");
            let parts = Arc::new(AtomicUsize::new(0));
            let count = parts.clone();
            let task = tokio::spawn(async move {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = read_fixture_headers(&mut socket).await;
                    let path = request
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .strip_prefix(prefix)
                        .unwrap();
                    let (code, body, content_type) = if path == "/identity" {
                        (
                            "200 OK",
                            serde_json::json!({"MediaContainer":{"machineIdentifier":machine}})
                                .to_string(),
                            "application/json",
                        )
                    } else if path.starts_with("/library/metadata/movie?") {
                        let key = if request
                            .to_ascii_lowercase()
                            .contains("x-plex-token: new-session")
                        {
                            "/new/locator?signature=renewed"
                        } else {
                            "/parts/second?edition=2"
                        };
                        ("200 OK", serde_json::json!({"MediaContainer":{"Metadata":[{
                            "ratingKey":"movie","type":"movie","title":"Film","viewOffset":42000,
                            "Chapter":[{"thumb":"/chapter"},{"thumb":signed}],
                            "Media":[{"id":1,"Part":[{"id":1,"key":"/parts/first"}]},
                                {"id":2,"Part":[{"id":2,"key":key,"Stream":[
                                    {"streamType":3,"key":"/captions"},
                                    {"streamType":3,"key":"https://cdn.example/captions.vtt"},
                                    {"streamType":3,"key":signed}
                                ]}]}]
                        }]}}).to_string(), "application/json")
                    } else {
                        assert!(path.starts_with("/parts/second?edition=2&"));
                        assert!(
                            request
                                .to_ascii_lowercase()
                                .contains("\r\nrange: bytes=0-0\r\n")
                        );
                        count.fetch_add(1, Ordering::SeqCst);
                        match part {
                            Error => ("500 Internal Server Error", "failed".into(), "text/plain"),
                            Byte | WrongRange | MissingRange => {
                                ("206 Partial Content", "x".into(), "video/mp4")
                            }
                            Full => ("200 OK", "movie".into(), "application/octet-stream"),
                            Empty => ("200 OK", String::new(), "video/mp4"),
                            Html => (
                                "200 OK",
                                "<html>Login</html>".into(),
                                "text/html; charset=UTF-8",
                            ),
                        }
                    };
                    let range = if code == "206 Partial Content" {
                        match part {
                            WrongRange => "Content-Range: bytes 1-1/1234\r\n",
                            MissingRange => "",
                            _ => "Content-Range: bytes 0-0/1234\r\n",
                        }
                    } else {
                        ""
                    };
                    let _ = socket.write_all(format!(
                        "HTTP/1.1 {code}\r\n{range}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
                    ).as_bytes()).await;
                }
            });
            (base, parts, task)
        }

        for (original, machine, alternate, switch, expected_probes) in [
            (Error, "test", Byte, true, 1),
            (Error, "test", Full, true, 1),
            (Byte, "test", Byte, false, 0),
            (WrongRange, "test", Byte, true, 1),
            (MissingRange, "test", Byte, true, 1),
            (Error, "test", WrongRange, false, 1),
            (Error, "test", MissingRange, false, 1),
            (Error, "other", Byte, false, 0),
            (Error, "test", Empty, false, 1),
            (Error, "test", Html, false, 1),
        ] {
            let (base, first_count, first) = endpoint("/proxy", "test", original).await;
            let (other, second_count, second) = endpoint("/local", machine, alternate).await;
            let (later, unused_count, unused) = endpoint("/later", "test", Byte).await;
            let dir = tempfile::tempdir().unwrap();
            let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
            let mut connection = server(base.clone(), "plex");
            connection.user_id = Some("viewer".into());
            connection.alternate_urls = vec![other.clone()];
            if switch {
                connection.alternate_urls.push(later);
            }
            engine.add_manual_server(connection.clone()).unwrap();
            for (playback, quality) in [
                (false, TranscodeQuality::Original),
                (true, TranscodeQuality::P720Mbps4),
            ] {
                engine
                    .prepare_video_source(
                        "plex".into(),
                        "movie".into(),
                        Some("2".into()),
                        quality,
                        playback,
                    )
                    .await
                    .unwrap();
            }
            assert_eq!(first_count.load(Ordering::SeqCst), 0);
            let (prepared, session, part) = engine
                .prepare_video_with_part(
                    "plex".into(),
                    "movie".into(),
                    Some("2".into()),
                    TranscodeQuality::Original,
                )
                .await
                .unwrap();
            let versions = prepared.unwrap().versions;
            let expected = if switch { &other } else { &base };
            let capture = |session: &PlaybackSessionInfo| {
                crate::clients::plex::PlexPlaybackPart::capture(
                    expected, "movie", &versions, session,
                )
            };
            let part = part.unwrap();
            let mut changed = versions.clone();
            changed[1].part_key = Some("/new/path?signature=rotated".into());
            assert!(part.matches("movie", &session, &changed));
            changed[1].part_id = "other".into();
            assert!(!part.matches("movie", &session, &changed));
            assert!(part.changed(&changed));
            assert!(!part.changed(&[]));
            assert!(part.changed(&changed[..1]));
            changed[1].part_id.clear();
            assert!(part.changed(&changed));
            changed[1].part_key = None;
            assert!(!part.changed(&changed));
            assert!(!part.matches("other", &session, &versions));
            assert!(
                session
                    .stream_url
                    .starts_with(&format!("{expected}/parts/second?edition=2&"))
            );
            assert!(
                session
                    .hls_stream_url
                    .as_ref()
                    .unwrap()
                    .contains("mediaIndex=1&")
            );
            assert!(
                session
                    .hls_stream_url
                    .as_ref()
                    .unwrap()
                    .starts_with(&format!("{base}/video/"))
            );
            for resource in [
                session.scrub_bif_url.as_ref().unwrap(),
                session.subtitle_streams[0].external_url.as_ref().unwrap(),
                session.chapters[0].thumb_url.as_ref().unwrap(),
            ] {
                assert!(resource.starts_with(&format!("{expected}/")));
            }
            assert_eq!(
                session.subtitle_streams[1].external_url.as_deref(),
                Some("https://cdn.example/captions.vtt")
            );
            assert_eq!(
                session.subtitle_streams[2].external_url.as_ref().unwrap(),
                &format!("{base}/external.vtt?signature=independent&X-Plex-Token=test")
            );
            assert_eq!(
                session.chapters[1].thumb_url,
                session.subtitle_streams[2].external_url
            );
            let refreshed = engine
                .refresh_playback_detail("plex".into(), "movie".into(), &session, Some(&part))
                .await
                .unwrap();
            assert!(matches!(
                engine
                    .refresh_playback_detail("plex".into(), "movie".into(), &session, None)
                    .await,
                Err(crate::engine::PlaybackRefreshError::Request(
                    CinlumError::Protocol { .. }
                ))
            ));
            let tracks = &refreshed.versions[1].streams;
            assert_eq!(
                tracks[0].external_url,
                session.subtitle_streams[0].external_url
            );
            assert_eq!(
                tracks[2].external_url,
                session.subtitle_streams[2].external_url
            );
            let mut rotated = connection.clone();
            rotated.access_token = "new-session".into();
            engine.add_manual_server(rotated.clone()).unwrap();
            let updated = engine
                .refresh_playback_detail("plex".into(), "movie".into(), &session, Some(&part))
                .await
                .unwrap();
            let updated_tracks = &updated.versions[1].streams;
            assert_eq!(
                updated_tracks[0].external_url,
                Some(format!("{expected}/captions?X-Plex-Token=new-session"))
            );
            assert_eq!(updated_tracks[2].external_url, tracks[2].external_url);
            second.abort();
            if switch {
                let _ = second.await;
                let fallback = engine
                    .refresh_playback_detail("plex".into(), "movie".into(), &session, Some(&part))
                    .await
                    .unwrap();
                let fallback_tracks = &fallback.versions[1].streams;
                assert_eq!(
                    fallback_tracks[0].external_url,
                    Some(format!("{base}/captions?X-Plex-Token=new-session"))
                );
                assert_eq!(fallback_tracks[1].external_url, tracks[1].external_url);
                assert_eq!(fallback_tracks[2].external_url, tracks[2].external_url);
                // A later resource refresh removes the original playback
                // address altogether, while retaining this edition.
                rotated.alternate_urls.clear();
                engine.add_manual_server(rotated.clone()).unwrap();
                let removed = engine
                    .refresh_playback_detail("plex".into(), "movie".into(), &session, Some(&part))
                    .await
                    .unwrap();
                assert_eq!(
                    removed.versions[1].streams[0].external_url,
                    fallback_tracks[0].external_url
                );
            }
            let mut unrelated = session.clone();
            unrelated.stream_url = session.stream_url.replace("edition=2", "edition=3");
            assert!(
                engine
                    .refresh_playback_detail(
                        "plex".into(),
                        "movie".into(),
                        &unrelated,
                        capture(&unrelated).as_ref()
                    )
                    .await
                    .is_err()
            );
            unrelated.stream_url = format!("{}&extra=1", session.stream_url);
            assert!(
                engine
                    .refresh_playback_detail(
                        "plex".into(),
                        "movie".into(),
                        &unrelated,
                        capture(&unrelated).as_ref()
                    )
                    .await
                    .is_err()
            );
            unrelated.stream_url = "https://unknown.example/parts/second".into();
            assert!(
                engine
                    .refresh_playback_detail(
                        "plex".into(),
                        "movie".into(),
                        &unrelated,
                        capture(&unrelated).as_ref()
                    )
                    .await
                    .is_err()
            );
            rotated.user_id = Some("different-viewer".into());
            engine.add_manual_server(rotated).unwrap();
            assert!(matches!(
                engine
                    .refresh_playback_detail("plex".into(), "movie".into(), &session, Some(&part))
                    .await,
                Err(crate::engine::PlaybackRefreshError::Request(
                    CinlumError::Auth { .. }
                ))
            ));
            assert_eq!(session.resume_position_ms, 42000);
            assert_eq!(session.progress_owner, Some((&connection).into()));
            assert_eq!(engine.storage.get_server("plex").unwrap().base_url, base);
            assert_eq!(first_count.load(Ordering::SeqCst), 1);
            assert_eq!(second_count.load(Ordering::SeqCst), expected_probes);
            assert_eq!(unused_count.load(Ordering::SeqCst), 0);
            unused.abort();
            first.abort();
        }
    }

    #[tokio::test]
    async fn movie_playback_prefers_4k_and_honors_an_explicit_lower_resolution() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            crate::clients::plex::serve_test_identity(&listener, "test").await;
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0; 8192];
                let mut used = 0;
                while !buf[..used].windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = socket.read(&mut buf[used..]).await.unwrap();
                    assert!(read > 0, "fixture expects a complete bounded HTTP request");
                    used += read;
                }
                let request = String::from_utf8_lossy(&buf[..used]).to_ascii_lowercase();
                if request.starts_with("get /parts/uhd/") {
                    let response = if request.contains("\r\nrange: bytes=4-") {
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    } else {
                        "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nETag: \"cut\"\r\nConnection: close\r\n\r\npartial"
                    };
                    socket.write_all(response.as_bytes()).await.unwrap();
                    continue;
                }
                let body = serde_json::json!({"MediaContainer":{"librarySectionTitle":"Movies","Metadata":[{
                    "ratingKey":"movie", "type":"movie", "title":"Film", "duration":3000000,
                    "Media":[{"id":0},
                        {"id":1,"container":"mkv","videoResolution":"1080","videoCodec":"h264","Part":[{"id":1,"key":"/parts/hd/file.mkv","Stream":[]}]},
                        {"id":2,"container":"mkv","videoResolution":"4k","videoCodec":"hevc","Part":[{"id":2,"key":"/parts/uhd/file.mkv","Stream":[]}]}
                    ]
                }]}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).as_bytes()).await.unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        engine.add_manual_server(server(base, "plex")).unwrap();
        let (detail, session) = engine
            .prepare_video_playback(
                "plex".into(),
                "movie".into(),
                None,
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        let detail = detail.unwrap();
        assert!(matches!(
            engine
                .prepare_video_playback(
                    "plex".into(),
                    "movie".into(),
                    Some("removed".into()),
                    TranscodeQuality::Original
                )
                .await,
            Err(CinlumError::NotFound { .. })
        ));
        let connection = engine.storage.get_server("plex").unwrap();
        assert!(matches!(
            engine.plex.build_playback_session(
                &connection,
                &detail,
                Some("removed"),
                TranscodeQuality::Original
            ),
            Err(CinlumError::NotFound { .. })
        ));
        assert_eq!(
            engine
                .plex
                .build_playback_session(&connection, &detail, None, TranscodeQuality::Original)
                .unwrap()
                .version_id,
            "1"
        );
        assert_eq!(detail.item.library_title.as_deref(), Some("Movies"));
        assert!(session.hls_stream_url.unwrap().contains("&mediaIndex=2&"));
        for (kind, key) in [
            (ServerType::Jellyfin, "ApiKey"),
            (ServerType::Emby, "api_key"),
        ] {
            let mut connection = server("http://127.0.0.1:1".into(), key);
            connection.server_type = kind;
            connection.user_id = Some("original".into());
            let hls = engine
                .jellyfin
                .build_playback_session(&connection, &detail, Some("2"), TranscodeQuality::Original)
                .unwrap()
                .hls_stream_url
                .unwrap();
            assert!(hls.contains("master.m3u8?MediaSourceId=2&"));
            assert!(hls.contains(&format!("&{key}=test")));
            let mut audio = detail.clone();
            audio.item.media_type = MediaType::Track;
            audio.versions[1].id = "A+B".into();
            let track = engine
                .jellyfin
                .build_playback_session(
                    &connection,
                    &audio,
                    Some("A+B"),
                    TranscodeQuality::Original,
                )
                .unwrap();
            assert!(track.stream_url.contains("MediaSourceId=A%2BB"));
            // A final callback can arrive after this same server has been
            // connected to a different provider user in the same profile.
            let mut replacement = connection.clone();
            replacement.user_id = Some("replacement".into());
            engine.add_manual_server(replacement).unwrap();
            engine
                .report_playback_progress(
                    track.progress_owner.unwrap(),
                    "track".into(),
                    500,
                    3000,
                    "stopped".into(),
                )
                .await
                .unwrap();
            assert!(engine.offline_watch_replay("default").unwrap().is_empty());
            connection.access_token = "refreshed".into();
            engine.add_manual_server(connection).unwrap();
            let replay = engine.offline_watch_replay("default").unwrap();
            assert_eq!(replay.len(), 1);
            assert_eq!(replay[0].0.3, 500);
            assert_eq!(replay[0].1.user_id.as_deref(), Some("original"));
            engine
                .acknowledge_offline_watch_state(replay[0].0.0, Ok(()))
                .unwrap();
        }
        assert_eq!(session.version_id, "2");
        assert!(session.stream_url.contains("/parts/uhd/"));
        let (_, session) = engine
            .prepare_video_playback(
                "plex".into(),
                "movie".into(),
                Some("1".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert_eq!(session.version_id, "1");
        assert!(session.stream_url.contains("/parts/hd/"));
        assert!(session.hls_stream_url.unwrap().contains("&mediaIndex=1&"));
        let profile_id = engine.active_profile().unwrap().id;
        let path = dir.path().join("Movie #1 %.mkv");
        let dl = DownloadItem {
            id: crate::storage::scoped_download_id(&profile_id, "plex", "movie", "1"),
            version_id: Some("1".into()),
            progress_owner: session.progress_owner.clone(),
            duration_ms: 90_000,
            profile_id,
            server_id: "plex".into(),
            item_id: "movie".into(),
            title: "Movie".into(),
            media_type: MediaType::Movie,
            subtitle: None,
            thumb_url: None,
            status: DownloadStatus::Paused,
            progress: 0.0,
            downloaded_bytes: 0,
            total_bytes: 0,
            local_path: Some(path.to_string_lossy().into()),
            error_message: None,
        };
        engine.storage.upsert_download(&dl).unwrap();
        let resumed = engine.resume_download(dl.id.clone()).await.unwrap();
        assert_eq!(resumed.id, dl.id);
        assert_eq!(resumed.duration_ms, 3_000_000);
        assert_eq!(resumed.version_id, dl.version_id);
        assert_eq!(resumed.progress_owner, dl.progress_owner);
        assert_eq!(resumed.local_path, dl.local_path);
        engine.delete_download(dl.id.clone()).unwrap();
        let mut legacy = dl.clone();
        legacy.progress_owner = None;
        std::fs::write(&path, b"unverified").unwrap();
        engine.storage.upsert_download(&legacy).unwrap();
        assert!(matches!(engine.resume_download(legacy.id.clone()).await,
            Err(CinlumError::InvalidInput { message }) if message.contains("Restart")));
        assert_eq!(engine.list_downloads().unwrap().len(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), b"unverified");
        let restarted = engine.restart_download(legacy.id.clone()).await.unwrap();
        assert_eq!(restarted.id, legacy.id);
        assert_eq!(restarted.progress_owner, dl.progress_owner);
        engine.delete_download(legacy.id).unwrap();
        let mut offline = dl;
        offline.id = crate::storage::scoped_download_id(&offline.profile_id, "plex", "movie", "2");
        offline.version_id = Some("2".into());
        offline.status = DownloadStatus::Completed;
        std::fs::write(&path, b"movie").unwrap();
        engine.storage.upsert_download(&offline).unwrap();
        let persisted = engine.list_downloads().unwrap().remove(0);
        assert_eq!(persisted.duration_ms, 90_000);
        assert_eq!(persisted.version_id, offline.version_id);
        assert_eq!(persisted.progress_owner, offline.progress_owner);
        let default_session = engine
            .start_playback_session(
                "plex".into(),
                "movie".into(),
                None,
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert_eq!(default_session.version_id, "2");
        assert_eq!(default_session.progress_owner, offline.progress_owner);
        let owner = offline.progress_owner.clone().unwrap();
        let checkpoint = engine
            .storage
            .stage_watch_timeline(&owner, "movie", 42_000, false, Some(90_000))
            .unwrap();
        assert_eq!(
            engine.download_resume_position(owner.clone(), "movie".into()),
            42_000
        );
        let session = engine
            .start_playback_session(
                "plex".into(),
                "movie".into(),
                Some("2".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(session.is_offline);
        assert_eq!(session.resume_position_ms, 42_000);
        assert_eq!(session.version_id, "2");
        assert_eq!(
            url::Url::parse(&session.stream_url)
                .unwrap()
                .to_file_path()
                .unwrap(),
            path
        );
        let mut replacement = engine.storage.get_server("plex").unwrap();
        replacement.user_id = Some("new-library-user".into());
        engine.add_manual_server(replacement.clone()).unwrap();
        assert_eq!(engine.download_resume_position(owner, "movie".into()), 0);
        engine
            .storage
            .delete_offline_watch_entry(checkpoint)
            .unwrap();
        let fresh = engine
            .start_playback_session(
                "plex".into(),
                "movie".into(),
                Some("2".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(!fresh.is_offline);
        assert_eq!(fresh.progress_owner, Some((&replacement).into()));
        assert_ne!(fresh.progress_owner, session.progress_owner);
        assert!(engine.list_downloads().unwrap()[0].progress_owner.is_none());
        let new_copy = engine
            .enqueue_download_version(detail.item.clone(), Some("2".into()))
            .await
            .unwrap();
        assert_ne!(new_copy.id, offline.id);
        assert_ne!(new_copy.local_path, offline.local_path);
        assert_eq!(new_copy.progress_owner, fresh.progress_owner);
        assert_eq!(new_copy.status, DownloadStatus::Queued);
        async fn wait_for_copy(engine: &CinlumEngine, expected: &str) {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if engine
                        .completed_download("plex".into(), "movie".into(), Some("2".into()))
                        .unwrap()
                        .is_some_and(|d| d.id == expected)
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        wait_for_copy(&engine, &new_copy.id).await;
        let reopened = Storage::open(crate::storage::database_path(dir.path())).unwrap();
        assert_eq!(reopened.list_downloads("default").unwrap().len(), 2);
        assert_eq!(
            reopened
                .find_completed_download("default", "plex", "movie", Some("2"))
                .unwrap()
                .unwrap()
                .id,
            new_copy.id
        );
        replacement.user_id = None;
        engine.add_manual_server(replacement).unwrap();
        assert_eq!(
            engine
                .completed_download("plex".into(), "movie".into(), Some("2".into()))
                .unwrap()
                .unwrap()
                .id,
            offline.id
        );
        // Checkpoint v2 rows carried an edition in the ID but had no owner,
        // explicit version column or duration. Preserve that file on upgrade.
        offline.progress_owner = None;
        offline.version_id = None;
        offline.duration_ms = 0;
        engine.storage.upsert_download(&offline).unwrap();
        let legacy = engine
            .start_playback_session(
                "plex".into(),
                "movie".into(),
                Some("2".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(legacy.is_offline && legacy.progress_owner.is_none());
        let upgraded = engine
            .enqueue_download_version(detail.item.clone(), Some("2".into()))
            .await
            .unwrap();
        assert_eq!(upgraded.status, DownloadStatus::Queued);
        assert_eq!(upgraded.progress_owner, session.progress_owner);
        assert_ne!(upgraded.id, offline.id);
        assert_ne!(upgraded.id, new_copy.id);
        assert_ne!(upgraded.local_path, offline.local_path);
        wait_for_copy(&engine, &upgraded.id).await;

        // A paused account-scoped transfer can only be resumed by its owner.
        let mut paused = new_copy;
        paused.status = DownloadStatus::Paused;
        paused.downloaded_bytes = 4;
        let partial = paused.local_path.as_ref().unwrap();
        std::fs::write(partial, b"part").unwrap();
        engine.storage.upsert_download(&paused).unwrap();
        // Model a flushed pause at byte four so the owner's request reaches
        // the range handler instead of failing local prefix verification.
        use sha2::{Digest, Sha256};
        let mut checkpoint = engine
            .storage
            .download_resume_state(&paused.id, &paused.profile_id)
            .unwrap()
            .unwrap();
        checkpoint.prefix_sha256 = crate::encoding::hex_lower(&Sha256::digest(b"part"));
        engine
            .storage
            .set_download_resume_state(&paused.id, &paused.profile_id, Some(&checkpoint))
            .unwrap();
        assert!(matches!(
            engine.resume_download(paused.id.clone()).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        let mut original_user = engine.storage.get_server("plex").unwrap();
        original_user.user_id = Some("new-library-user".into());
        engine.add_manual_server(original_user).unwrap();
        let queued = engine.resume_download(paused.id.clone()).await.unwrap();
        assert_eq!(queued.downloaded_bytes, 4);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let row = engine
                    .list_downloads()
                    .unwrap()
                    .into_iter()
                    .find(|r| r.id == paused.id)
                    .unwrap();
                if row.status == DownloadStatus::Failed {
                    assert!(row.error_message.unwrap().contains("416"));
                    assert_eq!(row.downloaded_bytes, 4);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(engine.resume_download(paused.id.clone()).await,
            Err(CinlumError::InvalidInput { message }) if message.contains("Restart")));
        // The detail page uses generic enqueue, which must not bypass Restart.
        assert!(
            matches!(engine.enqueue_download_version(detail.item, Some("2".into())).await,
            Err(CinlumError::InvalidInput { message }) if message.contains("Restart"))
        );
        assert_eq!(std::fs::read(partial).unwrap(), b"part");
        let resumed = engine.restart_download(paused.id.clone()).await.unwrap();
        assert_eq!(resumed.id, paused.id);
        assert_eq!(resumed.progress_owner, paused.progress_owner);
        assert_eq!(resumed.local_path, paused.local_path);
        assert_eq!(resumed.status, DownloadStatus::Queued);
        wait_for_copy(&engine, &resumed.id).await;
        assert_eq!(std::fs::read(partial).unwrap(), b"partial");
        assert_eq!(engine.list_downloads().unwrap().len(), 3);
        assert_eq!(std::fs::read(&path).unwrap(), b"movie");
        // Both the room's initial lookup and the second one during preparation
        // encounter the same unreadable row in the disposable fixture database.
        rusqlite::Connection::open(crate::storage::database_path(dir.path()))
            .unwrap()
            .execute(
                "UPDATE downloads SET duration_ms='invalid' WHERE id=?1",
                [&resumed.id],
            )
            .unwrap();
        assert!(
            engine
                .completed_download("plex".into(), "movie".into(), Some("2".into()))
                .is_err()
        );
        let (online, streamed) = engine
            .prepare_video_playback(
                "plex".into(),
                "movie".into(),
                Some("2".into()),
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        assert!(!streamed.is_offline);
        assert!(streamed.stream_url.contains("/parts/uhd/"));
        assert_eq!(streamed.progress_owner, resumed.progress_owner);
        assert!(
            engine
                .enqueue_download_version(online.unwrap().item, Some("2".into()))
                .await
                .is_err()
        );
        task.abort();
    }

    #[tokio::test]
    async fn container_playback_requires_an_episode_and_propagates_season_failures() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut source = server(
            format!("http://{}", listener.local_addr().unwrap()),
            "jellyfin",
        );
        source.server_type = ServerType::Jellyfin;
        source.user_id = Some("fixture".into());
        engine.add_manual_server(source).unwrap();
        for (item, kind, fail) in [
            ("show", "Series", true),
            ("show", "Series", false),
            ("season", "Season", false),
        ] {
            let serve = async {
                for step in 0..if fail { 3 } else { 2 } {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let (status, body) = match step {
                        0 => ("200 OK", serde_json::json!({"Id":item,"Type":kind})),
                        1 if fail => (
                            "200 OK",
                            serde_json::json!({"Items":[{"Id":"season","Type":"Season"},{"Id":"later","Type":"Season"}]}),
                        ),
                        1 => ("200 OK", serde_json::json!({"Items":[]})),
                        _ => {
                            assert!(req.starts_with("GET /Users/fixture/Items/season "));
                            ("503 Service Unavailable", serde_json::json!({}))
                        }
                    };
                    let body = body.to_string();
                    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    engine.prepare_video_playback(
                        "jellyfin".into(),
                        item.into(),
                        None,
                        TranscodeQuality::Original
                    ),
                    serve
                )
            })
            .await
            .unwrap();
            let error = result.unwrap_err();
            if fail {
                assert!(matches!(error, CinlumError::Network { .. }), "{error}");
            } else {
                assert!(matches!(error, CinlumError::NotFound { .. }), "{error}");
            }
        }
    }

    #[tokio::test]
    async fn prepared_show_playback_returns_the_resolved_episode_and_skip_markers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        use std::sync::atomic::{AtomicUsize, Ordering};
        let season_reads = Arc::new(AtomicUsize::new(0));
        let counter = season_reads.clone();
        let task = tokio::spawn(async move {
            crate::clients::plex::serve_test_identity(&listener, "test").await;
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    let path = request.split_whitespace().nth(1).unwrap_or("");
                    assert!(
                        !path.contains("includeRelated"),
                        "Playback must not wait for recommendations"
                    );
                    let metadata = if path.starts_with("/library/metadata/show/children") {
                        serde_json::json!([{"ratingKey":"special","type":"season","title":"Specials","index":0},{"ratingKey":"empty","type":"season","title":"Season 4","index":4},{"ratingKey":"season","type":"season","title":"Season 5","index":5}])
                    } else if path.starts_with("/library/metadata/empty?") {
                        serde_json::json!([{"ratingKey":"empty","type":"season","title":"Season 4","index":4}])
                    } else if path.starts_with("/library/metadata/empty/children") {
                        counter.fetch_add(1, Ordering::SeqCst);
                        serde_json::json!([])
                    } else if path.starts_with("/library/metadata/season/children") {
                        counter.fetch_add(1, Ordering::SeqCst);
                        serde_json::json!([{"ratingKey":"episode","type":"episode","title":"First Blood","parentRatingKey":"season","parentIndex":5,"index":5}, {"ratingKey":"next","type":"episode","title":"Next episode","index":6}])
                    } else if path.starts_with("/library/metadata/show?") {
                        serde_json::json!([{"ratingKey":"show","type":"show","title":"Dexter"}])
                    } else if path.starts_with("/library/metadata/season?") {
                        serde_json::json!([{"ratingKey":"season","type":"season","title":"Season 5","index":5}])
                    } else {
                        serde_json::json!([{"ratingKey":"episode","type":"episode","title":"First Blood","grandparentTitle":"Dexter","parentRatingKey":"season","parentIndex":5,"index":5,"duration":3000000,
                            "Marker":[{"type":"intro","startTimeOffset":30000,"endTimeOffset":90000}],
                            "Media":[{"id":1,"container":"mp4","videoCodec":"h264","Part":[{"id":7,"key":"/parts/7/file.mp4","Stream":[]}]}]}])
                    };
                    let body =
                        serde_json::json!({"MediaContainer":{"totalSize":metadata.as_array().unwrap().len(),"Metadata":metadata}}).to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        engine.add_manual_server(server(base, "plex")).unwrap();
        let (detail, session) = engine
            .prepare_video_playback(
                "plex".into(),
                "show".into(),
                None,
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        let detail = detail.unwrap();
        assert_eq!(detail.item.id, "episode");
        assert_eq!(detail.item.media_type, MediaType::Episode);
        assert_eq!(detail.item.title, "First Blood");
        assert_eq!(session.markers[0].kind, MarkerKind::Intro);
        assert_eq!(session.markers[0].end_ms, 90000);
        assert_eq!(session.next_item.unwrap().id, "next");
        let choices = || {
            [9, 5, 7]
                .map(|index| MediaItem {
                    index_number: Some(index),
                    ..detail.item.clone()
                })
                .to_vec()
        };
        assert_eq!(next_episode(choices(), 5).unwrap().index_number, Some(7));
        assert!(next_episode(choices(), 9).is_none());
        assert!(next_episode(choices(), i32::MAX).is_none());
        // Empty season, playable season and the optional Up Next read.
        assert_eq!(season_reads.load(Ordering::SeqCst), 3);
        let mut show = detail.item;
        show.id = "show".into();
        show.media_type = MediaType::Show;
        let download = engine.enqueue_download(show).await.unwrap();
        assert_eq!(season_reads.load(Ordering::SeqCst), 5);
        assert_eq!(download.item_id, "episode");
        assert_eq!(download.media_type, MediaType::Episode);
        engine.delete_download(download.id).unwrap();
        task.abort();
    }

    #[test]
    fn tune_requires_the_originating_connection_and_account() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let mut source = server("http://localhost".into(), "plex");
        source.user_id = Some("owner".into());
        engine.storage.upsert_server(&source).unwrap();
        let context = engine.profile_context().unwrap();
        let owner = ProgressOwner::from(&source);
        engine.require_tune_owner(&context, &owner).unwrap();
        source.user_id = Some("replacement".into());
        engine.storage.upsert_server(&source).unwrap();
        assert!(engine.require_tune_owner(&context, &owner).is_err());
        engine.storage.remove_server(&source.id).unwrap();
        assert!(engine.require_tune_owner(&context, &owner).is_err());
    }

    #[tokio::test]
    async fn listings_keep_healthy_servers_and_identify_failed_refreshes() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        engine
            .add_manual_server(server("http://127.0.0.1:1".into(), "offline"))
            .unwrap();
        engine.add_manual_server(server(url, "healthy")).unwrap();
        let lineup = engine.get_live_tv_lineup().await.unwrap();
        assert_eq!(lineup.failed_server_ids, ["offline"]);
        assert_eq!(lineup.channels.len(), 1);
        assert_eq!(lineup.channels[0].dvr_key, Some(17));
        assert_eq!(lineup.channels[0].server_id, "healthy");
        let (lists, failed) = engine.playlists_with_failures().await.unwrap();
        assert_eq!(failed, ["offline"]);
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].server_id, "healthy");
        engine.remove_server("offline".into()).unwrap();
        assert!(
            engine
                .get_live_tv_lineup()
                .await
                .unwrap()
                .failed_server_ids
                .is_empty()
        );
        assert!(engine.playlists_with_failures().await.unwrap().1.is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn offline_server_is_bounded_and_does_not_block_healthy_server() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
        engine
            .add_manual_server(server(
                format!("http://{}", stalled.local_addr().unwrap()),
                "offline",
            ))
            .unwrap();
        engine.add_manual_server(server(url, "healthy")).unwrap();
        let start = Instant::now();
        let (offline, healthy) = tokio::join!(engine.get_server_home("offline".into()), async {
            let home = engine.get_server_home("healthy".into()).await.unwrap();
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(home.server.is_online);
            assert_eq!(home.libraries.len(), 1);
            home
        });
        assert!(!offline.unwrap().server.is_online);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(healthy.hubs.len(), 1);
        task.abort();
    }

    #[tokio::test]
    async fn dashboard_requires_an_owned_plex_server_before_probing_the_route() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        for (kind, owned) in [
            (ServerType::Plex, false),
            (ServerType::Jellyfin, true),
            (ServerType::Emby, true),
        ] {
            let mut source = server("http://127.0.0.1:1".into(), "fixture");
            source.server_type = kind;
            source.is_owned = owned;
            engine.add_manual_server(source).unwrap();
            assert!(matches!(
                engine.admin_get_dashboard("fixture".into()).await,
                Err(CinlumError::Auth { .. })
            ));
        }
    }

    #[tokio::test]
    async fn maintenance_failover_and_cached_home_survive_restart_and_outage() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let (url, task) = mock_server().await;
        let mut connection = server("http://127.0.0.1:1".into(), "plex");
        connection.alternate_urls = vec![url.clone()];
        engine.add_manual_server(connection).unwrap();
        let home = engine.get_server_home("plex".into()).await.unwrap();
        assert!(home.server.is_online);
        assert_eq!(home.server.base_url, url);
        engine
            .admin_run_maintenance("plex".into(), "optimize".into())
            .await
            .unwrap();
        task.abort();
        drop(engine);
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let cached = engine.get_cached_home().unwrap();
        assert_eq!(cached[0].libraries.len(), 1);
        assert!(!cached[0].server.is_online);
        let home = engine.get_server_home("plex".into()).await.unwrap();
        assert!(!home.server.is_online);
        assert!(home.error.is_some());
        assert_eq!(home.hubs.len(), 1);
        assert!(
            engine
                .admin_run_maintenance("plex".into(), "optimize".into())
                .await
                .is_err()
        );
        assert!(engine.admin_get_dashboard("plex".into()).await.is_err());
        engine
            .create_profile("Other".into(), None, None, None)
            .unwrap();
        engine.switch_profile("Other".into(), None).unwrap();
        assert!(engine.get_cached_home().unwrap().is_empty());
    }

    #[test]
    fn old_settings_migrate_and_sidebar_preferences_are_profile_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json.as_object_mut().unwrap().remove("hidden_sidebar_items");
        json.as_object_mut()
            .unwrap()
            .remove("sidebar_library_order");
        json.as_object_mut().unwrap().remove("hidden_home_sections");
        json.as_object_mut().unwrap().remove("home_section_order");
        let mut settings: AppSettings = serde_json::from_value(json).unwrap();
        assert!(settings.hidden_home_sections.is_empty());
        assert!(settings.home_section_order.is_empty());
        settings.hidden_home_sections = vec!["featured".into(), "continue_watching".into()];
        settings.home_section_order = vec!["recent_movies".into(), "continue_watching".into()];
        settings.hidden_sidebar_items = vec!["plex::1".into(), "downloads".into()];
        settings.sidebar_library_order = vec!["plex::5".into(), "plex::1".into()];
        engine.save_settings(settings).unwrap();
        assert_eq!(engine.get_settings().unwrap().hidden_sidebar_items.len(), 2);
        engine
            .create_profile("Kids".into(), None, None, None)
            .unwrap();
        engine.switch_profile("Kids".into(), None).unwrap();
        let settings = engine.get_settings().unwrap();
        assert!(settings.hidden_sidebar_items.is_empty());
        assert!(settings.hidden_home_sections.is_empty());
        assert!(settings.home_section_order.is_empty());
    }

    #[test]
    fn playback_defaults_migrate_persist_and_remain_profile_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let mut json = serde_json::to_value(AppSettings::default()).unwrap();
        json.as_object_mut().unwrap().remove("playback_defaults");
        json["accent_hex"] = serde_json::json!("#123456");
        let mut settings: AppSettings = serde_json::from_value(json).unwrap();
        assert_eq!(settings.playback_defaults, PlaybackDefaults::default());
        assert_eq!(settings.accent_hex, "#123456");
        settings.playback_defaults.zoom = 1.5;
        settings.playback_defaults.fit = VideoFit::Fill;
        settings.playback_defaults.speed = 1.25;
        settings.playback_defaults.volume = 0.65;
        settings.playback_defaults.audio_delay_ms = -150;
        settings.playback_defaults.subtitle_delay_ms = 250;
        settings.playback_defaults.subtitle_position = 90;
        settings.playback_defaults.contrast = 15.0;
        settings.playback_defaults.mini_player_width = 720.0;
        engine.save_settings(settings.clone()).unwrap();
        drop(engine);
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        assert_eq!(
            engine.get_settings().unwrap().playback_defaults,
            settings.playback_defaults
        );
        engine
            .create_profile("Other".into(), None, None, None)
            .unwrap();
        engine.switch_profile("Other".into(), None).unwrap();
        assert_eq!(
            engine.get_settings().unwrap().playback_defaults,
            PlaybackDefaults::default()
        );
    }

    #[test]
    fn sync_rules_are_owned_by_the_active_profile() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let original = engine.active_profile().unwrap().id;
        let mut rule = SyncRule {
            id: "r".into(),
            server_id: "s".into(),
            item_id: "i".into(),
            title: "test".into(),
            keep_unwatched_count: 1,
            include_specials: false,
            profile_id: original.clone(),
            enabled: true,
        };
        engine.upsert_sync_rule(rule.clone()).unwrap();
        let other = engine
            .create_profile("other".into(), None, None, None)
            .unwrap();
        engine.switch_profile(other.id.clone(), None).unwrap();
        rule.keep_unwatched_count = 2;
        engine.upsert_sync_rule(rule).unwrap();
        assert_eq!(engine.list_sync_rules().unwrap()[0].profile_id, other.id);
        engine.remove_sync_rule("r".into()).unwrap();
        engine.switch_profile(original, None).unwrap();
        assert_eq!(engine.list_sync_rules().unwrap()[0].keep_unwatched_count, 1);
    }

    #[test]
    fn settings_round_trip_normalizes_and_omits_service_keys() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let mut settings = engine.get_settings().unwrap();
        settings.accent_hex = "#123456".into();
        settings.playback_defaults.zoom = f64::NAN;
        settings.trakt_token = Some("fixture".into());
        settings.seerr_api_key = Some("key".into());
        settings.seerr_url = Some("https://example.org".into());
        settings.watch_together_relay_url = "wss://relay.example/ws?token=dummy".into();
        engine.save_settings(settings).unwrap();
        let profile = engine.storage.active_profile().unwrap();
        for invalid in ["[]", "true", "null", "42", r#""settings""#] {
            assert!(matches!(
                engine.storage.import_settings_json(&profile.id, invalid),
                Err(CinlumError::InvalidInput { .. })
            ));
        }
        assert_eq!(engine.get_settings().unwrap().accent_hex, "#123456");
        let exported = engine.storage.export_settings_json(&profile.id).unwrap();
        assert!(!exported.contains("trakt_token") && !exported.contains("seerr_api_key"));
        assert!(!exported.contains("watch_together_relay_url") && !exported.contains("dummy"));
        assert!(!exported.contains("seerr_url") && !exported.contains("seerr_http_allowed_url"));
        let restored = engine
            .storage
            .import_settings_json(&profile.id, &exported)
            .unwrap();
        assert_eq!(restored.accent_hex, "#123456");
        assert_eq!(restored.playback_defaults.zoom, 1.0);
        assert_eq!(restored.trakt_token.as_deref(), Some("fixture"));
        assert_eq!(restored.seerr_api_key.as_deref(), Some("key"));
        let mut changed: serde_json::Value = serde_json::from_str(&exported).unwrap();
        changed["seerr_url"] = "http://other.example.org".into();
        changed["seerr_http_allowed_url"] = changed["seerr_url"].clone();
        changed["seerr_api_key"] = "other".into();
        changed["watch_together_relay_url"] = "wss://other.example".into();
        let imported = engine
            .storage
            .import_settings_json(&profile.id, &changed.to_string())
            .unwrap();
        assert_eq!(imported.seerr_url.as_deref(), Some("https://example.org"));
        assert_eq!(imported.seerr_api_key.as_deref(), Some("key"));
        assert!(imported.seerr_http_allowed_url.is_none());
        assert_eq!(
            imported.watch_together_relay_url,
            "wss://relay.example/ws?token=dummy"
        );
        assert_ne!(
            serde_json::to_value(imported).unwrap()["seerr_http_allowed_url"],
            changed["seerr_http_allowed_url"]
        );
    }

    #[test]
    fn partial_playback_defaults_use_safe_values() {
        let partial: PlaybackDefaults =
            serde_json::from_value(serde_json::json!({"zoom": 1.5})).unwrap();
        assert_eq!(partial.zoom, 1.5);
        assert_eq!(partial.speed, 1.0);
        assert_eq!(partial.mini_player_width, 400.0);
        let invalid = PlaybackDefaults {
            zoom: f64::NAN,
            speed: 500.0,
            volume: -1.0,
            subtitle_position: 1000,
            audio_delay_ms: i32::MIN,
            gamma: f64::INFINITY,
            mini_player_width: -500.0,
            ..PlaybackDefaults::default()
        }
        .normalized();
        assert_eq!(invalid.zoom, 1.0);
        assert_eq!(invalid.speed, 3.0);
        assert_eq!(invalid.volume, 0.0);
        assert_eq!(invalid.subtitle_position, 100);
        assert_eq!(invalid.audio_delay_ms, -10_000);
        assert_eq!(invalid.gamma, 0.0);
        assert_eq!(invalid.mini_player_width, 240.0);
    }
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod profile_tests;
