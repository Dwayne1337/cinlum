use super::*;
use crate::storage::PlexLinkUpdate;

fn engine() -> (tempfile::TempDir, Arc<CinlumEngine>) {
    let data = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(data.path().to_string_lossy().into_owned()).unwrap();
    (data, engine)
}

fn server(profile: &str, token: &str, kind: ServerType) -> ServerConnection {
    ServerConnection {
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
    let (context, _, _) = engine.begin_profile_room(None, None).unwrap();
    engine.remember_plex_pin(7, context.clone()).unwrap();

    engine.switch_profile(other.id, None).unwrap();
    assert!(engine.pending_plex_context(7).is_err());
    assert!(
        engine
            .record_recent_room(&context, "ABCDEF", None, "ws://fixture/v1/ws")
            .is_err()
    );
    assert!(engine.wt_list_recent_rooms().unwrap().is_empty());

    engine.switch_profile(initial.id, None).unwrap();
    assert!(engine.pending_plex_context(7).is_err());
    assert!(
        engine
            .record_recent_room(&context, "ABCDEF", None, "ws://fixture/v1/ws")
            .is_err()
    );
    let current = engine.profile_context().unwrap();
    engine
        .record_recent_room(&current, "ABCDEF", Some("Fixture"), "ws://fixture/v1/ws")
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
    engine.remember_plex_pin(7, context.clone()).unwrap();
    engine.switch_profile(context.id.clone(), None).unwrap();
    assert_eq!(
        engine.pending_plex_context(7).unwrap().revision,
        context.revision
    );
}

#[test]
fn replacement_authorization_owns_completion() {
    let (_data, engine) = engine();
    let context = engine.profile_context().unwrap();
    engine.remember_plex_pin(7, context.clone()).unwrap();
    engine.remember_plex_pin(8, context.clone()).unwrap();
    assert!(engine.finish_plex_pin(7, &context).is_err());
    assert!(engine.pending_plex_context(8).is_ok());
    engine.finish_plex_pin(8, &context).unwrap();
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
    update(Some(&first)).unwrap();
    let (_, second) = engine
        .storage
        .link_account_session(&profile.id, &owner.id)
        .unwrap();
    assert_ne!(first, second);
    assert!(update(Some(&first)).is_err());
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
