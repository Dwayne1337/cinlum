//! Bounded, shared title metadata and reading positions for instant library revisits.
use cinlum_core::{MediaItem, services::library_cache::LibraryCacheScope};
use std::{collections::HashMap, sync::Arc};

// A route promotion can commit without refreshing the sidebar's server list.
pub fn current_server(
    engine: &cinlum_core::CinlumEngine,
    profile: Option<&str>,
    id: &str,
) -> Option<cinlum_core::ServerConnection> {
    let profile = profile?;
    engine
        .list_servers()
        .ok()?
        .into_iter()
        .find(|server| server.id == id && server.profile_id == profile)
}

#[derive(Clone)]
pub struct Snapshot {
    pub revision: u64,
    pub items: Arc<Vec<MediaItem>>,
    pub total_count: Option<i32>,
    pub saved_at: i64,
    pub bytes: usize,
}

impl Snapshot {
    /// Letter views share one complete source instead of fetching and caching
    /// a separate server snapshot for every selection.
    pub fn items_for_letter(&self, letter: Option<&str>) -> LibraryItems {
        let requested = letter.and_then(|letter| {
            letter
                .chars()
                .next()
                .filter(|_| letter.chars().count() == 1)
        });
        let indices = letter.map(|_| {
            Arc::new(
                self.items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        (Some(title_initial(&item.title, item.sort_title.as_deref())) == requested)
                            .then_some(index)
                    })
                    .collect(),
            )
        });
        LibraryItems {
            source: self.items.clone(),
            indices,
        }
    }

    pub fn same_order(&self, visible: &LibraryItems, letter: Option<&str>) -> bool {
        self.items_for_letter(letter)
            .iter()
            .map(|i| (&i.server_id, &i.id))
            .eq(visible.iter().map(|i| (&i.server_id, &i.id)))
    }
}

/// A zero-copy view of complete metadata. Letter clicks allocate only indices,
/// keeping thousands of title/artwork strings off the UI allocation/drop path.
#[derive(Clone, Debug, Default)]
pub struct LibraryItems {
    source: Arc<Vec<MediaItem>>,
    indices: Option<Arc<Vec<usize>>>,
}
impl LibraryItems {
    pub fn len(&self) -> usize {
        self.indices
            .as_ref()
            .map_or(self.source.len(), |indices| indices.len())
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, index: usize) -> Option<&MediaItem> {
        let index = match &self.indices {
            Some(indices) => *indices.get(index)?,
            None => index,
        };
        self.source.get(index)
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &MediaItem> + ExactSizeIterator {
        (0..self.len()).map(|index| &self[index])
    }
    #[cfg(any(test, feature = "debug-bridge"))]
    pub fn source(&self) -> &Arc<Vec<MediaItem>> {
        &self.source
    }
    pub fn identity(&self) -> usize {
        self.indices.as_ref().map_or_else(
            || Arc::as_ptr(&self.source) as usize,
            |indices| Arc::as_ptr(indices) as usize,
        )
    }
}
impl std::ops::Index<usize> for LibraryItems {
    type Output = MediaItem;
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("library index in range")
    }
}

fn title_initial(title: &str, sort_title: Option<&str>) -> char {
    let title = sort_title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(title);
    match title
        .trim_start()
        .chars()
        .next()
        .map(|ch| ch.to_ascii_uppercase())
    {
        Some(ch) if ch.is_ascii_alphabetic() => ch,
        _ => '#',
    }
}

pub fn title_letter(title: &str, sort_title: Option<&str>) -> String {
    title_initial(title, sort_title).to_string()
}

#[derive(Clone, Default)]
pub struct Position {
    pub first_item: Option<(String, String)>,
    pub within_row: f32,
}

impl Position {
    pub fn offset(&self, items: &LibraryItems, columns: usize) -> f32 {
        let index = self
            .first_item
            .as_ref()
            .and_then(|(server, id)| {
                items
                    .iter()
                    .position(|item| &item.server_id == server && &item.id == id)
            })
            .unwrap_or(0);
        (index / columns.max(1)) as f32 * 315.0 + self.within_row
    }
}

// Match the disk cache entry count so startup can retain every saved grid.
const MAX_GRIDS: usize = 12;
const MAX_BYTES: usize = 256 * 1024 * 1024;

struct Entry {
    scope: LibraryCacheScope,
    snapshot: Snapshot,
    position: Position,
    used: u64,
}
#[derive(Default)]
pub struct LibraryCache {
    entries: HashMap<String, Entry>,
    clock: u64,
}
impl LibraryCache {
    pub fn get(&mut self, scope: &LibraryCacheScope) -> Option<Snapshot> {
        self.clock += 1;
        let entry = self.entries.get_mut(&scope.key)?;
        entry.used = self.clock;
        Some(entry.snapshot.clone())
    }
    pub fn insert(&mut self, scope: &LibraryCacheScope, snapshot: Snapshot) {
        if snapshot.bytes > MAX_BYTES {
            self.entries.remove(&scope.key);
            return;
        }
        let position = self.position(scope);
        self.clock += 1;
        self.entries.insert(
            scope.key.clone(),
            Entry {
                scope: scope.clone(),
                snapshot,
                position,
                used: self.clock,
            },
        );
        while self.entries.len() > MAX_GRIDS
            || self
                .entries
                .values()
                .map(|e| e.snapshot.bytes)
                .sum::<usize>()
                > MAX_BYTES
        {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(key, _)| key.clone())
                .unwrap();
            self.entries.remove(&oldest);
        }
    }
    pub fn position(&self, scope: &LibraryCacheScope) -> Position {
        self.entries
            .get(&scope.key)
            .map(|e| e.position.clone())
            .unwrap_or_default()
    }
    pub fn remember(&mut self, scope: &LibraryCacheScope, position: Position) {
        if let Some(entry) = self.entries.get_mut(&scope.key) {
            entry.position = position;
        }
    }
    pub fn remove_server(&mut self, server: &str) {
        self.entries
            .retain(|_, entry| entry.scope.server_id != server);
    }
    pub fn expire_server(&mut self, server: &str) {
        for entry in self
            .entries
            .values_mut()
            .filter(|e| e.scope.server_id == server)
        {
            entry.snapshot.saved_at = 0;
        }
    }
    pub fn expire_after_change(
        &mut self,
        server: &str,
        displayed_server: &str,
        displayed: Option<&mut Snapshot>,
        pending: &mut Option<Snapshot>,
    ) {
        self.expire_server(server);
        if server == displayed_server {
            if let Some(snapshot) = displayed {
                snapshot.saved_at = 0;
            }
            *pending = None;
        }
    }

    pub fn displayed_saved_at(
        &self,
        scope: &LibraryCacheScope,
        displayed: Option<&Snapshot>,
    ) -> Option<i64> {
        self.saved_at(scope)
            .or_else(|| displayed.map(|s| s.saved_at))
    }

    pub fn saved_at(&self, scope: &LibraryCacheScope) -> Option<i64> {
        self.entries.get(&scope.key).map(|e| e.snapshot.saved_at)
    }
}

pub enum LoadEvent {
    Invalidated,
    Cached(Snapshot),
    Fresh(LibraryCacheScope, Snapshot),
    Failed(String),
    Finished,
}

impl LoadEvent {
    pub fn at_revision(self, started: u64, current: u64) -> Self {
        if started == current {
            self
        } else {
            Self::Invalidated
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn watched_change_rejects_late_disk_and_memory_publication() {
        let storage = cinlum_core::storage::Storage::open(":memory:").unwrap();
        let profile = storage
            .create_profile("Viewer".into(), None, None, None)
            .unwrap();
        let scope = LibraryCacheScope {
            profile_id: profile.id,
            ..scope("shows")
        };
        let mut memory = LibraryCache::default();
        let snapshot = snapshot(&["pilot"]);
        let page = cinlum_core::LibraryPage {
            total_count: snapshot.total_count,
            items: snapshot.items.as_ref().clone(),
        };
        let effective = LibraryCacheScope {
            key: "alternate-route".into(),
            ..scope.clone()
        };
        let old = storage.library_cache_revision(&scope);
        storage
            .expire_library_cache(&scope.server_id, &scope.profile_id)
            .unwrap();
        assert_eq!(
            storage
                .save_library_if_current(&effective, &page, 10, old)
                .unwrap(),
            None
        );
        let current = storage.library_cache_revision(&scope);
        assert!(matches!(
            LoadEvent::Fresh(effective.clone(), snapshot.clone()).at_revision(old, current),
            LoadEvent::Invalidated
        ));
        assert!(
            storage
                .save_library_if_current(&effective, &page, 20, current)
                .unwrap()
                .is_some()
        );
        if let LoadEvent::Fresh(route, value) = LoadEvent::Fresh(effective.clone(), snapshot)
            .at_revision(current, storage.library_cache_revision(&scope))
        {
            memory.insert(&route, value);
        }
        assert_eq!(memory.saved_at(&scope), None);
        assert!(storage.cached_library(&scope).unwrap().is_none());
        assert_eq!(memory.saved_at(&effective), Some(100));
        assert_eq!(
            storage
                .cached_library(&effective)
                .unwrap()
                .unwrap()
                .saved_at,
            20
        );
        storage.delete_profile(&scope.profile_id).unwrap();
        assert_eq!(
            storage
                .save_library_if_current(&effective, &page, 30, current)
                .unwrap(),
            None
        );
        assert!(storage.cached_library(&effective).unwrap().is_none());
    }

    use super::*;
    #[test]
    fn stored_route_changes_bypass_old_cache_without_losing_unchanged_hits() {
        let dir = tempfile::tempdir().unwrap();
        let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let profile = engine.active_profile().unwrap().id;
        let mut server = cinlum_core::ServerConnection {
            plex_linked: false,
            id: "s".into(),
            name: "Server".into(),
            server_type: cinlum_core::ServerType::Plex,
            base_url: "https://first.invalid".into(),
            alternate_urls: vec![],
            access_token: "fixture".into(),
            user_id: None,
            machine_id: "machine".into(),
            is_owned: true,
            is_online: true,
            profile_id: profile.clone(),
        };
        let query = cinlum_core::LibraryQuery {
            server_id: "s".into(),
            library_id: "l".into(),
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
        let current = || {
            LibraryCacheScope::new(
                &current_server(&engine, Some(&profile), "s").unwrap(),
                &query,
                false,
            )
        };
        engine.add_manual_server(server.clone()).unwrap();
        let mut cache = LibraryCache::default();
        cache.insert(&current(), snapshot(&["old"]));
        assert!(cache.get(&current()).is_some());
        server.base_url = "https://second.invalid".into();
        engine.add_manual_server(server).unwrap();
        assert!(cache.get(&current()).is_none());
        assert!(current_server(&engine, Some("another"), "s").is_none());
    }

    fn scope(key: &str) -> LibraryCacheScope {
        LibraryCacheScope {
            key: key.into(),
            profile_id: "p".into(),
            server_id: "s".into(),
        }
    }
    fn snapshot(ids: &[&str]) -> Snapshot {
        Snapshot {revision:0,items:Arc::new(ids.iter().map(|id|serde_json::from_value(serde_json::json!({
            "id":id,"title":id,"server_id":"s","server_name":"s","server_type":"Plex","media_type":"Movie",
            "duration_ms":0,"view_offset_ms":0,"is_watched":false,"is_favorite":false,"genres":[],"alternate_copies":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},"external_ids":{}
        })).unwrap()).collect()),total_count:Some(ids.len() as i32),saved_at:100,bytes:1024}
    }

    #[test]
    fn letter_views_reuse_complete_source_and_preserve_order_and_nonletter_titles() {
        let source = snapshot(&["Alpha", "Beta", "Aardvark", "3 films", "", "Zoo"]);
        assert!(Arc::ptr_eq(
            source.items_for_letter(None).source(),
            &source.items
        ));
        let a = source.items_for_letter(Some("A"));
        assert!(
            std::ptr::eq(&a[0], &source.items[0]),
            "letter views must not clone metadata"
        );
        assert_eq!(
            a.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["Alpha", "Aardvark"]
        );
        assert_eq!(source.items_for_letter(Some("#")).len(), 2);
        assert!(source.items_for_letter(Some("X")).is_empty());
        assert_eq!(source.items.len(), 6);
        assert_eq!(source.items_for_letter(None).len(), 6);
        let mut sorted = source.items.as_ref().clone();
        sorted[1].sort_title = Some("A beta title".into());
        let sorted = Snapshot {
            items: Arc::new(sorted),
            ..source
        };
        assert_eq!(sorted.items_for_letter(Some("A")).len(), 3);
    }

    #[test]
    fn disconnect_removes_only_the_target_servers_libraries_and_positions() {
        let mut cache = LibraryCache::default();
        let other = LibraryCacheScope {
            server_id: "other".into(),
            ..scope("other-library")
        };
        for scope in [scope("movies"), scope("shows"), other.clone()] {
            cache.insert(&scope, snapshot(&["item"]));
            cache.remember(
                &scope,
                Position {
                    first_item: Some((scope.server_id.clone(), "item".into())),
                    within_row: 42.0,
                },
            );
        }
        cache.remove_server("s");
        assert!(cache.get(&scope("movies")).is_none());
        assert!(cache.get(&scope("shows")).is_none());
        assert!(cache.position(&scope("movies")).first_item.is_none());
        assert!(cache.get(&other).is_some());
        assert_eq!(cache.position(&other).within_row, 42.0);
    }

    #[test]
    fn instant_revisit_shares_items_and_preserves_position_across_cache_refreshes() {
        let mut cache = LibraryCache::default();
        let scope = scope("movies");
        let original = snapshot(&["a", "b"]);
        cache.insert(&scope, original.clone());
        cache.remember(
            &scope,
            Position {
                first_item: Some(("s".into(), "b".into())),
                within_row: 20.0,
            },
        );
        let cached = cache.get(&scope).unwrap();
        assert!(Arc::ptr_eq(&cached.items, &original.items));
        cache.insert(&scope, snapshot(&["new", "a", "b"]));
        assert_eq!(
            cache.position(&scope).first_item,
            Some(("s".into(), "b".into()))
        );
        assert_eq!(cache.position(&scope).within_row, 20.0);
        assert_eq!(
            original.items.len(),
            2,
            "a refresh cannot mutate an already displayed list"
        );
    }
    #[test]
    fn changed_count_or_order_requires_confirmation_but_metadata_only_updates_do_not() {
        let original = snapshot(&["a", "b"]).items_for_letter(None);
        assert!(snapshot(&["a", "b"]).same_order(&original, None));
        assert!(!snapshot(&["b", "a"]).same_order(&original, None));
        assert!(!snapshot(&["a", "b", "c"]).same_order(&original, None));
        assert!(!snapshot(&["a"]).same_order(&original, None));
    }
    #[test]
    fn letter_order_tracks_visible_ids_even_when_only_sort_titles_change() {
        let mut source = snapshot(&["Alpha", "Beta", "April"]);
        let visible = source.items_for_letter(Some("A"));
        Arc::make_mut(&mut source.items)[1].sort_title = Some("Another".into());
        assert!(!source.same_order(&visible, Some("A")));
        Arc::make_mut(&mut source.items)[1].sort_title = Some("Changed".into());
        assert!(source.same_order(&visible, Some("A")));
        Arc::make_mut(&mut source.items).swap(0, 2);
        assert!(!source.same_order(&visible, Some("A")));
    }

    #[test]
    fn oversized_update_preserves_the_live_anchor_even_after_cache_eviction() {
        let mut cache = LibraryCache::default();
        let scope = scope("movies");
        cache.insert(&scope, snapshot(&["b", "c"]));
        let mut fresh = snapshot(&["a", "c", "b"]);
        fresh.bytes = MAX_BYTES + 1;
        cache.insert(&scope, fresh.clone());
        let anchor = Position {
            first_item: Some(("s".into(), "b".into())),
            within_row: 24.0,
        };
        cache.remember(&scope, anchor.clone());
        assert!(cache.get(&scope).is_none());
        assert_eq!(anchor.offset(&fresh.items_for_letter(None), 2), 339.0);
    }

    #[test]
    fn oversized_display_refreshes_and_confirmed_changes_retire_pending_updates() {
        let mut cache = LibraryCache::default();
        let scope = scope("movies");
        let mut displayed = snapshot(&["old"]);
        displayed.bytes = MAX_BYTES + 1;
        cache.insert(&scope, displayed.clone());
        assert_eq!(cache.saved_at(&scope), None);
        assert_eq!(
            cache.displayed_saved_at(&scope, Some(&displayed)),
            Some(100)
        );
        let mut pending = Some(snapshot(&["new", "old"]));
        cache.expire_after_change("other", "s", Some(&mut displayed), &mut pending);
        assert!(pending.is_some());
        assert_eq!(displayed.saved_at, 100);
        cache.expire_after_change("s", "s", Some(&mut displayed), &mut pending);
        assert!(pending.is_none());
        assert_eq!(cache.displayed_saved_at(&scope, Some(&displayed)), Some(0));
    }

    #[test]
    fn memory_cache_is_bounded_lru_and_watched_changes_expire_server_entries() {
        let mut cache = LibraryCache::default();
        cache.insert(&scope("a"), snapshot(&["a"]));
        cache.insert(&scope("b"), snapshot(&["b"]));
        for n in 2..MAX_GRIDS {
            let id = n.to_string();
            cache.insert(&scope(&id), snapshot(&[&id]));
        }
        assert_eq!(cache.entries.len(), MAX_GRIDS);
        cache.get(&scope("a"));
        cache.insert(&scope("d"), snapshot(&["d"]));
        assert!(cache.get(&scope("b")).is_none());
        assert!(cache.get(&scope("a")).is_some());
        cache.expire_server("s");
        assert_eq!(cache.saved_at(&scope("a")), Some(0));
        let mut oversized = snapshot(&["big"]);
        oversized.bytes = 257 * 1024 * 1024;
        cache.insert(&scope("big"), oversized);
        assert!(cache.get(&scope("big")).is_none());
        assert!(cache.get(&scope("a")).is_some());
    }
}

// A subscriber can join before disk hydration, during the network fetch, or
// after the final result. Dropping a view only drops its subscription.
#[derive(Clone)]
pub enum StartupPage {
    Cached(Snapshot),
    Fresh(Snapshot),
}

pub type StartupReader = tokio::sync::watch::Receiver<Option<StartupPage>>;

struct StartupJob {
    task: tokio::task::JoinHandle<()>,
    promote: Arc<tokio::sync::Notify>,
    reader: StartupReader,
}

impl Drop for StartupJob {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct StartupLibraries {
    slots: Arc<tokio::sync::Semaphore>,
    disk: Arc<tokio::sync::Semaphore>,
    jobs: HashMap<(String, String), Option<StartupJob>>,
}

impl Default for StartupLibraries {
    fn default() -> Self {
        Self {
            slots: Arc::new(tokio::sync::Semaphore::new(2)),
            disk: Arc::new(tokio::sync::Semaphore::new(2)),
            jobs: HashMap::new(),
        }
    }
}

impl StartupLibraries {
    pub fn queue(
        &mut self,
        runtime: &tokio::runtime::Handle,
        engine: &Arc<cinlum_core::CinlumEngine>,
        server: &cinlum_core::ServerConnection,
        library_id: &str,
    ) -> Option<(LibraryCacheScope, StartupReader)> {
        let query = crate::state::LibraryViewState {
            server_id: server.id.clone(),
            library_id: library_id.into(),
            ..Default::default()
        }
        .query();
        let scope = LibraryCacheScope::new(server, &query, false);
        let std::collections::hash_map::Entry::Vacant(entry) =
            self.jobs.entry((server.id.clone(), scope.key.clone()))
        else {
            return None;
        };
        let engine = engine.clone();
        let slots = self.slots.clone();
        let disk = self.disk.clone();
        let job_scope = scope.clone();
        let (sender, reader) = tokio::sync::watch::channel(None);
        let promote = Arc::new(tokio::sync::Notify::new());
        let priority = promote.clone();
        let task = runtime.spawn(async move {
            let scope = job_scope;
            let revision = engine.library_cache_revision(&scope);
            // Do not queue cached reads behind slow or unreachable servers.
            {
                let Ok(_permit) = disk.acquire().await else {
                    return;
                };
                let worker = engine.clone();
                let key = scope.clone();
                if let Ok(Ok(Some(cached))) =
                    tokio::task::spawn_blocking(move || worker.get_cached_library(&key)).await
                {
                    sender.send_replace(Some(StartupPage::Cached(Snapshot {
                        revision,
                        items: Arc::new(cached.page.items),
                        total_count: cached.page.total_count,
                        saved_at: cached.saved_at,
                        bytes: cached.bytes,
                    })));
                }
            }
            let _permit = tokio::select! {
                permit = slots.acquire() => permit.ok(),
                _ = priority.notified() => None,
            };
            let Some(server) = current_server(&engine, Some(&scope.profile_id), &scope.server_id)
            else {
                return;
            };
            if LibraryCacheScope::new(&server, &query, false) != scope
                || engine.library_match_in_progress(&server)
            {
                return;
            }
            let Ok(Some(ticket)) = engine.reserve_library_refresh(&scope, revision) else {
                return;
            };
            let fetch = || {
                engine.get_library_snapshot_for_server(server.clone(), query.clone(), false, |_| {})
            };
            let result = match fetch().await {
                Err(cinlum_core::CinlumError::Network { .. }) => {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    if engine.library_cache_revision(&scope) != revision {
                        return;
                    }
                    fetch().await
                }
                result => result,
            };
            let Ok((effective, page)) = result else {
                return;
            };
            if effective != scope {
                return;
            }
            let saved_at = cinlum_core::services::library_cache::now_seconds();
            let _ = tokio::task::spawn_blocking(move || {
                let bytes = engine
                    .save_cached_library_if_current(&scope, &page, saved_at, revision, ticket)
                    .unwrap_or_else(|_| Some(page.items.len().saturating_mul(2048)))?;
                sender.send_replace(Some(StartupPage::Fresh(Snapshot {
                    revision,
                    items: Arc::new(page.items),
                    total_count: page.total_count,
                    saved_at,
                    bytes,
                })));
                Some(())
            })
            .await;
        });
        entry.insert(Some(StartupJob {
            task,
            promote,
            reader: reader.clone(),
        }));
        Some((scope, reader))
    }

    pub fn subscribe(&mut self, scope: &LibraryCacheScope, force: bool) -> Option<StartupReader> {
        let job = self
            .jobs
            .entry((scope.server_id.clone(), scope.key.clone()))
            .or_default();
        if force {
            *job = None;
            return None;
        }
        let job = job.as_ref()?;
        job.promote.notify_one();
        Some(job.reader.clone())
    }

    pub fn current(&self, scope: &LibraryCacheScope, reader: &StartupReader) -> bool {
        self.jobs
            .get(&(scope.server_id.clone(), scope.key.clone()))
            .and_then(Option::as_ref)
            .is_some_and(|job| job.reader.same_channel(reader))
    }

    pub fn finish(&mut self, scope: &LibraryCacheScope, reader: &StartupReader) {
        if self.current(scope, reader) {
            // Keep the key for deduplication, but release the large page.
            self.jobs
                .insert((scope.server_id.clone(), scope.key.clone()), None);
        }
    }

    pub fn remove_server(&mut self, server: &str) {
        self.jobs.retain(|(id, _), _| id != server);
    }
}

#[tokio::test]
async fn startup_load_is_shared_with_foreground_and_warms_memory() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let dir = tempfile::tempdir().unwrap();
    let engine = cinlum_core::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let profile = engine.active_profile().unwrap().id;
    let server = cinlum_core::ServerConnection {
        plex_linked: false,
        server_type: cinlum_core::ServerType::Jellyfin,
        id: "s".into(),
        name: "Library".into(),
        profile_id: profile.clone(),
        machine_id: "fixture".into(),
        user_id: Some("user".into()),
        access_token: "fixture".into(),
        alternate_urls: vec![],
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        is_owned: false,
        is_online: true,
    };
    engine.add_manual_server(server.clone()).unwrap();
    let runtime = tokio::runtime::Handle::current();
    let mut startup = StartupLibraries::default();
    let (scope, mut reader) = startup.queue(&runtime, &engine, &server, "movies").unwrap();
    assert!(
        startup
            .queue(&runtime, &engine, &server, "movies")
            .is_none()
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut request = BufReader::new(&mut client).lines();
        assert!(
            request
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .contains("ParentId=movies")
        );
        while let Some(line) = request.next_line().await.unwrap() {
            if line.is_empty() {
                break;
            }
        }
        let body = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Film"}],"TotalRecordCount":1}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut foreground = startup.subscribe(&scope, false).unwrap();
        assert!(reader.same_channel(&foreground));
        client.write_all(response.as_bytes()).await.unwrap();
        reader.changed().await.unwrap();
        foreground.changed().await.unwrap();
        let Some(StartupPage::Fresh(page)) = reader.borrow().clone() else {
            panic!()
        };
        let Some(StartupPage::Fresh(visible)) = foreground.borrow().clone() else {
            panic!()
        };
        assert!(Arc::ptr_eq(&page.items, &visible.items));
        startup.finish(&scope, &reader);
        assert!(startup.subscribe(&scope, false).is_none());
    })
    .await
    .unwrap();
    let cached = engine.get_cached_library(&scope).unwrap().unwrap();
    assert_eq!(cached.page.items[0].title, "Film");

    // A second launch can render immediately even if the server never replies.
    let mut startup = StartupLibraries::default();
    let _hold = startup.slots.clone().acquire_many_owned(2).await.unwrap();
    let (_, mut reader) = startup.queue(&runtime, &engine, &server, "movies").unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        reader.changed().await.unwrap();
        let Some(StartupPage::Cached(page)) = reader.borrow().clone() else {
            panic!()
        };
        assert_eq!(page.items[0].title, "Film");
        let _foreground = startup.subscribe(&scope, false).unwrap();
        listener.accept().await.unwrap();
        assert!(startup.subscribe(&scope, true).is_none());
        assert!(!startup.current(&scope, &reader));
    })
    .await
    .unwrap();
}
