use super::*;
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Fixture {
    base: String,
    fail_child_resources: Arc<AtomicBool>,
    child_pin: Arc<Mutex<String>>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fixture() -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fail = Arc::new(AtomicBool::new(false));
    let child_pin = Arc::new(Mutex::new(String::from("1234")));
    let requests = Arc::new(Mutex::new(vec![]));
    let (url, fail_c, pin_c, requests_c) = (
        base.clone(),
        fail.clone(),
        child_pin.clone(),
        requests.clone(),
    );
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let (base, fail, pin, requests) = (
                url.clone(),
                fail_c.clone(),
                pin_c.clone(),
                requests_c.clone(),
            );
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut buf = [0; 8192];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&bytes[..end]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let raw = String::from_utf8_lossy(&bytes);
                let path = raw.split_whitespace().nth(1).unwrap().to_string();
                let token = raw
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(k, _)| k.eq_ignore_ascii_case("x-plex-token"))
                            .map(|(_, v)| v.trim().to_string())
                    })
                    .unwrap_or_default();
                requests.lock().unwrap().push((path.clone(), token.clone()));
                let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                let form: std::collections::HashMap<_, _> =
                    url::form_urlencoded::parse(body.as_bytes())
                        .into_owned()
                        .collect();
                let mut status = 200;
                let value: Value = if path == "/api/v2/user" {
                    if token == "second" {
                        json!({"uuid":"second-uuid","title":"Second"})
                    } else if token == "owner" {
                        json!({"uuid":"owner-uuid","title":"Owner","thumb":format!("{base}/owner.png")})
                    } else if token == "child" {
                        json!({"uuid":"child-uuid","title":"Kids"})
                    } else {
                        status = 401;
                        json!({})
                    }
                } else if path == "/api/v2/home/users" && token == "second" {
                    json!({"users":[{"id":3,"uuid":"second-uuid","title":"Second"}]})
                } else if path == "/api/v2/home/users" {
                    json!({"users":[{"id":1,"uuid":"owner-uuid","title":"Owner","admin":true,"protected":true},
                        {"id":2,"uuid":"child-uuid","title":"Kids","restricted":true,"protected":!pin.lock().unwrap().is_empty(),"thumb":format!("{base}/child.png")} ]})
                } else if path.ends_with("/3/switch") && token == "second" {
                    json!({"user":{"authenticationToken":"second"}})
                } else if path.ends_with("/switch") {
                    let child = path.contains("/2/");
                    let required = if child {
                        pin.lock().unwrap().clone()
                    } else {
                        "4321".into()
                    };
                    if token != "owner"
                        || form.get("pin").map(String::as_str).unwrap_or("") != required
                    {
                        status = 401;
                        json!({})
                    } else {
                        json!({"user":{"authenticationToken":if child {"child"}else{"owner"}}})
                    }
                } else if path.starts_with("/api/v2/resources?") {
                    if token == "child" && fail.load(Ordering::Relaxed) {
                        status = 503;
                        json!({})
                    } else {
                        json!([{"name":"Test server","clientIdentifier":"shared-machine","provides":"server","owned":token=="owner","accessToken":format!("{token}-server"),"connections":[{"uri":base,"local":true,"relay":false}]}])
                    }
                } else if path.starts_with("/identity") {
                    json!({"MediaContainer":{"machineIdentifier":"shared-machine"}})
                } else if path.starts_with("/hubs?") {
                    json!({"MediaContainer":{"Hub":[{"hubIdentifier":"continueWatching","hubKey":"/hubs/continueWatching","title":"Continue Watching","Metadata":[{"ratingKey":"episode","type":"episode","title":format!("{token} episode"),"viewOffset":10000}]}]}})
                } else if path.starts_with("/library/metadata/42?") {
                    json!({"MediaContainer":{"Metadata":[{"type":"movie","title":"Film","ratingKey":"42","guid":"plex://movie/current"}]}})
                } else if path.starts_with("/library/metadata/43?")
                    || path.starts_with("/library/metadata/44?")
                {
                    let legacy = path.starts_with("/library/metadata/43?");
                    json!({"MediaContainer":{"Metadata":[{"type":"movie","title":"Film",
                        "ratingKey":if legacy {"43"} else {"44"},
                        "guid":if legacy {Some("com.plexapp.agents.imdb://tt100")} else {None},
                        "Guid":[{"id":"imdb://tt100"},{"id":"tmdb://123"}]}]}})
                } else if path.starts_with("/library/sections/watchlist/all?") {
                    if token == "second" {
                        json!({"MediaContainer":{"size":1,"totalSize":1,"Metadata":[
                            {"ratingKey":"current","type":"movie","title":"Film"}
                        ]}})
                    } else {
                        json!({"MediaContainer":{"size":0,"totalSize":0}})
                    }
                } else if path.starts_with("/hubs/sections/home/trending?") {
                    json!({"MediaContainer":{"size":0}})
                } else if path == "/library/sections" {
                    json!({"MediaContainer":{"Directory":[]}})
                } else if path == "/api/v2/home/users/restricted/2" {
                    assert_eq!(token, "owner");
                    *pin.lock().unwrap() = if form.get("removePin").is_some_and(|p| p == "1") {
                        String::new()
                    } else {
                        form.get("pin").unwrap().clone()
                    };
                    json!({})
                } else {
                    json!({"MediaContainer":{}})
                };
                let body = value.to_string();
                let label = if status == 200 { "OK" } else { "Error" };
                socket.write_all(format!("HTTP/1.1 {status} {label}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    Fixture {
        base,
        fail_child_resources: fail,
        child_pin,
        requests,
        task,
    }
}

fn engine(path: &std::path::Path, base: &str) -> Arc<CinlumEngine> {
    let mut engine = CinlumEngine::new(path.to_string_lossy().into()).unwrap();
    let inner = Arc::get_mut(&mut engine).unwrap();
    inner.plex = linked_plex_client(PlexClient::with_account_base(base.into()), &inner.storage);
    inner.explore = ExploreClient::with_watchlist_base(base.into());
    engine
}

#[tokio::test]
async fn fresh_plex_link_is_retryable_until_its_first_successful_selection() {
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path(), &fixture.base);
    let profile = engine.active_profile().unwrap();
    let stale = engine
        .prepare_plex_link(profile.id.clone(), "owner".into())
        .await
        .unwrap();
    let link = engine
        .prepare_plex_link(profile.id, "owner".into())
        .await
        .unwrap();

    assert!(
        engine
            .select_plex_member(link.clone(), "child-uuid".into(), Some("0000".into()))
            .await
            .is_err()
    );
    assert!(engine.linked_plex_accounts().unwrap().is_empty());
    engine
        .select_plex_member(link.clone(), "child-uuid".into(), Some("1234".into()))
        .await
        .unwrap();
    let request_count = fixture.requests.lock().unwrap().len();

    assert!(
        engine
            .select_plex_member(link, "child-uuid".into(), Some("1234".into()))
            .await
            .is_err()
    );
    assert!(
        engine
            .select_plex_member(stale, "owner-uuid".into(), Some("4321".into()))
            .await
            .is_err()
    );
    assert_eq!(fixture.requests.lock().unwrap().len(), request_count);
    assert_eq!(engine.linked_plex_accounts().unwrap().len(), 1);
}

#[tokio::test]
async fn plex_members_require_remote_pin_and_never_become_local_profiles() {
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let e = engine(data.path(), &fixture.base);
    let local = e.active_profile().unwrap();
    let link = e
        .prepare_plex_link(local.id.clone(), "owner".into())
        .await
        .unwrap();
    for pin in [None, Some("0000".into())] {
        assert!(
            e.select_plex_member(link.clone(), "owner-uuid".into(), pin)
                .await
                .is_err()
        );
    }
    assert!(e.list_servers().unwrap().is_empty());
    assert!(
        e.create_profile(" default ".into(), None, None, None)
            .is_err()
    );
    assert!(e.create_profile(" ".into(), None, None, None).is_err());
    assert!(
        e.create_profile("Kids".into(), None, Some("child-uuid".into()), None)
            .is_err()
    );
    e.select_plex_member(link.clone(), "owner-uuid".into(), Some("4321".into()))
        .await
        .unwrap();
    let owner = e.list_servers().unwrap().remove(0);
    assert!(e.admin_server(&owner.id).await.is_ok());
    let home = e.get_server_home(owner.id.clone()).await.unwrap();
    assert_eq!(home.hubs[0].items[0].title, "owner-server episode");
    let link = e.edit_plex_link("owner-uuid".into()).await.unwrap();
    fixture.fail_child_resources.store(true, Ordering::Relaxed);
    assert!(
        e.select_plex_member(link.clone(), "child-uuid".into(), Some("1234".into()))
            .await
            .is_err()
    );
    assert_eq!(e.list_servers().unwrap()[0].id, owner.id);
    fixture.fail_child_resources.store(false, Ordering::Relaxed);
    e.admin_set_profile_pin(
        owner.id.clone(),
        "child-uuid".into(),
        Some("5678".into()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(*fixture.child_pin.lock().unwrap(), "5678");
    e.admin_set_profile_pin(owner.id.clone(), "child-uuid".into(), None, None)
        .await
        .unwrap();
    let link = e.edit_plex_link("owner-uuid".into()).await.unwrap();
    assert!(
        !link
            .profiles()
            .iter()
            .find(|p| p.id == "child-uuid")
            .unwrap()
            .is_pin_protected
    );
    let other = e
        .create_profile("Guest".into(), None, None, Some("2468".into()))
        .unwrap();
    e.switch_profile_authenticated(other.id.clone(), Some("2468".into()))
        .await
        .unwrap();
    assert!(
        e.select_plex_member(link, "child-uuid".into(), None)
            .await
            .is_err()
    );
    assert!(e.list_servers().unwrap().is_empty());
    assert!(e.get_cached_home().unwrap().is_empty());
    assert!(e.linked_plex_accounts().unwrap().is_empty());
    assert!(e.admin_server(&owner.id).await.is_err());
    e.report_progress_for_profile(
        local.id.clone(),
        owner.id.clone(),
        "episode".into(),
        10000,
        100000,
        "stopped".into(),
    )
    .await
    .unwrap();
    // This linked fixture only advertises HTTP. The outgoing profile's
    // stop must remain durable without sending it under either account.
    assert!(
        !fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(path, _)| path.starts_with("/:/timeline"))
    );
    let reopened = engine(data.path(), &fixture.base);
    assert_eq!(reopened.active_profile().unwrap().id, other.id);
    assert!(
        reopened
            .storage
            .take_offline_watch_queue(&other.id)
            .unwrap()
            .is_empty()
    );
    reopened.switch_profile(local.id.clone(), None).unwrap();
    assert_eq!(
        reopened.download_resume_position((&owner).into(), "episode".into()),
        10000
    );
    assert_eq!(
        reopened.get_cached_home().unwrap()[0].hubs[0].items[0].title,
        "owner-server episode"
    );
    let link = reopened.edit_plex_link("owner-uuid".into()).await.unwrap();
    reopened
        .select_plex_member(link, "child-uuid".into(), None)
        .await
        .unwrap();
    assert_eq!(reopened.active_profile().unwrap().id, local.id);
    assert!(
        reopened
            .switch_profile_authenticated("child-uuid".into(), None)
            .await
            .is_err()
    );
    assert!(reopened.switch_profile("Owner".into(), None).is_err());
    let child = reopened.list_servers().unwrap().remove(0);
    assert!(!child.is_owned);
    assert_eq!(
        reopened.download_resume_position((&child).into(), "episode".into()),
        0
    );
    assert!(
        reopened
            .admin_set_profile_pin(
                child.id.clone(),
                "child-uuid".into(),
                Some("9999".into()),
                None
            )
            .await
            .is_err()
    );
    let child_home = reopened.get_server_home(child.id).await.unwrap();
    assert_eq!(child_home.hubs[0].items[0].title, "child-server episode");
    assert_eq!(reopened.list_profiles().unwrap().len(), 2);
    assert_eq!(reopened.list_profiles().unwrap()[0].name, "Default");
}

#[test]
fn legacy_plex_migration_keeps_only_the_unlocked_member_in_default() {
    for (active, available) in [("owner", true), ("child", true), ("child", false)] {
        let data = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(data.path().join("cinlum.sqlite3")).unwrap();
        db.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY,name TEXT NOT NULL,avatar_url TEXT,plex_home_uuid TEXT,pin_hash TEXT,is_active INTEGER NOT NULL DEFAULT 0);
            INSERT INTO profiles(id,name,plex_home_uuid) VALUES('owner','Alex','owner-id'),('child','Kids','child-id');
            CREATE TABLE plex_account(id INTEGER PRIMARY KEY,auth_token TEXT,owner_uuid TEXT);
            INSERT INTO plex_account VALUES(1,'account','owner-id');
            CREATE TABLE profile_sessions(profile_id TEXT PRIMARY KEY,auth_token TEXT);
            INSERT INTO profile_sessions VALUES('owner','owner-session'),('child','child-session');
            CREATE TABLE servers(id TEXT,name TEXT,server_type TEXT,base_url TEXT,alternate_urls_json TEXT,access_token TEXT,user_id TEXT,machine_id TEXT,is_owned INTEGER,profile_id TEXT,PRIMARY KEY(id,profile_id));
            INSERT INTO servers SELECT 'plex','Movies','plex','http://localhost','[]',id,NULL,'machine',1,id FROM profiles;
            INSERT INTO servers SELECT 'local','TV','jellyfin','http://localhost','[]',id,NULL,'other',1,id FROM profiles;").unwrap();
        db.execute(
            "ALTER TABLE profiles ADD COLUMN plex_available INTEGER NOT NULL DEFAULT 1",
            [],
        )
        .unwrap();
        assert_eq!(
            db.execute(
                "UPDATE profiles SET is_active=1,plex_available=?2 WHERE id=?1",
                rusqlite::params![active, available]
            )
            .unwrap(),
            1
        );
        drop(db);
        for _ in 0..2 {
            let e = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
            let local = e.active_profile().unwrap();
            assert_eq!(local.name, "Default");
            assert!(local.plex_home_uuid.is_none());
            assert!(e.delete_profile(local.id.clone()).is_err());
            assert_eq!(e.list_profiles().unwrap().len(), 1);
            assert!(e.switch_profile("Kids".into(), None).is_err());
            assert!(e.storage.cached_home("plex").unwrap().is_none());
            let links = e.linked_plex_accounts().unwrap();
            let servers = e.list_servers().unwrap();
            if !available {
                assert!(links.is_empty() && servers.is_empty());
            } else {
                assert_eq!(servers.len(), 2);
                assert_eq!(links.len(), 1);
                assert_eq!(links[0].member_id, format!("{active}-id"));
                assert_eq!(links[0].account_name, "Alex");
                let server = servers.iter().find(|s| s.id == "plex").unwrap();
                assert_eq!(server.is_owned, active == "owner");
                assert_eq!(
                    e.plex_session(server).unwrap().unwrap(),
                    format!("{active}-session")
                );
            }
        }
    }
}

#[test]
fn legacy_database_migration_preserves_local_servers_and_invalidates_unscoped_home_cache() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("cinlum.sqlite3");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY,name TEXT NOT NULL,avatar_url TEXT,plex_home_uuid TEXT,pin_hash TEXT,is_active INTEGER NOT NULL DEFAULT 0);
        INSERT INTO profiles(id,name,is_active) VALUES('default','Default',1);
        CREATE TABLE servers(id TEXT PRIMARY KEY,name TEXT NOT NULL,server_type TEXT NOT NULL,base_url TEXT NOT NULL,alternate_urls_json TEXT NOT NULL DEFAULT '[]',access_token TEXT NOT NULL,user_id TEXT,machine_id TEXT NOT NULL,is_owned INTEGER NOT NULL DEFAULT 1,profile_id TEXT NOT NULL);
        INSERT INTO servers(id,name,server_type,base_url,access_token,machine_id,profile_id) VALUES('j','Local','jellyfin','http://localhost','test','j','default');
        CREATE TABLE home_cache(server_id TEXT PRIMARY KEY,json TEXT NOT NULL);").unwrap();
    let mut snapshot = ServerHomeSnapshot {
        server: ServerConnection {
            plex_linked: false,
            id: "j".into(),
            name: "Local".into(),
            server_type: ServerType::Jellyfin,
            base_url: "http://localhost".into(),
            alternate_urls: vec![],
            access_token: "test".into(),
            user_id: None,
            machine_id: "j".into(),
            is_owned: true,
            is_online: true,
            profile_id: "default".into(),
        },
        libraries: vec![],
        hubs: vec![],
        error: Some("legacy".into()),
    };
    c.execute(
        "INSERT INTO home_cache VALUES('j',?1)",
        [serde_json::to_string(&snapshot).unwrap()],
    )
    .unwrap();
    drop(c);
    let e = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    assert_eq!(e.list_servers().unwrap()[0].id, "j");
    let migrated = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        migrated
            .query_row("SELECT count(*) FROM home_cache", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    snapshot.error = None;
    e.storage.save_home(&snapshot).unwrap();
    assert_eq!(
        migrated
            .query_row(
                "SELECT profile_id FROM home_cache WHERE server_id='j'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "default"
    );
    assert!(e.storage.cached_home("j").unwrap().unwrap().error.is_none());
    let second = e.create_profile("Other".into(), None, None, None).unwrap();
    let mut server = e.list_servers().unwrap()[0].clone();
    server.profile_id = second.id.clone();
    server.access_token = "other".into();
    e.storage.upsert_server(&server).unwrap();
    assert_eq!(e.list_servers().unwrap()[0].access_token, "test");
    e.switch_profile(second.id, None).unwrap();
    assert_eq!(e.list_servers().unwrap()[0].access_token, "other");
    assert!(e.storage.cached_home("j").unwrap().is_none());
}

#[tokio::test]
async fn managed_profile_creation_sets_plex_pin_before_granting_library_access() {
    for fail_step in [None, Some(1), Some(2)] {
        managed_profile_fixture(fail_step).await;
    }
}
async fn managed_profile_fixture(fail_step: Option<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = ServerConnection {
        plex_linked: false,
        id: "server".into(),
        name: "Server".into(),
        server_type: ServerType::Plex,
        base_url: base.clone(),
        alternate_urls: vec![],
        access_token: "owner-account".into(),
        user_id: None,
        machine_id: "machine".into(),
        is_owned: true,
        is_online: true,
        profile_id: "owner".into(),
    };
    let mut count = 0;
    let expected = fail_step.unwrap_or(2) + 1;
    let serve = async {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                let size = socket.read(&mut buffer).await.unwrap();
                assert!(size > 0);
                bytes.extend_from_slice(&buffer[..size]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]);
                    let length = head
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let request = String::from_utf8_lossy(&bytes);
            assert!(
                request
                    .to_lowercase()
                    .contains("x-plex-token: owner-account")
            );
            let path = request.split_whitespace().nth(1).unwrap().to_string();
            let body = request.split_once("\r\n\r\n").unwrap().1;
            let step = count;
            assert!(
                step < expected,
                "Unexpected managed user request after step {step}: {path}"
            );
            match step {
                0 => assert!(path.starts_with("/api/v2/home/users?title=New")),
                1 => {
                    assert_eq!(path, "/api/v2/home/users/restricted/3");
                    assert_eq!(body, "pin=5678");
                }
                _ => {
                    assert_eq!(path, "/api/v2/shared_servers");
                    let json: Value = serde_json::from_str(body).unwrap();
                    assert_eq!(json["librarySectionIds"], json!([1, 2]));
                    assert_eq!(json["invitedId"], 3);
                }
            }
            count += 1;
            let response = if step == 0 { r#"{"id":3}"# } else { "{}" };
            let status = if Some(step) == fail_step {
                "400 Bad Request"
            } else {
                "200 OK"
            };
            socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).as_bytes()).await.unwrap();
        }
    };
    let client = PlexClient::with_account_base(base);
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        // Keep listening even after a rejection until the client actually returns.
        tokio::select! {
            biased;
            () = serve => unreachable!(),
            result = client.create_managed_user(&server, "New", &[1, 2], Some("5678")) => result,
        }
    })
    .await
    .unwrap_or_else(|_| {
        if count > fail_step.unwrap_or(2) {
            panic!("Managed user client did not finish after {count} requests");
        }
        panic!(
            "Missing managed user {} request",
            ["create", "PIN", "share"][count]
        )
    });
    if let Some(step) = fail_step {
        let Err(crate::error::CinlumError::ManagedUserCreated { user_id, recovery }) = result
        else {
            panic!("Expected a partially created profile at step {step}");
        };
        assert_eq!(user_id, "3");
        assert_eq!(
            recovery,
            match step {
                1 => "Set the PIN on this profile before granting library access.",
                2 => "Open Manage Libraries on this profile to retry sharing.",
                _ => unreachable!(),
            }
        );
    } else {
        assert_eq!(result.unwrap(), "3");
    }
    assert_eq!(count, expected);
}

fn discover_movie(id: &str) -> CatalogItem {
    serde_json::from_value(json!({
        "id":id, "source":"PlexDiscover", "media_type":"Movie", "title":"Film",
        "external_ids":{}, "in_watchlist":false, "matched_local_items":[]
    }))
    .unwrap()
}

#[test]
fn legacy_imdb_guid_resolves_only_the_matching_discover_movie() {
    use crate::clients::plex::item_actions::matches_watchlist_target;
    let item: MediaItem = serde_json::from_value(json!({
        "id":"42","server_id":"plex","server_name":"Plex","server_type":"Plex",
        "media_type":"Movie","title":"Film","duration_ms":0,"view_offset_ms":0,
        "is_watched":false,"is_favorite":false,"genres":[],"alternate_copies":[],
        "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
        "external_ids":{"plex_guid":"com.plexapp.agents.imdb://tt42?lang=de"}
    }))
    .unwrap();
    let mut target = discover_movie("current");
    assert!(!matches_watchlist_target(&item, &target));
    target.external_ids.imdb = Some("tt42".into());
    assert!(matches_watchlist_target(&item, &target));
    target.external_ids.imdb = Some("tt43".into());
    assert!(!matches_watchlist_target(&item, &target));
}

#[tokio::test]
async fn local_watchlist_actions_use_the_selected_member_and_profile_actions_keep_the_first() {
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path(), &fixture.base);
    let profile = engine.active_profile().unwrap().id;
    for (account, member, pin) in [
        ("owner", "child-uuid", Some("1234")),
        ("second", "second-uuid", None),
    ] {
        let link = engine
            .prepare_plex_link(profile.clone(), account.into())
            .await
            .unwrap();
        engine
            .select_plex_member(link, member.into(), pin.map(String::from))
            .await
            .unwrap();
    }
    let servers = engine.list_servers().unwrap();
    assert_eq!(servers.len(), 2);
    let primary = engine.plex_session(&servers[0]).unwrap().unwrap();
    let selected = engine.plex_session(&servers[1]).unwrap().unwrap();
    assert_ne!(primary, selected);
    let association = engine
        .plex_watchlist_association(&servers[1], "42")
        .unwrap();
    let first = engine
        .plex_watchlist_association(&servers[0], "42")
        .unwrap();
    assert_eq!(
        engine.explore_member(&profile).unwrap().as_deref(),
        Some(first.member())
    );
    assert_ne!(association.member(), first.member());
    fixture.requests.lock().unwrap().clear();
    let saved = engine
        .watchlist_for_association(&association)
        .await
        .unwrap();
    assert_eq!(
        saved
            .iter()
            .any(|item| item.media_type == MediaType::Movie && item.id == "current"),
        selected == "second"
    );
    assert_eq!(
        *fixture.requests.lock().unwrap(),
        [(
            "/library/sections/watchlist/all?X-Plex-Container-Start=0&X-Plex-Container-Size=100"
                .into(),
            selected.clone()
        )]
    );
    fixture.requests.lock().unwrap().clear();
    for add in [true, false] {
        engine
            .toggle_resolved_watchlist(
                profile.clone(),
                &discover_movie("current"),
                add,
                Some(&association),
                association.member(),
            )
            .await
            .unwrap();
    }
    engine
        .toggle_watchlist_for_profile(profile.clone(), "global".into(), true)
        .await
        .unwrap();
    let saved_in = |feed: &ExploreResult| {
        assert!(feed.failed_row_ids.is_empty());
        feed.rows.iter().any(|row| {
            row.id == "plex-watchlist" && row.items.iter().any(|item| item.id == "current")
        })
    };
    let (a, before) = engine.explore_with_member(&profile).await.unwrap();
    assert_eq!(a.as_deref(), Some(first.member()));
    assert_eq!(saved_in(&before), primary == "second");
    engine.remove_server(servers[0].id.clone()).unwrap();
    let (b, after) = engine.explore_with_member(&profile).await.unwrap();
    assert_eq!(b.as_deref(), Some(association.member()));
    assert_eq!(saved_in(&after), selected == "second");
    assert_ne!(saved_in(&before), saved_in(&after));
    assert_eq!(
        engine
            .plex_watchlist_association(&servers[1], "42")
            .unwrap(),
        association
    );
    assert!(
        engine
            .toggle_resolved_watchlist(
                profile.clone(),
                &discover_movie("current"),
                true,
                None,
                first.member()
            )
            .await
            .is_err()
    );
    engine.remove_server(servers[1].id.clone()).unwrap();
    assert!(
        engine
            .toggle_resolved_watchlist(
                profile,
                &discover_movie("current"),
                true,
                Some(&association),
                association.member()
            )
            .await
            .is_err()
    );
    let writes: Vec<_> = fixture
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path.starts_with("/actions/"))
        .cloned()
        .collect();
    assert_eq!(
        writes,
        [
            (
                "/actions/addToWatchlist?ratingKey=current".into(),
                selected.clone()
            ),
            (
                "/actions/removeFromWatchlist?ratingKey=current".into(),
                selected
            ),
            ("/actions/addToWatchlist?ratingKey=global".into(), primary),
        ]
    );
}

#[tokio::test]
async fn fresh_watchlist_lookup_requires_matching_external_ids_without_a_discover_guid() {
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path(), &fixture.base);
    let profile = engine.active_profile().unwrap().id;
    let link = engine
        .prepare_plex_link(profile.clone(), "owner".into())
        .await
        .unwrap();
    engine
        .select_plex_member(link, "owner-uuid".into(), Some("4321".into()))
        .await
        .unwrap();
    let server = engine.list_servers().unwrap().remove(0);
    for id in ["43", "44"] {
        let attempt = engine
            .storage
            .begin_plex_match(&MetadataScope::for_server(&server), id, Some("confirmed"))
            .unwrap();
        engine.storage.finish_plex_match(attempt, true).unwrap();
        let association = engine.plex_watchlist_association(&server, id).unwrap();
        assert!(matches!(
            association.revision,
            Some((
                _,
                crate::clients::plex::item_actions::CatalogCheck::FreshLookup
            ))
        ));
        for (imdb, tmdb, allowed) in [
            (None, None, false),
            (Some("tt999"), None, false),
            (Some("tt100"), Some("456"), false),
            (Some("tt100"), Some("123"), true),
        ] {
            let mut target = discover_movie("retained");
            target.external_ids.imdb = imdb.map(str::to_owned);
            target.external_ids.tmdb = tmdb.map(str::to_owned);
            fixture.requests.lock().unwrap().clear();
            for add in [true, false] {
                let result = engine
                    .toggle_resolved_watchlist(
                        profile.clone(),
                        &target,
                        add,
                        Some(&association),
                        association.member(),
                    )
                    .await;
                assert_eq!(result.is_ok(), allowed, "{id} {imdb:?} {tmdb:?}");
            }
            let requests = fixture.requests.lock().unwrap();
            assert_eq!(
                requests
                    .iter()
                    .filter(|(path, _)| path.starts_with("/library/metadata/"))
                    .count(),
                2
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|(path, _)| path.starts_with("/actions/"))
                    .count(),
                if allowed { 2 } else { 0 }
            );
        }
    }
}

#[tokio::test]
async fn watchlist_submission_excludes_rematches_until_reply_or_cancellation() {
    use crate::clients::plex::{
        item_actions::{Action, Outcome},
        read_fixture_headers,
    };
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let writer = engine(data.path(), &fixture.base);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reader = engine(
        data.path(),
        &format!("http://{}", listener.local_addr().unwrap()),
    );
    let profile = writer.active_profile().unwrap().id;
    let link = writer
        .prepare_plex_link(profile.clone(), "owner".into())
        .await
        .unwrap();
    writer
        .select_plex_member(link, "owner-uuid".into(), Some("4321".into()))
        .await
        .unwrap();
    let server = writer.list_servers().unwrap().remove(0);
    let target = discover_movie("current");
    // The fixture only speaks HTTP. Write through a manual connection to
    // the same machine and read through the linked member.
    let mut manual = server.clone();
    manual.id = "manual-writer".into();
    manual.plex_linked = false;
    writer.add_manual_server(manual.clone()).unwrap();
    let rematch = |id: &str| {
        writer.plex_item_action(
            (&manual).into(),
            id.to_owned(),
            Action::Match {
                guid: "plex://movie/current".into(),
                name: "Film".into(),
            },
        )
    };

    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        for cancel in [false, true] {
            let association = reader.plex_watchlist_association(&server, "42").unwrap();
            let mut edit = Box::pin(reader.toggle_resolved_watchlist(
                profile.clone(),
                &target,
                true,
                Some(&association),
                association.member(),
            ));
            let receive = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("PUT /actions/addToWatchlist?ratingKey=current "));
                socket
            };
            let mut socket = tokio::select! {
                _ = &mut edit => panic!("Watchlist request finished before its reply"),
                socket = receive => socket,
            };
            assert!(matches!(
                rematch("42").await,
                Err(CinlumError::InvalidInput { .. })
            ));
            assert!(matches!(
                writer
                    .plex_item_action((&server).into(), "42".into(), Action::Unmatch)
                    .await,
                Err(CinlumError::InvalidInput { .. })
            ));
            assert_eq!(
                reader.plex_watchlist_association(&server, "42").unwrap(),
                association
            );
            assert!(matches!(rematch("43").await, Ok(Outcome::Updated)));
            if cancel {
                drop(edit);
            } else {
                socket
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                edit.await.unwrap();
            }
            assert!(matches!(rematch("42").await, Ok(Outcome::Updated)));
        }
    })
    .await
    .expect("held Watchlist request did not complete");
}

#[tokio::test]
async fn retained_watchlist_action_rechecks_plex_after_a_delayed_match() {
    use crate::clients::plex::item_actions::Action;
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let engine = engine(data.path(), &fixture.base);
    let profile = engine.active_profile().unwrap().id;
    let link = engine
        .prepare_plex_link(profile.clone(), "owner".into())
        .await
        .unwrap();
    engine
        .select_plex_member(link, "owner-uuid".into(), Some("4321".into()))
        .await
        .unwrap();
    let server = engine.list_servers().unwrap().remove(0);
    // The fixture only speaks HTTP. Write through a manual connection to
    // the same machine and read through the linked member.
    let mut manual = server.clone();
    manual.id = "manual-writer".into();
    manual.plex_linked = false;
    engine.add_manual_server(manual.clone()).unwrap();
    // The fixture always reports "current". After an uncertain request,
    // only a retry targeting that same title may change the Watchlist.
    engine
        .storage
        .begin_plex_match(&MetadataScope::for_server(&server), "42", Some("uncertain"))
        .unwrap();
    for id in ["retry", "current"] {
        engine
            .plex_item_action(
                (&manual).into(),
                "42".into(),
                Action::Match {
                    guid: format!("plex://movie/{id}"),
                    name: "Film".into(),
                },
            )
            .await
            .unwrap();
        let association = engine.plex_watchlist_association(&server, "42").unwrap();
        fixture.requests.lock().unwrap().clear();
        for add in [true, false] {
            let result = engine
                .toggle_resolved_watchlist(
                    profile.clone(),
                    &discover_movie(id),
                    add,
                    Some(&association),
                    association.member(),
                )
                .await;
            assert_eq!(result.is_ok(), id == "current");
        }
        let requests = fixture.requests.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|(path, token)| path.starts_with("/library/metadata/42?")
                    && token == "owner-server")
                .count(),
            2
        );
        let writes: Vec<_> = requests
            .iter()
            .filter(|(path, _)| path.starts_with("/actions/"))
            .collect();
        assert_eq!(writes.len(), if id == "current" { 2 } else { 0 });
        assert!(writes.iter().all(|(_, token)| token == "owner"));
    }
}

#[tokio::test]
async fn linking_accounts_preserves_other_sources_and_remembers_each_member() {
    let fixture = fixture().await;
    let data = tempfile::tempdir().unwrap();
    let e = engine(data.path(), &fixture.base);
    let local = e.active_profile().unwrap().id;
    e.add_manual_server(ServerConnection {
        plex_linked: false,
        id: "jf-local".into(),
        name: "Movies".into(),
        server_type: ServerType::Jellyfin,
        base_url: fixture.base.clone(),
        alternate_urls: vec![],
        access_token: "local".into(),
        user_id: Some("local".into()),
        machine_id: "local".into(),
        is_owned: true,
        is_online: true,
        profile_id: local.clone(),
    })
    .unwrap();
    let first = e
        .prepare_plex_link(local.clone(), "owner".into())
        .await
        .unwrap();
    assert!(
        e.select_plex_member(first.clone(), "child-uuid".into(), Some("0000".into()))
            .await
            .is_err()
    );
    assert_eq!(e.list_servers().unwrap().len(), 1);
    assert!(e.linked_plex_accounts().unwrap().is_empty());
    e.select_plex_member(first, "child-uuid".into(), Some("1234".into()))
        .await
        .unwrap();
    let second = e
        .prepare_plex_link(local.clone(), "second".into())
        .await
        .unwrap();
    e.select_plex_member(second, "second-uuid".into(), None)
        .await
        .unwrap();
    let stale = e
        .prepare_plex_link(local.clone(), "second".into())
        .await
        .unwrap();
    drop(e);
    let e = engine(data.path(), &fixture.base);
    assert_eq!(e.list_profiles().unwrap().len(), 1);
    assert!(
        e.select_plex_member(stale, "second-uuid".into(), None)
            .await
            .is_err()
    );
    assert_eq!(e.active_profile().unwrap().id, local);
    assert_eq!(e.list_servers().unwrap().len(), 3);
    let accounts = e.linked_plex_accounts().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].member_name, "Kids");
    let child_id = accounts[0].server_ids[0].clone();
    let second_id = accounts[1].server_ids[0].clone();
    assert_ne!(child_id, second_id);
    assert!(e.admin_server(&child_id).await.is_err());
    assert!(
        e.admin_server(&second_id).await.is_err(),
        "Shared Plex server"
    );
    assert!(e.admin_server("jf-local").await.is_err());
    for (id, token) in [(&child_id, "child"), (&second_id, "second")] {
        let server = e.storage.get_server(id).unwrap();
        assert_eq!(e.plex_session(&server).unwrap().as_deref(), Some(token));
        assert_eq!(server.access_token, format!("{token}-server"));
        e.get_server_home(id.clone()).await.unwrap();
    }
    let link = e.edit_plex_link(accounts[0].id.clone()).await.unwrap();
    assert!(
        e.select_plex_member(link.clone(), "owner-uuid".into(), None)
            .await
            .is_err()
    );
    assert_eq!(e.get_cached_home().unwrap().len(), 2);
    e.select_plex_member(link, "owner-uuid".into(), Some("4321".into()))
        .await
        .unwrap();
    assert!(e.storage.get_server(&child_id).is_err());
    assert_eq!(e.get_cached_home().unwrap()[0].server.id, second_id);
    assert_eq!(e.list_servers().unwrap().len(), 3);
    e.remove_server(second_id).unwrap();
    assert_eq!(e.linked_plex_accounts().unwrap().len(), 1);
    assert!(e.storage.get_server("jf-local").is_ok());
}

#[test]
fn rejected_subtitle_opacity_preserves_saved_profile_settings() {
    let data = tempfile::tempdir().unwrap();
    let engine = CinlumEngine::new(data.path().to_string_lossy().into()).unwrap();
    let mut settings = AppSettings {
        accent_hex: "#102030".into(),
        subtitle_bg_opacity: 0.76,
        ..Default::default()
    };
    engine.save_settings(settings.clone()).unwrap();
    settings.accent_hex = "#908070".into();
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        settings.subtitle_bg_opacity = invalid;
        assert!(matches!(
            engine.save_settings(settings.clone()),
            Err(CinlumError::InvalidInput { .. })
        ));
        let stored = engine.get_settings().unwrap();
        assert_eq!(stored.accent_hex, "#102030");
        assert_eq!(stored.subtitle_bg_opacity, 0.76);
    }
}
