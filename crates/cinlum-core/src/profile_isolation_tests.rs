use super::*;
use crate::storage::PlexLinkUpdate;

fn engine() -> (tempfile::TempDir, Arc<CinlumEngine>) {
    let data = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    (data, engine)
}

fn server(profile: &str, token: &str, kind: ServerType) -> ServerConnection {
    ServerConnection {
        plex_linked: false,
        id: "fixture-server".into(),
        name: "Fixture".into(),
        server_type: kind,
        base_url: "http://127.0.0.1:1".into(),
        alternate_urls: vec![],
        access_token: token.into(),
        user_id: Some(token.into()),
        machine_id: "fixture-machine".into(),
        is_owned: true,
        is_online: false,
        profile_id: profile.into(),
    }
}

#[test]
fn profile_transition_retires_authorization_and_room_history_context() {
    let (_data, engine) = engine();
    let initial = engine.active_profile().unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    let context = engine.profile_context().unwrap();
    let generation = engine.wt_prepare_room(None, None).unwrap();
    let (_, attempt) = engine.begin_sign_in(SignInProvider::Plex).unwrap();
    engine
        .remember_plex_pin(7, context.clone(), attempt)
        .unwrap();

    engine.switch_profile(other.id, None).unwrap();
    assert!(engine.pending_plex_context(7).is_err());
    assert!(
        engine
            .record_recent_room(&context, generation, "ABCDEF", None, "ws://fixture/v1/ws")
            .is_err()
    );
    assert!(engine.wt_list_recent_rooms().unwrap().is_empty());

    engine.switch_profile(initial.id, None).unwrap();
    assert!(engine.pending_plex_context(7).is_err());
    assert!(
        engine
            .record_recent_room(&context, generation, "ABCDEF", None, "ws://fixture/v1/ws")
            .is_err()
    );
    let current = engine.profile_context().unwrap();
    engine
        .record_recent_room(
            &current,
            engine.wt_prepare_room(None, None).unwrap(),
            "ABCDEF",
            Some("Fixture"),
            "ws://fixture/v1/ws",
        )
        .unwrap();
    assert_eq!(
        engine.wt_list_recent_rooms().unwrap()[0]
            .relay_url
            .as_deref(),
        Some("ws://fixture/v1/ws")
    );
}

#[test]
fn selecting_the_current_profile_preserves_pending_authorization() {
    let (_data, engine) = engine();
    let context = engine.profile_context().unwrap();
    let (_, attempt) = engine.begin_sign_in(SignInProvider::Plex).unwrap();
    engine
        .remember_plex_pin(7, context.clone(), attempt)
        .unwrap();
    engine.switch_profile(context.id.clone(), None).unwrap();
    assert_eq!(
        engine.pending_plex_context(7).unwrap().0.revision,
        context.revision
    );
}

#[test]
fn replacement_authorization_owns_completion() {
    let (_data, engine) = engine();
    let context = engine.profile_context().unwrap();
    let (_, attempt) = engine.begin_sign_in(SignInProvider::Plex).unwrap();
    engine
        .remember_plex_pin(7, context.clone(), attempt)
        .unwrap();
    let (_, older) = engine.begin_sign_in(SignInProvider::Plex).unwrap();
    let (_, newer) = engine.begin_sign_in(SignInProvider::Plex).unwrap();
    engine.remember_plex_pin(8, context.clone(), newer).unwrap();
    assert!(engine.remember_plex_pin(9, context.clone(), older).is_err());
    assert!(engine.finish_plex_pin(7, &context, attempt).is_err());
    assert!(engine.pending_plex_context(8).is_ok());
    assert!(engine.finish_plex_pin(8, &context, older).is_err());
    engine.finish_plex_pin(8, &context, newer).unwrap();
    assert!(engine.pending_plex_context(8).is_err());
}

#[test]
fn offline_replay_snapshots_the_queue_owner_and_connection() {
    let (_data, engine) = engine();
    let initial = engine.active_profile().unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    engine
        .add_manual_server(server(&initial.id, "first-fixture", ServerType::Jellyfin))
        .unwrap();
    engine
        .add_manual_server(server(&other.id, "second-fixture", ServerType::Jellyfin))
        .unwrap();
    engine
        .storage
        .enqueue_offline_watch_state(&initial.id, "fixture-server", "item", 123, false)
        .unwrap();

    let replay = engine.offline_watch_replay(&initial.id).unwrap();
    engine.switch_profile(other.id, None).unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].1.profile_id, initial.id);
    assert_eq!(replay[0].1.access_token, "first-fixture");
    assert_eq!(
        engine
            .storage
            .get_server("fixture-server")
            .unwrap()
            .access_token,
        "second-fixture"
    );
    assert_eq!(
        engine
            .storage
            .take_offline_watch_queue(&initial.id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn failed_replay_keeps_the_original_entry_until_acceptance() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap().id;
    engine
        .add_manual_server(server(&profile, "account", ServerType::Jellyfin))
        .unwrap();
    engine
        .storage
        .enqueue_offline_watch_state(&profile, "fixture-server", "item", 123, false)
        .unwrap();
    let original = engine.storage.take_offline_watch_queue(&profile).unwrap();
    let accepted = engine
        .acknowledge_offline_watch_state(
            original[0].0,
            Err(CinlumError::Network {
                message: "Fixture update was not accepted".into(),
            }),
        )
        .unwrap();
    assert!(!accepted);
    assert_eq!(
        engine.storage.take_offline_watch_queue(&profile).unwrap(),
        original
    );
    assert!(
        engine
            .acknowledge_offline_watch_state(original[0].0, Ok(()))
            .unwrap()
    );
    assert!(
        engine
            .storage
            .take_offline_watch_queue(&profile)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn plex_edits_require_the_current_persisted_revision() {
    let (data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let mut owner = profile.clone();
    owner.id = "fixture-owner".into();
    let servers = [server(&profile.id, "fixture-member", ServerType::Plex)];
    let update = |expected_revision| {
        engine.storage.commit_plex_link(PlexLinkUpdate {
            local: &profile.id,
            owner: &owner,
            account_token: "fixture-account",
            member: &owner,
            member_token: "fixture-member",
            servers: &servers,
            expected_revision,
        })
    };
    update(None).unwrap();
    let (_, first) = engine
        .storage
        .link_account_session(&profile.id, &owner.id)
        .unwrap();
    let scope = crate::services::library_cache::LibraryCacheScope {
        profile_id: profile.id.clone(),
        server_id: servers[0].id.clone(),
        key: "library".into(),
    };
    let revision = engine.storage.library_cache_revision(&scope);
    let page = LibraryPage {
        items: vec![],
        total_count: Some(0),
    };
    engine.storage.save_library(&scope, &page, 1).unwrap();
    update(Some(&first)).unwrap();
    assert!(engine.storage.cached_library(&scope).unwrap().is_none());
    assert_eq!(
        engine
            .storage
            .save_library_if_current(&scope, &page, 2, revision)
            .unwrap(),
        None
    );
    let current = engine.storage.library_cache_revision(&scope);
    let (_, second) = engine
        .storage
        .link_account_session(&profile.id, &owner.id)
        .unwrap();
    assert_ne!(first, second);
    assert!(update(Some(&first)).is_err());
    assert_eq!(engine.storage.library_cache_revision(&scope), current);
    assert!(
        engine
            .storage
            .save_library_if_current(&scope, &page, 3, current)
            .unwrap()
            .is_some()
    );
    assert_eq!(engine.linked_plex_accounts().unwrap().len(), 1);

    drop(engine);
    let reopened = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    assert_eq!(
        reopened
            .storage
            .link_account_session(&profile.id, &owner.id)
            .unwrap()
            .1,
        second
    );
}

#[test]
fn disconnecting_one_of_two_plex_servers_invalidates_only_pending_edits() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let mut owner = profile.clone();
    owner.id = "fixture-owner".into();
    let first = server(&profile.id, "fixture-member", ServerType::Plex);
    let mut second = first.clone();
    second.id = "second-server".into();
    second.machine_id = "second-machine".into();
    let servers = [first, second];
    let update = |expected_revision| {
        engine.storage.commit_plex_link(PlexLinkUpdate {
            local: &profile.id,
            owner: &owner,
            account_token: "fixture-account",
            member: &owner,
            member_token: "fixture-member",
            servers: &servers,
            expected_revision,
        })
    };
    let revision = || {
        engine
            .storage
            .link_account_session(&profile.id, &owner.id)
            .unwrap()
            .1
    };
    update(None).unwrap();
    let pending = revision();
    engine.remove_server(servers[0].id.clone()).unwrap();
    assert!(matches!(
        update(Some(&pending)),
        Err(CinlumError::Auth { .. })
    ));
    let remaining = engine.list_servers().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, servers[1].id);
    let fresh = revision();
    assert_ne!(pending, fresh);
    update(Some(&fresh)).unwrap();
    assert_eq!(engine.list_servers().unwrap().len(), 2);
}

#[test]
fn disconnected_plex_edits_stay_disconnected_until_a_fresh_sign_in() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let mut owner = profile.clone();
    owner.id = "fixture-owner".into();
    let servers = [server(&profile.id, "fixture-member", ServerType::Plex)];
    let update = |expected_revision| {
        engine.storage.commit_plex_link(PlexLinkUpdate {
            local: &profile.id,
            owner: &owner,
            account_token: "fixture-account",
            member: &owner,
            member_token: "fixture-member",
            servers: &servers,
            expected_revision,
        })
    };
    update(None).unwrap();
    let (_, revision) = engine
        .storage
        .link_account_session(&profile.id, &owner.id)
        .unwrap();
    engine.remove_server("fixture-server".into()).unwrap();
    assert!(update(Some(&revision)).is_err());
    assert!(engine.linked_plex_accounts().unwrap().is_empty());
    assert!(engine.list_servers().unwrap().is_empty());

    update(None).unwrap();
    assert!(update(Some(&revision)).is_err());
    assert_eq!(engine.linked_plex_accounts().unwrap().len(), 1);
}

#[test]
fn legacy_watch_rows_survive_upgrade_and_restart_without_inheriting_the_current_account() {
    let data = tempfile::tempdir().unwrap();
    let path = crate::storage::database_path(data.path());
    // Older versions could queue several positions for one item without
    // recording which account was active at the time.
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE offline_watch_queue (
                id INTEGER PRIMARY KEY AUTOINCREMENT, profile_id TEXT NOT NULL,
                server_id TEXT NOT NULL, item_id TEXT NOT NULL, position_ms INTEGER NOT NULL,
                is_watched INTEGER NOT NULL, updated_at INTEGER NOT NULL
            );
            INSERT INTO offline_watch_queue VALUES
                (1, 'default', 'fixture-server', 'item', 100, 0, 1),
                (2, 'default', 'fixture-server', 'item', 200, 0, 2);",
        )
        .unwrap();
    let open = || CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    let engine = open();
    let mut connection = server("default", "current", ServerType::Emby);
    engine.add_manual_server(connection.clone()).unwrap();
    assert!(engine.offline_watch_replay("default").unwrap().is_empty());
    let current = engine
        .storage
        .stage_watch_update(&connection, "item", 300, false)
        .unwrap();
    drop(engine);

    let reopened = open();
    connection.access_token = "refreshed".into();
    reopened.add_manual_server(connection).unwrap();
    let replay = reopened.offline_watch_replay("default").unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].0.0, current);
    assert_eq!(replay[0].1.access_token, "refreshed");
    reopened
        .acknowledge_offline_watch_state(current, Ok(()))
        .unwrap();
    let retained = reopened
        .storage
        .take_offline_watch_queue("default")
        .unwrap();
    assert_eq!(
        retained.iter().map(|row| row.3).collect::<Vec<_>>(),
        [100, 200]
    );
    assert!(reopened.offline_watch_replay("default").unwrap().is_empty());
}

#[test]
fn queued_progress_stays_with_provider_user_across_account_replacement() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap().id;
    let mut original = server(&profile, "account-a", ServerType::Jellyfin);
    engine.add_manual_server(original.clone()).unwrap();
    let old = engine
        .storage
        .stage_watch_update(&original, "item", 5, false)
        .unwrap();
    let replacement = server(&profile, "account-b", ServerType::Jellyfin);
    engine.add_manual_server(replacement.clone()).unwrap();
    assert!(engine.offline_watch_replay(&profile).unwrap().is_empty());
    engine
        .storage
        .stage_watch_update(&replacement, "item", 9, false)
        .unwrap();
    let replay = engine.offline_watch_replay(&profile).unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].0.3, 9);
    original.access_token = "refreshed".into();
    engine.add_manual_server(original.clone()).unwrap();
    let newer = engine
        .storage
        .stage_watch_update(&original, "item", 8, false)
        .unwrap();
    engine.acknowledge_offline_watch_state(old, Ok(())).unwrap();
    assert_eq!(engine.offline_watch_replay(&profile).unwrap()[0].0.0, newer);
    assert_eq!(
        engine
            .storage
            .take_offline_watch_queue(&profile)
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn shared_directory_skips_live_stops_and_recovers_abandoned_reports() {
    use tokio::time::{Duration, timeout};
    let (data, first) = engine();
    let profile = first.active_profile().unwrap().id;
    let mut connection = server(&profile, "account", ServerType::Jellyfin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.base_url = format!("http://{}", listener.local_addr().unwrap());
    first.add_manual_server(connection.clone()).unwrap();
    let second = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    let owner = ProgressOwner::from(&connection);
    let stage = || {
        first
            .stage_playback_progress(owner.clone(), "item".into(), 5, 100)
            .unwrap()
    };
    timeout(Duration::from_secs(5), async {
        let stop = stage();
        tokio::select! {
            result = second.sync_offline_watch_states() => assert_eq!(result.unwrap(), 0),
            _ = listener.accept() => panic!("replayed a live Stop"),
        }
        let (sent, event) = tokio::join!(
            first.deliver_playback_progress(
                stop,
                owner.clone(),
                "item".into(),
                5,
                100,
                "stopped".into()
            ),
            watch_event(&listener, "/Sessions/Playing/Stopped", "204 No Content")
        );
        sent.unwrap();
        assert_eq!(event["PositionTicks"], 50_000);
        assert!(second.offline_watch_replay(&profile).unwrap().is_empty());
        for abandoned in [false, true] {
            let pending = stage();
            let path = first.watch_claim_path(pending.id());
            drop(pending);
            assert!(!path.exists());
            if abandoned {
                // A terminated process leaves the file but releases its lock.
                std::fs::File::create_new(&path).unwrap();
            }
            let (synced, event) = tokio::join!(
                second.sync_offline_watch_states(),
                watch_event(&listener, "/Sessions/Playing/Progress", "204 No Content")
            );
            assert_eq!(synced.unwrap(), 1);
            assert_eq!(event["PositionTicks"], 50_000);
            assert!(!path.exists());
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shared_directory_orders_replay_and_live_delivery_without_blocking_staging() {
    use tokio::io::AsyncWriteExt;
    use tokio::time::{Duration, timeout};
    let (data, first) = engine();
    let profile = first.active_profile().unwrap().id;
    let mut connection = server(&profile, "account", ServerType::Jellyfin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.base_url = format!("http://{}", listener.local_addr().unwrap());
    first.add_manual_server(connection.clone()).unwrap();
    let second = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    let owner = ProgressOwner::from(&connection);
    first
        .storage
        .stage_watch_update(&connection, "item", 1, false)
        .unwrap();
    timeout(Duration::from_secs(5), async {
        let replay = first.sync_offline_watch_states();
        tokio::pin!(replay);
        // Keep polling the client through the request body. Accepting the
        // socket alone can happen before the client has sent any headers.
        let (mut old, progress) = tokio::select! {
            done = &mut replay => panic!("replay finished before provider reply: {done:?}"),
            request = read_watch_request(&listener, "/Sessions/Playing/Progress") => request,
        };
        assert_eq!(progress["PositionTicks"], 10_000);
        let stop = second
            .stage_playback_progress(owner.clone(), "item".into(), 5, 100)
            .unwrap();
        assert_eq!(
            first
                .storage
                .item_watch_update_id(&connection, "item")
                .unwrap(),
            Some(stop.id())
        );
        let delivery =
            second.deliver_playback_progress(stop, owner, "item".into(), 5, 100, "stopped".into());
        tokio::pin!(delivery);
        tokio::select! {
            done = &mut delivery => panic!("delivery bypassed replay: {done:?}"),
            _ = listener.accept() => panic!("two engines sent overlapping requests"),
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
        old.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(replay.await.unwrap(), 1);
        let (sent, event) = tokio::join!(
            delivery,
            watch_event(&listener, "/Sessions/Playing/Stopped", "204 No Content")
        );
        sent.unwrap();
        assert_eq!(event["PositionTicks"], 50_000);
        assert!(
            first
                .storage
                .take_offline_watch_queue(&profile)
                .unwrap()
                .is_empty()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn live_success_and_concurrent_replays_cannot_restore_an_old_position() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap().id;
    let mut connection = server(&profile, "account", ServerType::Jellyfin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(connection.clone()).unwrap();
    engine
        .storage
        .stage_watch_update(&connection, "item", 1, false)
        .unwrap();
    let waiting = std::cell::Cell::new(10000);
    let endpoint = async {
        for (expected, status) in [(10000, "503 Busy"), (50000, "204 No Content")] {
            waiting.set(expected);
            let event = watch_event(&listener, "/Sessions/Playing/Progress", status).await;
            assert_eq!(event["PositionTicks"], expected);
        }
        waiting.set(0);
    };
    let (a,b,c,()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(biased;engine.sync_offline_watch_states(),
            engine.report_progress_for_profile(profile.clone(),connection.id,"item".into(),5,100,"playing".into()),
            engine.sync_offline_watch_states(), endpoint)
    }).await.unwrap_or_else(|_| match waiting.get() {
        0 => panic!("Replay did not finish after both POSTs"),
        ticks => panic!("Missing POST /Sessions/Playing/Progress with PositionTicks={ticks}")
    });
    assert_eq!(a.unwrap(), 0);
    b.unwrap();
    assert_eq!(c.unwrap(), 0);
    assert!(
        engine
            .storage
            .take_offline_watch_queue(&profile)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn managed_plex_refresh_preserves_watch_ownership_but_manual_refresh_does_not() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let mut member = profile.clone();
    member.id = "member".into();
    let mut plex = server(&profile.id, "old", ServerType::Plex);
    plex.user_id = None;
    let manual = crate::storage::watch_account(&plex);
    let link = |connection: &ServerConnection| {
        engine.storage.commit_plex_link(PlexLinkUpdate {
            local: &profile.id,
            owner: &profile,
            account_token: "fixture",
            member: &member,
            member_token: "fixture",
            servers: std::slice::from_ref(connection),
            expected_revision: None,
        })
    };
    link(&plex).unwrap();
    engine
        .storage
        .enqueue_offline_watch_state(&profile.id, &plex.id, "movie", 5, false)
        .unwrap();
    plex.access_token = "new".into();
    assert_ne!(manual, crate::storage::watch_account(&plex));
    link(&plex).unwrap();
    let replay = engine.offline_watch_replay(&profile.id).unwrap();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].1.access_token, "new");
}

#[tokio::test]
async fn explicit_seerr_profile_survives_switch_before_submission() {
    use tokio::io::AsyncWriteExt;
    let (_data, engine) = engine();
    let initial = engine.active_profile().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings = AppSettings {
        seerr_url: Some(format!("http://{}", listener.local_addr().unwrap())),
        seerr_api_key: Some("fixture".into()),
        seerr_http_allowed_url: Some(format!("http://{}", listener.local_addr().unwrap())),
        ..Default::default()
    };
    engine.save_settings(settings).unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    engine.switch_profile(other.id, None).unwrap();
    let response = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
        assert!(request.starts_with("POST /api/v1/request "));
        socket
            .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    };
    let request = engine.request_on_seerr_for_profile(
        initial.id,
        SeerrRequestPayload {
            tmdb_id: 1,
            media_type: MediaType::Movie,
            is_4k: false,
            seasons: vec![],
            server_id: None,
            profile_id: None,
            root_folder: None,
        },
    );
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(request, response)
    })
    .await
    .expect("Expected Seerr POST /api/v1/request and its response within five seconds");
    result.unwrap();
}

#[tokio::test]
async fn catalog_and_secondary_refreshes_distinguish_empty_from_unavailable() {
    let (_data, engine) = engine();
    let seed = CatalogItem {
        id: "1".into(),
        source: CatalogSource::Seerr,
        media_type: MediaType::Movie,
        title: "Fixture".into(),
        year: None,
        summary: None,
        poster_url: None,
        backdrop_url: None,
        rating: None,
        external_ids: ExternalIds {
            tmdb: Some("1".into()),
            tvdb: None,
            imdb: None,
            plex_guid: None,
        },
        in_watchlist: false,
        seerr_status: None,
        matched_local_items: vec![],
    };
    assert!(
        engine
            .get_catalog_detail_with_lookup(seed.clone())
            .await
            .unwrap()
            .1
    );
    assert!(engine.get_playlists().await.unwrap().is_empty());
    assert!(engine.get_live_tv_channels().await.unwrap().is_empty());
    assert!(!engine.get_explore_result().await.unwrap().configured);
    assert!(
        engine
            .get_dvr_schedule()
            .await
            .unwrap()
            .failed_server_ids
            .is_empty()
    );
    let profile = engine.active_profile().unwrap();
    engine
        .add_manual_server(server(&profile.id, "fixture", ServerType::Plex))
        .unwrap();
    assert!(
        !engine
            .get_catalog_detail_with_lookup(seed.clone())
            .await
            .unwrap()
            .1
    );
    assert!(engine.get_playlists().await.is_err());
    assert!(engine.get_live_tv_channels().await.is_err());
    let schedule = engine.get_dvr_schedule().await.unwrap();
    assert!(schedule.recordings.is_empty());
    assert_eq!(schedule.failed_server_ids, ["fixture-server"]);
    let db = rusqlite::Connection::open(crate::storage::database_path(_data.path())).unwrap();
    db.execute_batch("CREATE TRIGGER reject_delete BEFORE DELETE ON servers BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert!(engine.remove_server("fixture-server".into()).is_err());
    assert_eq!(engine.list_servers().unwrap().len(), 1);

    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut online = server(&profile.id, "online", ServerType::Jellyfin);
    online.id = "online".into();
    online.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(online).unwrap();
    let task = tokio::spawn(async move {
        // Both the catalog and copy picker search by title and provider ID.
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            assert!(
                request.contains("SearchTerm=Fixture") || request.contains("AnyProviderIdEquals=")
            );
            let body = r#"{"TotalRecordCount":1,"Items":[{"Id":"1","Type":"Movie","Name":"Fixture","ProviderIds":{"Tmdb":"1"}}]}"#;
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let (detail, complete) = engine.get_catalog_detail_with_lookup(seed).await.unwrap();
    assert!(!complete);
    assert_eq!(detail.local_items.len(), 1);
    let copies = engine
        .lookup_media_copies(detail.local_items[0].clone())
        .await
        .unwrap();
    assert!(!copies.complete);
    assert_eq!(copies.matches.len(), 1);
    tokio::time::timeout(std::time::Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn quick_connect_pending_is_bound_to_profile_revision_and_server() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_data, engine) = engine();
    let original = engine.active_profile().unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        for body in [
            r#"{"Secret":"fixture","Code":"123"}"#,
            r#"{"Authenticated":false}"#,
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert!(socket.read(&mut [0; 4096]).await.unwrap() > 0);
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let state = engine
        .jellyfin_start_quick_connect(base.clone())
        .await
        .unwrap();
    assert!(
        engine
            .jellyfin_poll_quick_connect(format!("{base}/other"), state.secret.clone())
            .await
            .is_err()
    );
    assert!(
        engine
            .jellyfin_poll_quick_connect(base.clone(), state.secret.clone())
            .await
            .unwrap()
            .is_none()
    );
    fixture.await.unwrap();
    let pending = engine
        .profile_session
        .lock()
        .unwrap()
        .pending_quick
        .clone()
        .unwrap();
    engine.switch_profile(other.id, None).unwrap();
    engine.switch_profile(original.id.clone(), None).unwrap();
    assert!(matches!(
        engine.jellyfin_poll_quick_connect(base, state.secret).await,
        Err(CinlumError::Auth { .. })
    ));
    assert!(
        engine
            .commit_sign_in(
                &pending.profile,
                server(&original.id, "late", ServerType::Jellyfin),
                Some(pending.attempt)
            )
            .is_err()
    );
    assert!(engine.list_servers().unwrap().is_empty());
}

#[test]
fn late_sign_in_cannot_restore_a_deleted_profile_connection() {
    let (_data, engine) = engine();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    engine.switch_profile(other.id.clone(), None).unwrap();
    let profile = engine.profile_context().unwrap();
    engine.delete_profile(other.id.clone()).unwrap();
    assert!(
        engine
            .commit_sign_in(&profile, server(&other.id, "late", ServerType::Emby), None)
            .is_err()
    );
    assert!(engine.storage.list_servers(&other.id).unwrap().is_empty());
}

async fn serve_movie_detail(
    listener: &tokio::net::TcpListener,
    explicit: bool,
    on_metadata: impl FnOnce(),
) {
    use tokio::io::AsyncWriteExt;
    let body = if explicit {
        r#"{"Id":"movie","Type":"Movie","MediaSources":[{"Id":"other"}]}"#
    } else {
        r#"{"Id":"movie","Type":"Movie"}"#
    };
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
    assert!(request.starts_with("GET /Users/original/Items/movie "));
    on_metadata();
    socket
        .write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn implicit_source_round_trips_only_without_explicit_editions() {
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        let mut connection = server(&profile.id, "original", kind);
        connection.base_url = format!("http://{}", listener.local_addr().unwrap());
        engine.add_manual_server(connection.clone()).unwrap();
        for (explicit, version, valid) in [
            (false, None, true),
            (false, Some("movie"), true),
            (false, Some("removed"), false),
            (true, Some("movie"), false),
        ] {
            let (result, ()) = tokio::join!(
                engine.start_playback_session(
                    connection.id.clone(),
                    "movie".into(),
                    version.map(str::to_owned),
                    TranscodeQuality::Original
                ),
                serve_movie_detail(&listener, explicit, || {}),
            );
            if valid {
                assert_eq!(result.unwrap().version_id, "movie");
            } else {
                assert!(matches!(result, Err(CinlumError::NotFound { .. })));
            }
        }
    }
}

#[tokio::test]
async fn download_rechecks_provider_user_after_metadata_load() {
    for user in ["other", "original"] {
        let (_data, engine) = engine();
        let profile = engine.profile_context().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut connection = server(&profile.id, "original", ServerType::Jellyfin);
        connection.base_url = format!("http://{}", listener.local_addr().unwrap());
        engine.add_manual_server(connection.clone()).unwrap();
        let item = crate::clients::plex::parse_plex_item(
            &connection,
            &serde_json::json!({"ratingKey":"movie","type":"movie"}),
        );
        let (result, ()) = tokio::join!(
            engine.enqueue_download(item),
            serve_movie_detail(&listener, false, || {
                connection.user_id = Some(user.into());
                connection.access_token = "refreshed".into();
                engine.commit_sign_in(&profile, connection, None).unwrap();
            }),
        );
        if user == "original" {
            let queued = result.unwrap();
            assert_eq!(queued.status, DownloadStatus::Queued);
            engine.delete_download(queued.id).unwrap();
        } else {
            assert!(matches!(result, Err(CinlumError::InvalidInput { .. })));
            assert!(engine.list_downloads().unwrap().is_empty());
        }
    }
}

async fn expect_request(mut task: tokio::task::JoinHandle<()>, request: &str) {
    match tokio::time::timeout(std::time::Duration::from_secs(5), &mut task).await {
        Ok(result) => result.unwrap(),
        Err(_) => {
            task.abort();
            panic!("Timed out waiting for {request}");
        }
    }
}

#[tokio::test]
async fn paused_plex_heartbeat_is_live_only_and_preserves_a_pending_checkpoint() {
    use tokio::io::AsyncWriteExt;
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let mut connection = server(&profile.id, "fixture", ServerType::Plex);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(connection.clone()).unwrap();
    let owner = ProgressOwner::from(&connection);
    let endpoint = tokio::spawn(async move {
        crate::clients::plex::serve_test_identity(&listener, "fixture-machine").await;
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
        assert!(
            request
                .lines()
                .next()
                .unwrap()
                .contains("&state=paused&time=1200&duration=30000")
        );
        socket
            .write_all(b"HTTP/1.1 503 Busy\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    });
    assert!(
        engine
            .plex_heartbeat(&owner, "item", 1200, 30000, false)
            .await
            .is_err()
    );
    expect_request(endpoint, "paused timeline").await;
    assert_eq!(
        engine
            .storage
            .item_watch_update_id(&connection, "item")
            .unwrap(),
        None
    );
    let pending = engine
        .storage
        .stage_watch_update(&connection, "item", 8000, false)
        .unwrap();
    engine
        .plex_heartbeat(&owner, "item", 1200, 30000, true)
        .await
        .unwrap();
    assert_eq!(
        engine
            .storage
            .item_watch_update_id(&connection, "item")
            .unwrap(),
        Some(pending)
    );
}

#[tokio::test]
async fn plex_replay_preserves_original_duration_and_update_time_across_restart() {
    use tokio::io::AsyncWriteExt;
    let (data, engine) = engine();
    let profile = engine.active_profile().unwrap().id;
    let mut connection = server(&profile, "fixture", ServerType::Plex);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    connection.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(connection.clone()).unwrap();
    let name = engine.active_profile().unwrap().name;
    let endpoint = tokio::spawn(async move {
        for replay in [false, true] {
            crate::clients::plex::serve_test_identity(&listener, "fixture-machine").await;
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            let line = request.lines().next().unwrap();
            assert!(line.starts_with("GET /:/timeline?"));
            assert_eq!(
                request
                    .lines()
                    .any(|h| h.eq_ignore_ascii_case(&format!("X-Plex-Device-Name: {name}"))),
                !replay
            );
            assert!(line.contains("&time=1200&duration=30000"));
            assert_eq!(line.contains("&offline=1&updated=12345678"), replay);
            let status = if replay { "204 No Content" } else { "503 Busy" };
            socket
                .write_all(
                    format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let old = engine
        .storage
        .stage_watch_update(&connection, "item", 5, false)
        .unwrap();
    engine
        .report_progress(
            connection.id.clone(),
            "item".into(),
            1200,
            30000,
            "playing".into(),
        )
        .await
        .unwrap();
    assert!(
        engine
            .storage
            .watch_timeline(old, &connection)
            .unwrap()
            .is_none()
    );
    drop(engine);
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    assert_eq!(
        db.execute("UPDATE offline_watch_queue SET updated_at=12345678", [])
            .unwrap(),
        1
    );
    drop(db);
    let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    assert_eq!(reopened.sync_offline_watch_states().await.unwrap(), 1);
    assert!(
        reopened
            .storage
            .take_offline_watch_queue(&profile)
            .unwrap()
            .is_empty()
    );
    expect_request(endpoint, "Plex /:/timeline live and replay requests").await;
}

#[tokio::test]
async fn room_download_resolves_exact_edition_without_a_connected_server() {
    let (data, engine) = engine();
    let profile = engine.active_profile().unwrap().id;
    let path = data.path().join("episode.mkv");
    std::fs::write(&path, b"fixture").unwrap();
    let row = DownloadItem {
        id: crate::storage::scoped_download_id(&profile, "s", "ep", "hd"),
        profile_id: profile,
        server_id: "s".into(),
        item_id: "ep".into(),
        version_id: Some("hd".into()),
        duration_ms: 90_000,
        media_type: MediaType::Episode,
        title: "Pilot".into(),
        subtitle: None,
        thumb_url: None,
        status: DownloadStatus::Completed,
        progress: 1.0,
        downloaded_bytes: 7,
        total_bytes: 7,
        local_path: Some(path.to_string_lossy().into_owned()),
        error_message: None,
        progress_owner: None,
    };
    engine.storage.upsert_download(&row).unwrap();
    let lookup = |version: &str| {
        engine
            .completed_download("s".into(), "ep".into(), Some(version.into()))
            .unwrap()
    };
    assert!(lookup("sd").is_none());
    assert_eq!(lookup("hd").unwrap().duration_ms, 90_000);
    let (detail, session) = engine
        .prepare_video_playback(
            "s".into(),
            "ep".into(),
            Some("hd".into()),
            TranscodeQuality::Original,
        )
        .await
        .unwrap();
    assert!(detail.is_none() && session.is_offline);
    assert_eq!(session.version_id, "hd");
    let other = engine
        .create_profile("Guest".into(), None, None, None)
        .unwrap();
    engine.switch_profile(other.id, None).unwrap();
    assert!(lookup("hd").is_none());
    engine.switch_profile(row.profile_id, None).unwrap();
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        let mut original = server("default", "A", kind);
        original.id = "s".into();
        let mut owned = engine.storage.list_downloads("default").unwrap().remove(0);
        owned.progress_owner = Some((&original).into());
        engine.storage.upsert_download(&owned).unwrap();
        let mut replacement = original.clone();
        replacement.user_id = Some("B".into());
        engine.add_manual_server(replacement).unwrap();
        assert!(lookup("hd").is_none());
        assert!(
            engine
                .completed_download("s".into(), "ep".into(), None)
                .unwrap()
                .is_none()
        );
        assert!(engine.list_downloads().unwrap()[0].progress_owner.is_none());
        original.access_token = "refreshed".into();
        engine.add_manual_server(original).unwrap();
        assert_eq!(lookup("hd").unwrap().progress_owner, owned.progress_owner);
        assert_eq!(
            engine.list_downloads().unwrap()[0].progress_owner,
            owned.progress_owner
        );
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(lookup("hd").is_none());
}

#[test]
fn recent_rooms_migrate_and_remove_by_relay() {
    let dir = tempfile::tempdir().unwrap();
    let path = crate::storage::database_path(dir.path());
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "
        CREATE TABLE recent_watch_rooms(profile_id TEXT, code TEXT, last_title TEXT,
          last_joined_epoch INTEGER, PRIMARY KEY(profile_id, code));
        INSERT INTO recent_watch_rooms VALUES ('default', 'K7MQ2X', 'Legacy', 1);
    ",
        )
        .unwrap();
    let engine = CinlumEngine::new(dir.path().to_string_lossy().into_owned()).unwrap();
    let code = "K7MQ2X";
    for (relay, title) in [
        ("ws://a", Some("First")),
        ("ws://b", Some("Second")),
        ("ws://a", None),
    ] {
        engine
            .storage
            .upsert_recent_watch_room("default", code, title, relay)
            .unwrap();
    }
    let rooms = engine.wt_list_recent_rooms().unwrap();
    assert_eq!(rooms.len(), 3);
    assert!(
        rooms
            .iter()
            .any(|r| r.relay_url.as_deref() == Some("ws://a")
                && r.last_title.as_deref() == Some("First"))
    );
    engine
        .wt_remove_recent_room(code.into(), Some("ws://a".into()))
        .unwrap();
    engine.wt_remove_recent_room(code.into(), None).unwrap();
    let remaining = engine.wt_list_recent_rooms().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].last_title.as_deref(), Some("Second"));
}

#[tokio::test]
async fn stale_library_actions_are_rejected_after_account_or_profile_replacement() {
    let (_data, engine) = engine();
    let user = server("default", "A", ServerType::Jellyfin);
    let owner = ProgressOwner::from(&user);
    engine.add_manual_server(user.clone()).unwrap();
    assert!(engine.mutation_server(&owner).is_ok());
    engine
        .add_manual_server(server("default", "B", ServerType::Jellyfin))
        .unwrap();
    assert!(matches!(
        engine
            .set_favorite_for_owner(owner.clone(), "1".into(), true)
            .await,
        Err(CinlumError::Auth { .. })
    ));
    assert!(matches!(
        engine
            .set_watched_for_owner(owner.clone(), "1".into(), true)
            .await,
        Err(CinlumError::Auth { .. })
    ));
    let item = crate::clients::plex::parse_plex_item(
        &user,
        &serde_json::json!({"ratingKey":"1","title":"Fixture","type":"movie"}),
    );
    assert_eq!(owner, engine.media_action_owner(user.clone()));
    engine.add_manual_server(user).unwrap();
    let other = engine
        .create_profile("Guest".into(), None, None, None)
        .unwrap();
    engine.switch_profile(other.id, None).unwrap();
    assert!(matches!(
        engine.mutation_server(&owner),
        Err(CinlumError::Auth { .. })
    ));
    assert!(matches!(
        engine
            .enqueue_download_for_profile("default".into(), item, None)
            .await,
        Err(CinlumError::Auth { .. })
    ));
    assert!(matches!(
        engine
            .toggle_watchlist_for_profile("default".into(), "1".into(), true)
            .await,
        Err(CinlumError::Auth { .. })
    ));
}

async fn respond_to_manual_change(listener: &tokio::net::TcpListener, method: &str, status: &str) {
    use tokio::io::AsyncWriteExt;
    let (mut socket, _) = listener.accept().await.unwrap();
    let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
    assert!(
        request.starts_with(&format!("{method} /Users/A/PlayedItems/1 ")),
        "{request}"
    );
    socket
        .write_all(
            format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn manual_ack_failure_recovers_without_replaying_the_old_checkpoint() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let (data, engine) = engine();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", ServerType::Jellyfin);
        user.base_url = format!("http://{}", listener.local_addr().unwrap());
        engine.add_manual_server(user.clone()).unwrap();
        let owner = ProgressOwner::from(&user);
        let old = engine
            .storage
            .stage_watch_timeline(&owner, "1", 20, false, Some(100))
            .unwrap();
        let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_cleanup BEFORE DELETE ON offline_watch_queue
            BEGIN SELECT RAISE(ABORT, 'fixture cleanup failure'); END;",
        )
        .unwrap();
        let mut preparing = engine.begin_resume_read(&user, "1");
        let (result, ()) = tokio::join!(
            engine.set_watched_for_owner(owner.clone(), "1".into(), true),
            respond_to_manual_change(&listener, "POST", "204 No Content")
        );
        assert!(matches!(
            result,
            Err(CinlumError::WatchedChangeAccepted { .. })
        ));
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "1").unwrap(),
            Some((true, Some(old), true))
        );
        assert_eq!(preparing.finish(), Some(0));
        assert_eq!(engine.begin_resume_read(&user, "1").finish(), Some(0));
        drop(engine);
        let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
        assert_eq!(reopened.sync_offline_watch_states().await.unwrap(), 0);
        db.execute_batch("DROP TRIGGER reject_cleanup").unwrap();
        assert_eq!(reopened.sync_offline_watch_states().await.unwrap(), 1);
        assert!(
            reopened
                .storage
                .item_watch_update_id(&user, "1")
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .storage
                .manual_watch_items("default")
                .unwrap()
                .is_empty()
        );
        let (result, ()) = tokio::join!(
            reopened.set_watched_for_owner(owner.clone(), "1".into(), false),
            respond_to_manual_change(&listener, "DELETE", "403 Forbidden")
        );
        assert!(
            result.is_err() && !matches!(result, Err(CinlumError::WatchedChangeAccepted { .. }))
        );
        assert!(
            reopened
                .storage
                .manual_watch_items("default")
                .unwrap()
                .is_empty()
        );
    })
    .await
    .expect("manual acknowledgement recovery must not send stale progress");
}

#[tokio::test]
async fn direct_acceptance_with_missing_receipt_remains_retryable() {
    let (data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut server = server("default", "A", ServerType::Jellyfin);
    server.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(server.clone()).unwrap();
    let owner = ProgressOwner::from(&server);
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_cleanup BEFORE DELETE ON manual_watch_changes
        BEGIN SELECT RAISE(ABORT,'cleanup'); END;
        CREATE TRIGGER reject_receipt BEFORE UPDATE OF accepted ON manual_watch_changes
        BEGIN SELECT RAISE(ABORT,'receipt'); END;",
    )
    .unwrap();
    let change = engine
        .prepare_watched_change(owner.clone(), "1".into(), true)
        .unwrap();
    let request_id = change.request_id.clone();
    let (result, ()) = tokio::join!(
        engine.deliver_watched_change_outcome(change),
        respond_to_manual_change(&listener, "POST", "204 No Content")
    );
    assert!(matches!(result, Ok(WatchedDelivery::ReceiptFailed(_))));
    assert_eq!(
        engine
            .pending_watched_request(&owner, "1")
            .unwrap()
            .unwrap()
            .request_id,
        request_id
    );
}

#[tokio::test]
async fn replay_notifies_on_provider_acceptance_even_when_checkpoint_cleanup_fails() {
    let (data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut server = server("default", "A", ServerType::Jellyfin);
    server.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(server.clone()).unwrap();
    let owner = ProgressOwner::from(&server);
    let row = engine
        .storage
        .stage_watch_timeline(&owner, "1", 20, false, Some(100))
        .unwrap();
    assert!(
        engine
            .storage
            .journal_watched_change(&owner, "1", true, Some(row))
            .unwrap()
    );
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_cleanup BEFORE DELETE ON offline_watch_queue
         BEGIN SELECT RAISE(ABORT, 'fixture cleanup failure'); END;",
    )
    .unwrap();
    let mut events = engine.subscribe_watched_replays();
    db.execute_batch(
        "CREATE TRIGGER reject_receipt BEFORE UPDATE OF accepted ON manual_watch_changes
         BEGIN SELECT RAISE(ABORT, 'fixture receipt failure'); END;",
    )
    .unwrap();
    let sync = async {
        let (count, ()) = tokio::join!(
            engine.sync_offline_watch_states(),
            respond_to_manual_change(&listener, "POST", "204 No Content")
        );
        assert_eq!(count.unwrap(), 0);
        assert_eq!(
            events.try_recv().unwrap(),
            WatchedReplay::ReceiptFailed(WatchedChoice {
                request_id: String::new(),
                owner: owner.clone(),
                item_id: "1".into(),
                watched: true
            })
        );
        assert_eq!(
            engine.pending_watched_choice(&owner, "1").unwrap(),
            Some(true)
        );
        db.execute_batch("DROP TRIGGER reject_receipt").unwrap();
        let (count, ()) = tokio::join!(
            engine.sync_offline_watch_states(),
            respond_to_manual_change(&listener, "POST", "204 No Content")
        );
        assert_eq!(count.unwrap(), 0);
        assert_eq!(
            events.try_recv().unwrap(),
            WatchedReplay::Accepted(WatchedChoice {
                request_id: String::new(),
                owner: owner.clone(),
                item_id: "1".into(),
                watched: true
            })
        );
        assert_eq!(engine.pending_watched_choice(&owner, "1").unwrap(), None);
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "1").unwrap(),
            Some((true, Some(row), true))
        );
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
        db.execute_batch("DROP TRIGGER reject_cleanup").unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        assert_eq!(
            engine.storage.manual_watch_change(&owner, "1").unwrap(),
            None
        );
        assert!(events.try_recv().is_err());
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), sync)
        .await
        .expect("cleanup must not resend the accepted change");
}

#[tokio::test]
async fn lost_manual_reply_retries_before_progress_and_rejection_unblocks_the_item() {
    for rejected in [false, true] {
        let (data, engine) = engine();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", ServerType::Jellyfin);
        user.base_url = format!("http://{}", listener.local_addr().unwrap());
        engine.add_manual_server(user.clone()).unwrap();
        let owner = ProgressOwner::from(&user);
        // Bound each scenario independently, after opening its database.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let old = engine
                .storage
                .stage_watch_timeline(&owner, "1", 20, false, Some(100))
                .unwrap();
            let lose_reply = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("POST /Users/A/PlayedItems/1 "));
                // Close after receiving the write without returning a status.
            };
            let (result, ()) = tokio::join!(
                engine.set_watched_for_owner(owner.clone(), "1".into(), true),
                lose_reply
            );
            assert!(matches!(result, Err(CinlumError::Network { .. })));
            assert_eq!(
                engine.storage.manual_watch_change(&owner, "1").unwrap(),
                Some((true, Some(old), false))
            );
            drop(engine);
            let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
            let serve = async {
                if rejected {
                    respond_to_manual_change(&listener, "POST", "403 Forbidden").await;
                    let event =
                        watch_event(&listener, "/Sessions/Playing/Progress", "204 No Content")
                            .await;
                    assert_eq!(event["PositionTicks"], 200000);
                } else {
                    respond_to_manual_change(&listener, "POST", "204 No Content").await;
                }
            };
            let mut events = reopened.subscribe_watched_replays();
            assert_eq!(
                reopened.pending_watched_choice(&owner, "1").unwrap(),
                Some(true)
            );
            let choice = reopened
                .pending_watched_request(&owner, "1")
                .unwrap()
                .unwrap();
            assert!(choice.watched && !choice.request_id.is_empty());
            let (count, ()) = tokio::join!(reopened.sync_offline_watch_states(), serve);
            assert_eq!(
                events.try_recv().unwrap(),
                if rejected {
                    WatchedReplay::Rejected(choice)
                } else {
                    WatchedReplay::Accepted(choice)
                }
            );
            assert!(events.try_recv().is_err());
            assert_eq!(reopened.pending_watched_choice(&owner, "1").unwrap(), None);
            // Either the manual write or the old progress was accepted, never both.
            assert_eq!(count.unwrap(), 1);
            assert_eq!(
                reopened.storage.manual_watch_change(&owner, "1").unwrap(),
                None
            );
            assert_eq!(
                reopened.storage.item_watch_update_id(&user, "1").unwrap(),
                None
            );
            let (result, ()) = tokio::join!(
                reopened.set_watched_for_owner(owner, "1".into(), false),
                respond_to_manual_change(&listener, "DELETE", "204 No Content")
            );
            result.unwrap();
        })
        .await
        .unwrap_or_else(|_| {
            panic!("manual replay must settle before the next write (rejected={rejected})")
        });
    }
}

#[tokio::test]
async fn interrupted_manual_change_precedes_only_newer_checkpoints_on_recovery() {
    use tokio::io::AsyncWriteExt;
    for newer in [false, true] {
        let (data, engine) = engine();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", ServerType::Jellyfin);
        user.base_url = format!("http://{}", listener.local_addr().unwrap());
        engine.add_manual_server(user.clone()).unwrap();
        let owner = ProgressOwner::from(&user);
        // Bound each scenario independently, after opening its database.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let old = engine
                .storage
                .stage_watch_timeline(&owner, "1", 20, false, Some(100))
                .unwrap();
            let task = tokio::spawn({
                let engine = engine.clone();
                let owner = owner.clone();
                async move { engine.set_watched_for_owner(owner, "1".into(), false).await }
            });
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            assert!(request.starts_with("DELETE /Users/A/PlayedItems/1 "));
            assert_eq!(
                engine.storage.manual_watch_change(&owner, "1").unwrap(),
                Some((false, Some(old), false))
            );
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            let _ = socket.shutdown().await;
            if newer {
                engine
                    .storage
                    .stage_watch_timeline(&owner, "1", 80, false, Some(100))
                    .unwrap();
            }
            drop(engine);
            let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
            let (count, ()) = tokio::join!(
                reopened.sync_offline_watch_states(),
                respond_to_manual_change(&listener, "DELETE", "503 Unavailable")
            );
            assert_eq!(count.unwrap(), 0);
            let serve = async {
                respond_to_manual_change(&listener, "DELETE", "204 No Content").await;
                if newer {
                    let event =
                        watch_event(&listener, "/Sessions/Playing/Progress", "204 No Content")
                            .await;
                    assert_eq!(event["PositionTicks"], 800000);
                }
            };
            let (count, ()) = tokio::join!(reopened.sync_offline_watch_states(), serve);
            assert_eq!(count.unwrap(), if newer { 2 } else { 1 });
            assert!(
                reopened
                    .storage
                    .manual_watch_items("default")
                    .unwrap()
                    .is_empty()
            );
            assert!(
                reopened
                    .storage
                    .take_offline_watch_queue("default")
                    .unwrap()
                    .is_empty()
            );
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "replay must respect manual changes and their checkpoint boundary (newer={newer})"
            )
        });
    }
}

#[tokio::test]
async fn stop_after_manual_recovery_rechecks_account_and_uses_the_current_route() {
    use tokio::io::AsyncWriteExt;
    for switched in [true, false] {
        let (_data, engine) = engine();
        let initial = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let refreshed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", ServerType::Jellyfin);
        user.base_url = format!("http://{}", initial.local_addr().unwrap());
        engine.storage.upsert_server(&user).unwrap();
        let owner = ProgressOwner::from(&user);
        engine
            .storage
            .journal_watched_change(&owner, "1", false, None)
            .unwrap();
        let stop = engine
            .stage_playback_progress(owner.clone(), "1".into(), 80, 100)
            .unwrap();
        let id = stop.id();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let respond = async {
                let (mut socket, _) = initial.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("DELETE /Users/A/PlayedItems/1 "));
                let mut current = user.clone();
                current.base_url = format!("http://{}", refreshed.local_addr().unwrap());
                current.access_token = "refreshed".into();
                if switched {
                    current.user_id = Some("B".into());
                }
                engine.storage.upsert_server(&current).unwrap();
                socket
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                if !switched {
                    let event =
                        watch_event(&refreshed, "/Sessions/Playing/Stopped", "204 No Content")
                            .await;
                    assert_eq!(event["PositionTicks"], 800000);
                }
            };
            let (result, ()) = tokio::join!(
                engine.deliver_playback_progress(
                    stop,
                    owner,
                    "1".into(),
                    80,
                    100,
                    "stopped".into()
                ),
                respond
            );
            result.unwrap();
            assert_eq!(
                engine.storage.item_watch_update_id(&user, "1").unwrap(),
                switched.then_some(id)
            );
        })
        .await
        .unwrap_or_else(|_| {
            panic!("Stop timed out after manual recovery (account switched: {switched})")
        });
    }
}

#[tokio::test]
async fn desktop_stop_persists_while_a_provider_write_is_pending() {
    use tokio::io::AsyncWriteExt;
    let (data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut user = server("default", "A", ServerType::Jellyfin);
    user.base_url = format!("http://{}", listener.local_addr().unwrap());
    let owner = ProgressOwner::from(&user);
    engine.add_manual_server(user.clone()).unwrap();
    let old = engine
        .stage_playback_progress(owner.clone(), "1".into(), 20, 100)
        .unwrap();
    let pending = tokio::spawn({
        let engine = engine.clone();
        let owner = owner.clone();
        async move { engine.set_watched_for_owner(owner, "1".into(), true).await }
    });
    let (mut socket, _) =
        tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
    let mut request = String::new();
    tokio::io::AsyncBufReadExt::read_line(
        &mut tokio::io::BufReader::new(&mut socket),
        &mut request,
    )
    .await
    .unwrap();
    assert!(request.starts_with("POST /Users/A/PlayedItems/1 "));
    let stop = engine
        .stage_playback_progress(owner.clone(), "1".into(), 80, 100)
        .unwrap();
    assert_ne!(old.id(), stop.id());
    let reopened = Storage::open(crate::storage::database_path(data.path())).unwrap();
    assert_eq!(
        reopened.take_offline_watch_queue("default").unwrap()[0].3,
        80
    );
    socket
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    pending.await.unwrap().unwrap();
    assert_eq!(
        engine.storage.item_watch_update_id(&user, "1").unwrap(),
        Some(stop.id())
    );
    engine
        .deliver_playback_progress(old, owner, "1".into(), 20, 100, "playing".into())
        .await
        .unwrap();
    assert_eq!(
        engine.storage.item_watch_update_id(&user, "1").unwrap(),
        Some(stop.id())
    );
}

#[tokio::test]
async fn rejoin_forwards_creation_choice_and_records_only_confirmed_media() {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio_tungstenite::tungstenite::Message;
    let (_dir, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("ws://{}/v1/ws", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        for create in [false, true] {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
            while let Some(Ok(frame)) = socket.next().await {
                if !frame.is_text() {
                    continue;
                }
                let message: Value = serde_json::from_slice(&frame.into_data()).unwrap();
                if message["type"] == "join" {
                    assert_eq!(message["create"].as_bool().unwrap_or(false), create);
                    socket
                        .send(Message::Text(
                            json!({
                                "type":"joined", "code":"K7MQ2X", "you":{"peerId":"self"},
                                "room":{"epoch":1, "rev":1, "phase":"paused", "participants":[{"peerId":"self","host":true}]}
                            })
                            .to_string()
                            .into(),
                        ))
                        .await
                        .unwrap();
                } else if message["type"] == "setMedia" && !create {
                    socket.send(Message::Text(json!({
                        "type":"room","epoch":2,"rev":2,"phase":"paused",
                        "media":message["media"],"participants":[{"peerId":"self","host":true}]
                    }).to_string().into())).await.unwrap();
                } else if message["type"] == "leave" {
                    break;
                }
            }
        }
    });
    let provider = server("default", "fixture", ServerType::Plex);
    let mut movie = crate::clients::plex::parse_plex_item(
        &provider,
        &json!({"ratingKey":"1","title":"Accepted","type":"movie"}),
    );
    for create in [false, true] {
        let older = engine.wt_prepare_room(None, Some(relay.clone())).unwrap();
        let latest = engine
            .wt_prepare_room(Some("K7MQ2X".into()), Some(relay.clone()))
            .unwrap();
        engine
            .wt_connect_room(latest, "Fixture".into(), false, create)
            .await
            .unwrap();
        assert!(
            engine
                .wt_connect_room(older, "Late".into(), true, false)
                .await
                .is_err()
        );
        assert!(
            engine
                .wt_connect_room(latest, "Repeat".into(), false, create)
                .await
                .is_err()
        );
        assert!(engine.wt_request_current(latest));
        assert!(engine.wt_state().is_some_and(|room| room.is_connected));
        assert!(
            engine
                .record_recent_room(
                    &engine.profile_context().unwrap(),
                    older,
                    "ABCDEF",
                    None,
                    &relay
                )
                .is_err()
        );
        if create {
            movie.title = "Unconfirmed".into();
            let state = engine.wt_state().unwrap();
            assert!(
                engine
                    .wt_set_media_for_epoch(
                        state.room_code,
                        state.relay_url,
                        state.self_peer_id,
                        state.media_epoch,
                        movie.clone(),
                        None,
                        0
                    )
                    .unwrap()
            );
        } else {
            assert!(engine.wt_set_media(movie.clone(), None, 0));
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while engine.wt_state().unwrap().media_epoch != 2 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("relay must confirm the new movie");
        }
        assert_eq!(
            engine.wt_list_recent_rooms().unwrap()[0]
                .last_title
                .as_deref(),
            Some("Accepted")
        );
        engine.wt_leave_room();
    }
    movie.title = "Rejected".into();
    assert!(!engine.wt_set_media(movie, None, 0));
    let rooms = engine.wt_list_recent_rooms().unwrap();
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].relay_url.as_deref(), Some(relay.as_str()));
    assert_eq!(rooms[0].last_title.as_deref(), Some("Accepted"));
    tokio::time::timeout(std::time::Duration::from_secs(3), fixture)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn rejected_join_still_owns_its_error_until_superseded() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let (_data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("ws://{}/v1/ws", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
        while let Some(Ok(frame)) = socket.next().await {
            if frame.is_text()
                && serde_json::from_slice::<serde_json::Value>(&frame.into_data()).unwrap()["type"]
                    == "join"
            {
                socket
                    .send(Message::Text(
                        r#"{"type":"error","code":"expired","message":"Room expired"}"#.into(),
                    ))
                    .await
                    .unwrap();
                break;
            }
        }
    });
    let request = engine
        .wt_prepare_room(Some("K7MQ2X".into()), Some(relay.clone()))
        .unwrap();
    let error = engine
        .wt_connect_room(request, "Guest".into(), false, false)
        .await
        .unwrap_err();
    expect_request(fixture, "Watch Together relay join").await;
    assert!(error.to_string().contains("Room expired"));
    assert!(engine.wt_request_latest(request));
    assert!(!engine.wt_request_current(request));
    assert!(engine.wt_state().is_none());
    assert!(engine.wt_list_recent_rooms().unwrap().is_empty());
    let next = engine.wt_prepare_room(None, Some(relay)).unwrap();
    assert!(!engine.wt_request_latest(request));
    assert!(engine.wt_request_latest(next));
    engine.wt_end_room();
    assert!(!engine.wt_request_latest(next));
}

#[tokio::test]
async fn silent_relay_timeout_keeps_the_request_but_retires_the_socket() {
    use futures_util::StreamExt;
    let (_data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("ws://{}/v1/ws", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
        while let Some(Ok(_)) = socket.next().await {}
    });
    let request = engine
        .wt_prepare_room(Some("K7MQ2X".into()), Some(relay))
        .unwrap();
    let error = engine
        .wt_connect_room(request, "Guest".into(), false, false)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Relay did not answer handshake"));
    assert!(engine.wt_request_latest(request));
    assert!(!engine.wt_request_current(request));
    assert!(engine.wt_list_recent_rooms().unwrap().is_empty());
    tokio::time::timeout(std::time::Duration::from_secs(3), fixture)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn room_reservations_cannot_cross_profiles_or_survive_leave() {
    let (_data, engine) = engine();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    let reserve = || {
        engine
            .wt_prepare_room(Some("K7MQ2X".into()), Some("ws://127.0.0.1:1".into()))
            .unwrap()
    };
    let old = reserve();
    engine.switch_profile(other.id, None).unwrap();
    assert!(!engine.wt_request_latest(old));
    let current = reserve();
    assert!(matches!(
        engine
            .wt_connect_room(old, "Delayed".into(), false, false)
            .await,
        Err(CinlumError::Auth { .. })
    ));
    assert!(engine.wt_request_current(current));
    engine.wt_leave_room();
    assert!(matches!(
        engine
            .wt_connect_room(current, "Left".into(), false, false)
            .await,
        Err(CinlumError::Auth { .. })
    ));
    assert!(!engine.wt_request_current(current));
    assert!(!engine.wt_request_latest(current));
    assert!(engine.wt_list_recent_rooms().unwrap().is_empty());
}

async fn read_watch_request(
    listener: &tokio::net::TcpListener,
    path: &str,
) -> (tokio::net::TcpStream, serde_json::Value) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
    let (socket, _) = listener.accept().await.unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert!(line.starts_with(&format!("POST {path} ")), "{line}");
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = Some(size.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).await.unwrap();
    let event: serde_json::Value = serde_json::from_slice(&body).unwrap();
    (reader.into_inner(), event)
}

async fn watch_event(
    listener: &tokio::net::TcpListener,
    path: &str,
    status: &str,
) -> serde_json::Value {
    use tokio::io::AsyncWriteExt;
    let (mut socket, event) = read_watch_request(listener, path).await;
    socket
        .write_all(
            format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    event
}

#[test]
fn pending_resume_requires_matching_timeline_and_restarts_at_eof() {
    let (data, engine) = engine();
    let user = server("default", "A", ServerType::Jellyfin);
    let owner = ProgressOwner::from(&user);
    engine
        .storage
        .stage_watch_timeline(&owner, "1", 95, true, Some(100))
        .unwrap();
    drop(engine);
    let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    let storage = &reopened.storage;
    assert_eq!(
        storage.pending_resume_position(&owner, "1").unwrap(),
        Some(95)
    );
    assert_eq!(storage.pending_resume_position(&owner, "2").unwrap(), None);
    for other in [
        ProgressOwner {
            profile_id: "other".into(),
            ..owner.clone()
        },
        ProgressOwner {
            server_id: "other".into(),
            ..owner.clone()
        },
        ProgressOwner {
            account: "other".into(),
            ..owner.clone()
        },
    ] {
        assert_eq!(storage.pending_resume_position(&other, "1").unwrap(), None);
    }
    storage
        .stage_watch_timeline(&owner, "1", 100, true, Some(100))
        .unwrap();
    assert_eq!(
        storage.pending_resume_position(&owner, "1").unwrap(),
        Some(0)
    );
    storage.stage_watch_update(&user, "1", 0, true).unwrap();
    assert_eq!(storage.pending_resume_position(&owner, "1").unwrap(), None);
}

#[tokio::test]
async fn same_item_replay_closes_the_first_session_without_consuming_the_next_checkpoint() {
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        let (_data, engine) = engine();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", kind);
        user.base_url = format!("http://{}", listener.local_addr().unwrap());
        let owner = ProgressOwner::from(&user);
        engine.add_manual_server(user.clone()).unwrap();
        let events = async {
            for (route, position) in [("", 0), ("/Stopped", 100), ("", 0), ("/Progress", 5)] {
                let event = watch_event(
                    &listener,
                    &format!("/Sessions/Playing{route}"),
                    "204 No Content",
                )
                .await;
                assert_eq!(event["PositionTicks"], position * 10_000);
            }
        };
        let play = async {
            let start = || {
                engine.report_playback_progress(owner.clone(), "1".into(), 0, 100, "started".into())
            };
            start().await.unwrap();
            let busy = engine.watch_writes.lock().await;
            let stop = engine
                .stage_playback_progress(owner.clone(), "1".into(), 100, 100)
                .unwrap();
            let delivery = engine.deliver_playback_progress(
                stop,
                owner.clone(),
                "1".into(),
                100,
                100,
                "stopped".into(),
            );
            tokio::pin!(delivery);
            tokio::select! {
                biased;
                _ = &mut delivery => panic!("delivery bypassed the busy writer"),
                _ = tokio::task::yield_now() => {}
            }
            let replay = engine
                .stage_playback_progress(owner.clone(), "1".into(), 5, 100)
                .unwrap();
            drop(busy);
            delivery.await.unwrap();
            assert_eq!(
                engine.storage.item_watch_update_id(&user, "1").unwrap(),
                Some(replay.id())
            );
            start().await.unwrap();
            engine
                .deliver_playback_progress(
                    replay,
                    owner.clone(),
                    "1".into(),
                    5,
                    100,
                    "playing".into(),
                )
                .await
                .unwrap();
            assert_eq!(
                engine.storage.item_watch_update_id(&user, "1").unwrap(),
                None
            );
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(events, play);
        })
        .await
        .unwrap();
    }
}

#[test]
fn pending_resume_survives_failed_observer_registration() {
    let (data, engine) = engine();
    let user = server("default", "A", ServerType::Jellyfin);
    engine
        .storage
        .stage_watch_timeline(&(&user).into(), "movie", 2500, false, Some(8000))
        .unwrap();
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_read_slot BEFORE INSERT ON resume_reads
        BEGIN SELECT RAISE(FAIL, 'fixture write failure'); END;",
    )
    .unwrap();
    let mut observation = engine.begin_resume_read(&user, "movie");
    assert!(observation.slot.is_none());
    assert_eq!(observation.finish(), Some(2500));
    assert_eq!(engine.begin_resume_read(&user, "unrelated").finish(), None);
}

#[test]
fn failed_observer_update_does_not_undo_staging_or_acknowledgement() {
    let (data, reader) = engine();
    let writer = Storage::open(crate::storage::database_path(data.path())).unwrap();
    let user = server("default", "A", ServerType::Jellyfin);
    let owner = ProgressOwner::from(&user);
    writer
        .stage_watch_timeline(&owner, "movie", 1200, false, Some(8000))
        .unwrap();
    let mut observation = reader.begin_resume_read(&user, "movie");
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_update BEFORE UPDATE ON resume_reads
        BEGIN SELECT RAISE(ABORT, 'fixture observer failure'); END;",
    )
    .unwrap();
    let row = writer
        .stage_watch_timeline(&owner, "movie", 5100, false, Some(8000))
        .unwrap();
    assert_eq!(
        writer.item_watch_update_id(&user, "movie").unwrap(),
        Some(row)
    );
    assert_eq!(observation.finish(), Some(5100));
    let mut pending = reader.begin_resume_read(&user, "movie");
    writer
        .acknowledge_watched_change(&owner, "movie", Some(row))
        .unwrap();
    assert_eq!(writer.item_watch_update_id(&user, "movie").unwrap(), None);
    assert_eq!(pending.finish(), Some(0));

    let mut invalidated = reader.begin_resume_read(&user, "movie");
    db.execute_batch(
        "CREATE TRIGGER reject_replacement BEFORE INSERT ON resume_reads
        BEGIN SELECT RAISE(ABORT, 'fixture replacement failure'); END;",
    )
    .unwrap();
    writer
        .stage_watch_timeline(&owner, "movie", 4200, false, Some(8000))
        .unwrap();
    assert_eq!(invalidated.finish(), Some(4200));
}

#[test]
fn acknowledged_position_survives_failed_observer_cleanup() {
    let (data, reader) = engine();
    let writer = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    let user = server("default", "A", ServerType::Jellyfin);
    let mut observation = reader.begin_resume_read(&user, "movie");
    let row = writer
        .storage
        .stage_watch_timeline(&(&user).into(), "movie", 5100, false, Some(8000))
        .unwrap();
    writer.storage.delete_offline_watch_entry(row).unwrap();
    let db = rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_cleanup BEFORE DELETE ON resume_reads
        BEGIN SELECT RAISE(FAIL, 'fixture cleanup failure'); END;",
    )
    .unwrap();
    assert_eq!(observation.finish(), Some(5100));
    assert_eq!(reader.begin_resume_read(&user, "movie").finish(), None);
}

#[test]
fn shared_resume_observations_only_follow_the_exact_owner_and_item() {
    let (data, reader) = engine();
    let writer = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    let server = server("default", "A", ServerType::Jellyfin);
    let owner = ProgressOwner::from(&server);
    let mut observation = reader.begin_resume_read(&server, "movie");
    let other = reader
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    for (profile, source, account, item, position) in [
        (
            "default",
            server.id.as_str(),
            owner.account.as_str(),
            "movie",
            2500,
        ),
        (&other.id, &server.id, &owner.account, "movie", 3000),
        ("default", "other", &owner.account, "movie", 4000),
        ("default", &server.id, "other", "movie", 5000),
        ("default", &server.id, &owner.account, "another", 6000),
    ] {
        let scoped = ProgressOwner {
            profile_id: profile.into(),
            server_id: source.into(),
            account: account.into(),
        };
        let row = writer
            .storage
            .stage_watch_timeline(&scoped, item, position, false, Some(8000))
            .unwrap();
        writer.storage.delete_offline_watch_entry(row).unwrap();
    }
    assert_eq!(observation.finish(), Some(2500));
    let mut later = reader.begin_resume_read(&server, "movie");
    assert_eq!(later.finish(), None);
    let mut end = reader.begin_resume_read(&server, "movie");
    writer
        .storage
        .stage_watch_timeline(&owner, "movie", 8000, true, Some(8000))
        .unwrap();
    assert_eq!(end.finish(), Some(0));
}

#[tokio::test]
async fn reconnect_ack_during_detail_fetch_preserves_the_pending_position_once() {
    for episode in [false, true] {
        for action in [
            OverlappingWrite::Replay,
            OverlappingWrite::MarkWatched,
            OverlappingWrite::NewStop,
        ] {
            for separate_engine in [false, true] {
                check_reconnect_during_preparation(episode, action, separate_engine).await;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum OverlappingWrite {
    Replay,
    MarkWatched,
    NewStop,
}

async fn check_reconnect_during_preparation(
    episode: bool,
    action: OverlappingWrite,
    separate_engine: bool,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (_data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut user = server("default", "A", ServerType::Jellyfin);
    user.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(user.clone()).unwrap();
    engine
        .storage
        .stage_watch_timeline(&(&user).into(), "1", 2500, false, Some(8000))
        .unwrap();
    let writer = if separate_engine {
        CinlumEngine::new(_data.path().to_string_lossy().into_owned()).unwrap()
    } else {
        engine.clone()
    };
    let serve = async {
        let mut delivered = false;
        // Each playback reads the item and, for episodes, its parent.
        for _ in 0..if episode { 4 } else { 2 } {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let detail = line.starts_with("GET /Users/A/Items/1 ");
            let parent = line.starts_with("GET /Users/A/Items/season ");
            assert!(detail || parent, "{line}");
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            if !delivered && (if episode { parent } else { detail }) {
                delivered = true;
                match action {
                    OverlappingWrite::Replay => {
                        let (synced, event) = tokio::join!(
                            writer.sync_offline_watch_states(),
                            watch_event(&listener, "/Sessions/Playing/Progress", "204 No Content")
                        );
                        assert_eq!(synced.unwrap(), 1);
                        assert_eq!(event["PositionTicks"], 25_000_000);
                    }
                    OverlappingWrite::MarkWatched => {
                        let respond = async {
                            let (socket, _) = listener.accept().await.unwrap();
                            let mut reader = BufReader::new(socket);
                            let mut line = String::new();
                            reader.read_line(&mut line).await.unwrap();
                            assert!(line.starts_with("POST /Users/A/PlayedItems/1 "));
                            reader
                                .get_mut()
                                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                                .await
                                .unwrap();
                        };
                        let (saved, ()) = tokio::join!(
                            writer.set_watched_for_owner((&user).into(), "1".into(), true),
                            respond
                        );
                        saved.unwrap();
                    }
                    OverlappingWrite::NewStop => {
                        let (saved, event) = tokio::join!(
                            writer.report_playback_progress(
                                (&user).into(),
                                "1".into(),
                                5100,
                                8000,
                                "stopped".into()
                            ),
                            watch_event(&listener, "/Sessions/Playing/Stopped", "204 No Content")
                        );
                        saved.unwrap();
                        assert_eq!(event["PositionTicks"], 51_000_000);
                    }
                }
                assert_eq!(
                    engine.storage.item_watch_update_id(&user, "1").unwrap(),
                    None
                );
            }
            let body = if detail && episode {
                r#"{"Id":"1","Type":"Episode","Name":"Pilot","SeasonId":"season","IndexNumber":1,"UserData":{"PlaybackPositionTicks":10000000}}"#
            } else if detail {
                r#"{"Id":"1","Type":"Movie","Name":"Film","UserData":{"PlaybackPositionTicks":10000000}}"#
            } else {
                "[]"
            };
            reader
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    };
    let play = async {
        let first = match action {
            OverlappingWrite::Replay => 2500,
            OverlappingWrite::MarkWatched => 0,
            OverlappingWrite::NewStop => 5100,
        };
        for expected in [first, 1000] {
            let session = engine
                .start_playback_session(
                    user.id.clone(),
                    "1".into(),
                    None,
                    TranscodeQuality::Original,
                )
                .await
                .unwrap();
            assert_eq!(session.resume_position_ms, expected);
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(serve, play);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn session_events_and_high_progress_recovery_keep_distinct_routes() {
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        let (_data, engine) = engine();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut user = server("default", "A", kind);
        user.base_url = format!("http://{}/prefix", listener.local_addr().unwrap());
        let owner = ProgressOwner::from(&user);
        engine.add_manual_server(user.clone()).unwrap();
        let fixture = tokio::spawn(async move {
            for (route, pos, paused, status) in [
                ("", 0, Some(false), "204 No Content"),
                ("/Stopped", 8, None, "204 No Content"),
                ("", 1, Some(false), "204 No Content"),
                ("/Progress", 20, Some(false), "204 No Content"),
                ("/Progress", 45, Some(true), "204 No Content"),
                ("/Progress", 50, Some(false), "204 No Content"),
                ("/Stopped", 95, None, "503 Busy"),
                ("/Progress", 95, Some(true), "302 Found"),
                ("/Progress", 95, Some(true), "204 No Content"),
            ] {
                let event = watch_event(
                    &listener,
                    &format!("/prefix/Sessions/Playing{route}"),
                    status,
                )
                .await;
                assert_eq!(event["ItemId"], "1");
                assert_eq!(event["PositionTicks"], pos * 10_000);
                assert_eq!(event["IsPaused"].as_bool(), paused);
            }
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("POST /prefix/Users/A/PlayedItems/1 "));
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        let mut stale = owner.clone();
        stale.account = "replaced".into();
        engine
            .report_playback_progress(stale, "1".into(), 42, 100, "started".into())
            .await
            .unwrap();
        let pending = engine
            .storage
            .stage_watch_update(&user, "1", 1, false)
            .unwrap();
        for (state, pos) in [
            ("started", 0),
            ("paused", 5),
            ("playing", 6),
            ("stopped", 8),
        ] {
            engine
                .report_playback_progress(owner.clone(), "1".into(), pos, 0, state.into())
                .await
                .unwrap();
            assert_eq!(
                engine.storage.item_watch_update_id(&user, "1").unwrap(),
                Some(pending)
            );
        }
        for (state, pos) in [
            ("started", 1),
            ("playing", 20),
            ("paused", 45),
            ("playing", 50),
            ("stopped", 95),
        ] {
            engine
                .report_playback_progress(owner.clone(), "1".into(), pos, 100, state.into())
                .await
                .unwrap();
            if state == "started" {
                assert_eq!(
                    engine.storage.item_watch_update_id(&user, "1").unwrap(),
                    Some(pending)
                );
            }
        }
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        engine
            .storage
            .stage_watch_update(&user, "1", 0, true)
            .unwrap();
        assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 1);
        assert!(
            engine
                .storage
                .take_offline_watch_queue("default")
                .unwrap()
                .is_empty()
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), fixture)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn recovery_waits_for_live_delivery_and_keeps_interrupted_stops() {
    let (data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut user = server("default", "A", ServerType::Jellyfin);
    user.base_url = format!("http://{}", listener.local_addr().unwrap());
    let owner = ProgressOwner::from(&user);
    engine.add_manual_server(user.clone()).unwrap();
    let fixture = tokio::spawn(async move {
        for paused in [false, true] {
            let event =
                watch_event(&listener, "/Sessions/Playing/Progress", "204 No Content").await;
            assert_eq!(event["IsPaused"], paused);
        }
    });
    let tick = engine
        .stage_playback_progress(owner.clone(), "1".into(), 95, 100)
        .unwrap();
    assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
    engine
        .deliver_playback_progress(tick, owner.clone(), "1".into(), 95, 100, "playing".into())
        .await
        .unwrap();
    assert!(
        engine
            .storage
            .item_watch_update_id(&user, "1")
            .unwrap()
            .is_none()
    );
    let stop = engine
        .stage_playback_progress(owner, "1".into(), 77, 100)
        .unwrap();
    assert_eq!(engine.sync_offline_watch_states().await.unwrap(), 0);
    drop(stop);
    assert_eq!(engine.offline_watch_replay("default").unwrap().len(), 1);
    drop(engine);
    let reopened = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    assert_eq!(reopened.sync_offline_watch_states().await.unwrap(), 1);
    tokio::time::timeout(std::time::Duration::from_secs(3), fixture)
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn route_failover_only_updates_the_original_candidate_set() {
    let (_data, engine) = engine();
    let mut original = server(
        &engine.active_profile().unwrap().id,
        "fixture",
        ServerType::Plex,
    );
    original.alternate_urls = vec!["http://old.example".into()];
    let mut resolved = original.clone();
    std::mem::swap(&mut resolved.base_url, &mut resolved.alternate_urls[0]);
    for changed in ["base", "alternate", "none"] {
        let mut latest = original.clone();
        match changed {
            "base" => latest.base_url = "http://new.example".into(),
            "alternate" => latest.alternate_urls.clear(),
            _ => {}
        }
        engine.storage.upsert_server(&latest).unwrap();
        engine
            .storage
            .update_server_route(&resolved, &original.base_url, &original.alternate_urls)
            .unwrap();
        let stored = engine.storage.get_server(&original.id).unwrap();
        let expected = if changed == "none" {
            &resolved
        } else {
            &latest
        };
        assert_eq!(stored.base_url, expected.base_url);
        assert_eq!(stored.alternate_urls, expected.alternate_urls);
    }
}

#[tokio::test]
async fn aggregate_helpers_retain_the_original_connection_and_cached_home() {
    use tokio::io::AsyncWriteExt;
    let (_data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    let mut captured = server(&profile.id, "first", ServerType::Jellyfin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    captured.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.storage.upsert_server(&captured).unwrap();
    engine
        .storage
        .save_home(&ServerHomeSnapshot {
            server: captured.clone(),
            libraries: vec![],
            hubs: vec![Hub {
                id: "cached".into(),
                title: "First".into(),
                hub_key: "cached".into(),
                server_id: Some(captured.id.clone()),
                items: vec![],
            }],
            error: None,
        })
        .unwrap();
    engine.switch_profile(other.id.clone(), None).unwrap();
    engine
        .storage
        .upsert_server(&server(&other.id, "second", ServerType::Jellyfin))
        .unwrap();
    let fixture = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
        assert!(request.starts_with("GET /Users/first/Items?SearchTerm="));
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"Items\":[]}",
            )
            .await
            .unwrap();
    });
    engine
        .search_connection(captured.clone(), "query")
        .await
        .unwrap();
    expect_request(fixture, "GET /Users/first/Items?SearchTerm=").await;
    let home = engine.home_for_server(captured).await.unwrap();
    assert_eq!(home.server.profile_id, profile.id);
    assert_eq!(home.hubs[0].title, "First");
}

#[tokio::test]
async fn mobile_stop_persists_while_recovery_is_blocked_on_another_server() {
    use tokio::{
        io::AsyncWriteExt,
        net::TcpListener,
        time::{Duration, timeout},
    };
    let (data, engine) = engine();
    let recovering = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let playing = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut first = server("default", "A", ServerType::Jellyfin);
    first.base_url = format!("http://{}", recovering.local_addr().unwrap());
    let mut second = server("default", "B", ServerType::Emby);
    second.id = "second".into();
    second.base_url = format!("http://{}", playing.local_addr().unwrap());
    engine.add_manual_server(first.clone()).unwrap();
    engine.add_manual_server(second.clone()).unwrap();
    drop(
        engine
            .stage_playback_progress((&first).into(), "1".into(), 15, 100)
            .unwrap(),
    );
    let replay = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .sync_offline_watch_states_for_profile("default".into())
                .await
        }
    });
    let deadline = Duration::from_secs(5);
    let (mut socket, _) = timeout(deadline, recovering.accept())
        .await
        .unwrap()
        .unwrap();
    let stage = |position, state: &str| {
        engine
            .stage_playback_report((&second).into(), "1".into(), position, 100, state.into())
            .unwrap()
    };
    let pause = stage(30, "paused");
    let stop = stage(60, "stopped");
    let reopened = Storage::open(crate::storage::database_path(data.path())).unwrap();
    assert!(
        reopened
            .take_offline_watch_queue("default")
            .unwrap()
            .iter()
            .any(|row| row.1 == second.id && row.3 == 60)
    );
    assert!(!replay.is_finished());
    let delivery = tokio::spawn({
        let engine = engine.clone();
        let stop = stop.clone();
        async move {
            engine.deliver_playback_report(pause).await.unwrap();
            engine.deliver_playback_report(stop).await.unwrap();
        }
    });
    socket
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(
        timeout(deadline, replay).await.unwrap().unwrap().unwrap(),
        1
    );
    let event = timeout(
        deadline,
        watch_event(&playing, "/Sessions/Playing/Progress", "204 No Content"),
    )
    .await
    .unwrap();
    assert_eq!(event["IsPaused"], true);
    let event = timeout(
        deadline,
        watch_event(&playing, "/Sessions/Playing/Stopped", "204 No Content"),
    )
    .await
    .unwrap();
    assert_eq!(event["PositionTicks"], 600000);
    timeout(deadline, delivery).await.unwrap().unwrap();
    assert!(engine.deliver_playback_report(stop).await.is_err());
    assert!(
        reopened
            .take_offline_watch_queue("default")
            .unwrap()
            .is_empty()
    );
    let guest = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    engine.switch_profile(guest.id, None).unwrap();
    assert!(
        engine
            .sync_offline_watch_states_for_profile("default".into())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn folder_shuffle_keeps_parent_and_does_not_expand_to_library() {
    use tokio::io::AsyncWriteExt;
    let (_data, engine) = engine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut provider = server("default", "A", ServerType::Jellyfin);
    provider.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(provider.clone()).unwrap();
    let fixture = tokio::spawn(async move {
        for (parent, recursive) in [("child", false), ("root", true)] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            let path = request.lines().next().unwrap();
            assert!(path.contains(&format!("ParentId={parent}&")), "{path}");
            assert_eq!(path.contains("Recursive=true"), recursive);
            let body =
                r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Title"}],"TotalRecordCount":1}"#;
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let folder = engine
        .shuffle_library_folder(provider.id.clone(), "root".into(), "child".into())
        .await
        .unwrap();
    assert_eq!(folder[0].id, "1");
    assert_eq!(
        engine
            .shuffle_library(provider.id, "root".into())
            .await
            .unwrap()
            .len(),
        1
    );
    fixture.await.unwrap();
}

#[tokio::test]
async fn changed_seerr_configuration_rejects_an_earlier_confirmation() {
    let (_data, engine) = engine();
    let expected = AppSettings {
        seerr_url: Some("https://example.invalid".into()),
        seerr_api_key: Some("fixture".into()),
        ..Default::default()
    };
    for changed in [
        AppSettings {
            seerr_url: None,
            ..expected.clone()
        },
        AppSettings {
            seerr_api_key: None,
            ..expected.clone()
        },
        AppSettings {
            seerr_http_allowed_url: expected.seerr_url.clone(),
            ..expected.clone()
        },
    ] {
        engine.save_settings(changed).unwrap();
        let err = engine
            .request_on_seerr_if_current(
                "default".into(),
                SeerrRequestPayload {
                    tmdb_id: 1,
                    media_type: MediaType::Movie,
                    is_4k: false,
                    seasons: vec![],
                    server_id: None,
                    profile_id: None,
                    root_folder: None,
                },
                &expected,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, CinlumError::InvalidInput { message } if message.contains("settings changed"))
        );
    }
}

#[tokio::test]
async fn detail_enrichment_uses_provider_profile_after_switch() {
    use tokio::io::AsyncWriteExt;
    let (data, engine) = engine();
    let profile = engine.active_profile().unwrap();
    let other = engine
        .create_profile("Other".into(), None, None, None)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut source = server(&profile.id, "fixture", ServerType::Jellyfin);
    source.base_url = format!("http://{}", listener.local_addr().unwrap());
    engine.add_manual_server(source.clone()).unwrap();
    let provider = async {
        for body in [r#"{"Id":"movie","Type":"Movie"}"#, "[]", r#"{"Items":[]}"#] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
            if request.starts_with("GET /Users/fixture/Items/movie ") {
                engine.switch_profile(other.id.clone(), None).unwrap();
                // A non-text value makes an accidental read of the other profile fail
                // without ever contacting an external metadata service.
                let db =
                    rusqlite::Connection::open(crate::storage::database_path(data.path())).unwrap();
                db.execute(
                    "INSERT OR REPLACE INTO settings(profile_id,json) VALUES(?1, x'00')",
                    [&other.id],
                )
                .unwrap();
                assert!(engine.get_settings().is_err());
            }
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    };
    let (detail, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(engine.get_media_detail(source.id, "movie".into()), provider)
    })
    .await
    .unwrap();
    assert_eq!(engine.active_profile().unwrap().id, other.id);
    assert_eq!(detail.unwrap().item.id, "movie");
}
