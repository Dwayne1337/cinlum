//! Complete library cache identities and bounded persistence, separate from server paging.
use crate::{LibraryPage, LibraryQuery, ServerConnection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FRESH_SECONDS: i64 = 5 * 60;
pub const MAX_DISK_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryCacheScope {
    pub profile_id: String,
    pub server_id: String,
    pub key: String,
}

impl LibraryCacheScope {
    pub fn new(server: &ServerConnection, query: &LibraryQuery, collections: bool) -> Self {
        let mut query = query.clone();
        query.offset = 0;
        query.limit = 0;
        // Never put credentials into cache identifiers or diagnostic output.
        let identity = serde_json::to_vec(&(
            1,
            &server.profile_id,
            &server.id,
            &server.server_type,
            &server.access_token,
            &server.user_id,
            &server.machine_id,
            &server.base_url,
            query,
            collections,
        ))
        .expect("library query serializes");
        Self {
            profile_id: server.profile_id.clone(),
            server_id: server.id.clone(),
            key: crate::encoding::hex_lower(&Sha256::digest(identity)),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct CachedLibraryPage {
    pub page: LibraryPage,
    pub saved_at: i64,
    pub bytes: usize,
}

pub fn now_seconds() -> i64 {
    unix_seconds(std::time::SystemTime::now())
}

fn unix_seconds(time: std::time::SystemTime) -> i64 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX),
        Err(before_epoch) => {
            let elapsed = before_epoch.duration();
            let seconds = i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX);
            (-seconds).saturating_sub(i64::from(elapsed.subsec_nanos() != 0))
        }
    }
}
pub fn is_fresh(saved_at: i64, now: i64) -> bool {
    saved_at <= now && now.saturating_sub(saved_at) < FRESH_SECONDS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ServerType, storage::Storage};

    #[test]
    fn unix_seconds_preserves_signed_timestamp_rounding() {
        use std::time::{Duration, UNIX_EPOCH};
        assert_eq!(unix_seconds(UNIX_EPOCH), 0);
        assert_eq!(unix_seconds(UNIX_EPOCH + Duration::from_millis(1500)), 1);
        assert_eq!(unix_seconds(UNIX_EPOCH - Duration::from_millis(1)), -1);
        assert_eq!(unix_seconds(UNIX_EPOCH - Duration::from_millis(1500)), -2);
    }
    fn server() -> ServerConnection {
        ServerConnection {
            plex_linked: false,
            id: "server".into(),
            name: "Server".into(),
            server_type: ServerType::Plex,
            base_url: "http://localhost".into(),
            alternate_urls: vec![],
            access_token: "secret-token".into(),
            user_id: None,
            machine_id: "machine".into(),
            is_owned: true,
            is_online: true,
            profile_id: "default".into(),
        }
    }
    fn query() -> LibraryQuery {
        LibraryQuery {
            server_id: "server".into(),
            library_id: "movies".into(),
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
        }
    }
    fn empty() -> LibraryPage {
        LibraryPage {
            items: vec![],
            total_count: Some(0),
        }
    }
    #[tokio::test]
    async fn unconfirmed_plex_rematch_expires_only_connections_to_the_same_machine_after_restart() {
        check_rematch_invalidation("503 Service Unavailable", false).await;
    }

    #[tokio::test]
    async fn plex_rematch_expires_cached_pages_even_when_journal_finalization_fails() {
        check_rematch_invalidation("200 OK", true).await;
        check_rematch_invalidation("503 Service Unavailable", true).await;
    }

    async fn check_rematch_invalidation(status: &str, fail_journal: bool) {
        use crate::clients::plex::{
            item_actions::{Action, MetadataScope, Outcome},
            read_fixture_headers, serve_test_identity,
        };
        use tokio::{io::AsyncWriteExt, net::TcpListener};

        let dir = tempfile::tempdir().unwrap();
        let open = || crate::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let engine = open();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut plex = server();
        plex.base_url = format!("http://{}", listener.local_addr().unwrap());
        plex.is_owned = true;
        engine.add_manual_server(plex.clone()).unwrap();
        let scope = LibraryCacheScope::new(&plex, &query(), false);
        let mut shared = plex.clone();
        shared.id = "guest".into();
        shared.user_id = Some("guest".into());
        shared.is_owned = false;
        engine.add_manual_server(shared.clone()).unwrap();
        let shared_machine = MetadataScope::for_server(&shared);
        let shared = LibraryCacheScope::new(&shared, &query(), false);
        let mut other = plex.clone();
        other.id = "other".into();
        other.machine_id = "different-machine".into();
        engine.add_manual_server(other.clone()).unwrap();
        let other_machine = MetadataScope::for_server(&other);
        let other = LibraryCacheScope::new(&other, &query(), false);
        let now = now_seconds();
        for key in [&scope, &shared, &other] {
            engine.save_cached_library(key, &empty(), now).unwrap();
        }
        let shared_revision = engine.library_cache_revision(&shared);
        let revision = engine.library_cache_revision(&scope);
        let ticket = engine
            .reserve_library_refresh(&scope, revision)
            .unwrap()
            .unwrap();
        if fail_journal {
            let db = rusqlite::Connection::open(crate::storage::database_path(dir.path())).unwrap();
            // The pre-dispatch insert must succeed. Fail only the final
            // transaction, including cleanup after an uncertain response.
            db.execute_batch(
                "CREATE TRIGGER fail_plex_finish BEFORE UPDATE ON plex_match_checks
                 BEGIN SELECT RAISE(ABORT, 'fixture finalization failure'); END;
                 CREATE TRIGGER fail_plex_cleanup BEFORE DELETE ON plex_match_checks
                 BEGIN SELECT RAISE(ABORT, 'fixture cleanup failure'); END;",
            )
            .unwrap();
            let key = shared_machine.item_key("42");
            db.execute(
                "INSERT INTO plex_match_checks(item_key,confirmed) VALUES(?1,1)",
                [&key],
            )
            .unwrap();
        }
        let serve = async {
            serve_test_identity(&listener, "machine").await;
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = read_fixture_headers(&mut socket).await;
            assert!(request.starts_with("PUT /library/metadata/42/match?"));
            assert!(open().library_match_in_progress(&plex));
            socket
                .write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
        };
        let action = Action::Match {
            guid: "plex://movie/new".into(),
            name: "Film".into(),
        };
        let update = engine.plex_item_action((&plex).into(), "42".into(), action);
        let (_, result) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(serve, update)
        })
        .await
        .unwrap();
        if status == "200 OK" {
            assert!(matches!(result, Ok(Outcome::Updated)));
        } else {
            assert!(
                matches!(result, Err(crate::CinlumError::Network { message }) if message.contains("503"))
            );
        }
        assert!(
            engine
                .save_cached_library_if_current(&scope, &empty(), now, revision, ticket)
                .unwrap()
                .is_none()
        );
        drop(engine);

        let reopened = open();
        let saved = |key| reopened.get_cached_library(key).unwrap().unwrap().saved_at;
        assert!(!is_fresh(saved(&scope), now));
        assert!(!is_fresh(saved(&shared), now));
        assert!(reopened.library_cache_revision(&shared) > shared_revision);
        assert!(is_fresh(saved(&other), now));
        let check = reopened
            .plex_match_check(&shared_machine, "42")
            .unwrap()
            .unwrap();
        assert!(!check.allows(None));
        assert!(!check.allows(Some("plex://show/new")));
        assert!(check.allows(Some("plex://movie/new")));
        assert!(!check.allows(Some("plex://movie/old")));
        assert!(
            reopened
                .plex_match_check(&shared_machine, "43")
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .plex_match_check(&other_machine, "42")
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn plex_match_survives_exit_while_waiting_for_the_write_response() {
        use crate::clients::plex::{
            item_actions::{Action, MetadataScope},
            read_fixture_headers, serve_test_identity,
        };
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let open = || crate::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let engine = open();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut plex = server();
        plex.base_url = format!("http://{}", listener.local_addr().unwrap());
        plex.is_owned = true;
        engine.add_manual_server(plex.clone()).unwrap();
        let mut guest = plex.clone();
        guest.id = "guest".into();
        guest.is_owned = false;
        engine.add_manual_server(guest.clone()).unwrap();
        let owner_page = LibraryCacheScope::new(&plex, &query(), false);
        let guest_page = LibraryCacheScope::new(&guest, &query(), false);
        let now = now_seconds();
        for page in [&owner_page, &guest_page] {
            engine.save_cached_library(page, &empty(), now).unwrap();
        }
        let revision = engine.library_cache_revision(&guest_page);
        let ticket = engine
            .reserve_library_refresh(&guest_page, revision)
            .unwrap()
            .unwrap();
        let mut write = Box::pin(engine.plex_item_action(
            (&plex).into(),
            "42".into(),
            Action::Match {
                guid: "plex://movie/new".into(),
                name: "Film".into(),
            },
        ));
        let receive = async {
            serve_test_identity(&listener, "machine").await;
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = read_fixture_headers(&mut socket).await;
            assert!(request.starts_with("PUT /library/metadata/42/match?"));
            socket
        };
        let _unanswered = tokio::select! {
            _ = &mut write => panic!("write finished before a reply"),
            socket = tokio::time::timeout(std::time::Duration::from_secs(5), receive) => socket.unwrap(),
        };
        drop(write);
        drop(engine);

        let reopened = open();
        for page in [&owner_page, &guest_page] {
            assert!(!is_fresh(
                reopened.get_cached_library(page).unwrap().unwrap().saved_at,
                now
            ));
        }
        assert!(
            reopened
                .save_cached_library_if_current(&guest_page, &empty(), now, revision, ticket)
                .unwrap()
                .is_none()
        );
        let check = reopened
            .plex_match_check(&MetadataScope::for_server(&plex), "42")
            .unwrap()
            .unwrap();
        assert!(!check.allows(Some("plex://movie/old")));
        assert!(check.allows(Some("plex://movie/new")));
    }

    #[tokio::test]
    async fn library_snapshot_tracks_the_promoted_plex_route() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let dir = tempfile::tempdir().unwrap();
        let engine = crate::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut original = server();
        original.base_url = "http://127.0.0.1:1".into();
        let alternate = format!("http://{}", listener.local_addr().unwrap());
        original.alternate_urls = vec![alternate.clone()];
        engine.add_manual_server(original.clone()).unwrap();
        let mut replies = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                let identity = request.starts_with("GET /identity");
                let body = if identity {
                    r#"{"MediaContainer":{"machineIdentifier":"machine"}}"#
                } else {
                    assert!(request.starts_with("GET /library/sections/movies/collections"));
                    r#"{"MediaContainer":{"Metadata":[]}}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                if !identity {
                    break;
                }
            }
        });
        let (scope, page) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            let result = engine
                .get_library_snapshot_for_server(original.clone(), query(), true, |_| {})
                .await;
            (&mut replies).await.unwrap();
            result
        })
        .await
        .unwrap_or_else(|_| {
            replies.abort();
            panic!("Timed out waiting for the library snapshot and its collections request");
        })
        .unwrap();
        assert_eq!(page.total_count, Some(0));
        let promoted = &engine.list_servers().unwrap()[0];
        assert_eq!(promoted.base_url, alternate);
        assert_ne!(scope, LibraryCacheScope::new(&original, &query(), true));
        assert_eq!(scope, LibraryCacheScope::new(promoted, &query(), true));
    }

    #[test]
    fn cache_identity_covers_authentication_profile_and_every_view_option() {
        let server = server();
        let query = query();
        let base = LibraryCacheScope::new(&server, &query, false);
        let mut promoted = server.clone();
        promoted.base_url = "https://alternate.example/plex".into();
        assert_ne!(base, LibraryCacheScope::new(&promoted, &query, false));
        assert!(!base.key.contains("secret"));
        let mut paging = query.clone();
        paging.offset = 500;
        paging.limit = 100;
        assert_eq!(base, LibraryCacheScope::new(&server, &paging, false));
        let mut other = server.clone();
        other.access_token = "other-token".into();
        assert_ne!(base.key, LibraryCacheScope::new(&other, &query, false).key);
        other = server.clone();
        other.profile_id = "other-profile".into();
        assert_ne!(base.key, LibraryCacheScope::new(&other, &query, false).key);
        assert_ne!(base.key, LibraryCacheScope::new(&server, &query, true).key);
        for mutate in [
            |q: &mut LibraryQuery| q.sort_descending = true,
            |q: &mut LibraryQuery| q.unwatched_only = true,
            |q: &mut LibraryQuery| q.sort_by = "year".into(),
            |q: &mut LibraryQuery| q.library_id = "shows".into(),
            |q: &mut LibraryQuery| q.folder_mode = true,
            |q: &mut LibraryQuery| q.letter = Some("D".into()),
        ] {
            let mut changed = query.clone();
            mutate(&mut changed);
            assert_ne!(
                base.key,
                LibraryCacheScope::new(&server, &changed, false).key
            );
        }
    }
    #[test]
    fn cache_survives_restart_accepts_empty_libraries_and_rejects_partial_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite3");
        let scope = LibraryCacheScope::new(&server(), &query(), false);
        let storage = Storage::open(&path).unwrap();
        storage.save_library(&scope, &empty(), 100).unwrap();
        assert!(
            storage
                .save_library(
                    &scope,
                    &LibraryPage {
                        items: vec![],
                        total_count: Some(10)
                    },
                    200
                )
                .is_err()
        );
        drop(storage);
        let storage = Storage::open(&path).unwrap();
        let saved = storage.cached_library(&scope).unwrap().unwrap();
        assert_eq!(saved.saved_at, 100);
        assert_eq!(saved.page.total_count, Some(0));
        assert!(saved.bytes > 0);
        let mut wrong_profile = scope.clone();
        wrong_profile.profile_id = "another".into();
        assert!(storage.cached_library(&wrong_profile).unwrap().is_none());
        assert!(is_fresh(100, 399));
        assert!(!is_fresh(100, 400));
        assert!(!is_fresh(500, 400));
        let revision = storage.library_cache_revision(&scope);
        storage.expire_library_cache("server", "another").unwrap();
        assert_eq!(storage.library_cache_revision(&scope), revision);
        assert_eq!(
            storage.cached_library(&scope).unwrap().unwrap().saved_at,
            100
        );
        storage.expire_library_cache("server", "default").unwrap();
        assert_eq!(
            storage
                .save_library_if_current(&scope, &empty(), 101, revision)
                .unwrap(),
            None
        );
        assert_eq!(storage.cached_library(&scope).unwrap().unwrap().saved_at, 0);
        let fresh = storage.library_cache_revision(&scope);
        assert!(
            storage
                .save_library_if_current(&scope, &empty(), 102, fresh)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            storage.cached_library(&scope).unwrap().unwrap().saved_at,
            102
        );
    }
    #[test]
    fn removal_invalidates_inflight_saves_until_a_new_revision_is_captured() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path().join("cache.sqlite3")).unwrap();
        let scope = LibraryCacheScope::new(&server(), &query(), false);
        storage.upsert_server(&server()).unwrap();
        let old = storage.library_cache_revision(&scope);
        storage.save_library(&scope, &empty(), 100).unwrap();
        storage.remove_server(&scope.server_id).unwrap();
        assert!(storage.cached_library(&scope).unwrap().is_none());
        storage.upsert_server(&server()).unwrap();
        assert_eq!(
            storage
                .save_library_if_current(&scope, &empty(), 101, old)
                .unwrap(),
            None
        );
        storage.save_library(&scope, &empty(), 102).unwrap();
        assert_eq!(
            storage.cached_library(&scope).unwrap().unwrap().saved_at,
            102
        );
    }

    #[test]
    fn corrupt_cache_falls_back_to_network_and_disk_entry_count_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite3");
        let storage = Storage::open(&path).unwrap();
        let mut scope = LibraryCacheScope::new(&server(), &query(), false);
        for i in 0..13 {
            scope.key = i.to_string();
            storage
                .save_library(&scope, &empty(), if i == 12 { 1 } else { i + 100 })
                .unwrap();
        }
        scope.key = "0".into();
        assert!(storage.cached_library(&scope).unwrap().is_none());
        scope.key = "12".into();
        assert!(storage.cached_library(&scope).unwrap().is_some());
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute(
            "UPDATE library_cache SET json='broken' WHERE cache_key='12'",
            [],
        )
        .unwrap();
        assert!(storage.cached_library(&scope).unwrap().is_none());
        db.execute(
            "UPDATE library_cache SET json='{\"items\":[],\"total_count\":5}' WHERE cache_key='12'",
            [],
        )
        .unwrap();
        assert!(storage.cached_library(&scope).unwrap().is_none());
        let count: i64 = db
            .query_row("SELECT count(*) FROM library_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 12);
        db.execute(
            "UPDATE library_cache SET bytes=?1 WHERE cache_key='11'",
            [MAX_DISK_BYTES as i64 + 1],
        )
        .unwrap();
        scope.key = "new".into();
        storage.save_library(&scope, &empty(), 1).unwrap();
        assert!(storage.cached_library(&scope).unwrap().is_some());
        let weight: i64 = db
            .query_row("SELECT sum(bytes) FROM library_cache", [], |r| r.get(0))
            .unwrap();
        assert!(
            weight <= MAX_DISK_BYTES as i64,
            "disk budget is enforced independently of the entry count"
        );
    }

    #[test]
    fn cached_library_saved_at_tracks_persistence_and_expiration_across_wal_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite3");
        let storage = Storage::open(&path).unwrap();
        let scope = LibraryCacheScope::new(&server(), &query(), false);
        assert_eq!(storage.cached_library_saved_at(&scope).unwrap(), None);
        storage.save_library(&scope, &empty(), 1234).unwrap();
        assert_eq!(storage.cached_library_saved_at(&scope).unwrap(), Some(1234));
        assert_eq!(
            storage.cached_library(&scope).unwrap().unwrap().saved_at,
            1234
        );
        storage
            .expire_library_cache(&scope.server_id, &scope.profile_id)
            .unwrap();
        assert_eq!(storage.cached_library_saved_at(&scope).unwrap(), Some(0));
    }
}
