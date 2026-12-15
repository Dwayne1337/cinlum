use cinlum_core::{
    LibraryQuery, ServerConnection, ServerType,
    clients::{jellyfin::JellyfinClient, plex::PlexClient},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

fn query() -> LibraryQuery {
    LibraryQuery {
        server_id: "test".into(),
        library_id: "1".into(),
        sort_by: "addedAt".into(),
        sort_descending: true,
        unwatched_only: true,
        favorites_only: false,
        genre: None,
        year: None,
        letter: None,
        folder_mode: false,
        folder_id: None,
        offset: 0,
        limit: 120,
    }
}

fn server(base_url: String, server_type: ServerType) -> ServerConnection {
    ServerConnection {
        plex_linked: false,
        id: "test".into(),
        name: "Test".into(),
        server_type,
        base_url,
        alternate_urls: vec![],
        access_token: "test".into(),
        user_id: Some("user".into()),
        machine_id: "test".into(),
        is_owned: true,
        is_online: true,
        profile_id: "test".into(),
    }
}

async fn request_target(socket: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
    let mut request = [0; 8192];
    let mut used = 0;
    while !request[..used].windows(4).any(|w| w == b"\r\n\r\n") {
        assert!(used < request.len(), "fixture request headers too large");
        let n = socket.read(&mut request[used..]).await.unwrap();
        assert_ne!(n, 0, "incomplete fixture request");
        used += n;
    }
    String::from_utf8_lossy(&request[..used])
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn fixture_waits_for_fragmented_request_headers() {
    let (mut client, mut server) = tokio::io::duplex(16);
    let (target, _) = tokio::join!(request_target(&mut server), async {
        client.write_all(b"GET /items?").await.unwrap();
        client
            .write_all(b"StartIndex=120 HTTP/1.1\r\nHost: fixture\r\n\r\n")
            .await
            .unwrap();
    });
    assert_eq!(target, "/items?StartIndex=120");
}

async fn fixture(plex: bool) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut paths = Vec::new();
        if plex {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert_eq!(request_target(&mut socket).await, "/identity");
            let body = r#"{"MediaContainer":{"machineIdentifier":"test"}}"#;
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
        for offset in [0, 120] {
            let (mut socket, _) = listener.accept().await.unwrap();
            paths.push(request_target(&mut socket).await);
            let items: Vec<_> = (offset..offset + 120).map(|id| if plex {
                let mut row = serde_json::json!({"ratingKey":id.to_string(),"title":format!("The Movie {id}"),"titleSort":format!("Movie {id}"),"type":"movie"});
                if paths.last().unwrap().contains("includeGuids=1") {
                    row["Guid"] = serde_json::json!([{"id":"tmdb://042"}]);
                }
                row
            } else {
                serde_json::json!({"Id":id.to_string(),"Name":format!("The Movie {id}"),"SortName":format!("Movie {id}"),"Type":"Movie"})
            }).collect();
            let body = if plex {
                serde_json::json!({"MediaContainer":{"size":120,"totalSize":345,"Metadata":items}})
            } else {
                let count = if paths.last().unwrap().contains("IncludeItemTypes=BoxSet") {
                    items.len()
                } else {
                    345
                };
                serde_json::json!({"TotalRecordCount":count,"Items":items})
            }
            .to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        }
        paths
    });
    (base, task)
}

#[tokio::test]
async fn plex_preserves_filtered_total_and_pages_without_repeating_items() {
    let (base, task) = fixture(true).await;
    let server = server(base, ServerType::Plex);
    let client = PlexClient::new("test".into());
    let mut query = query();
    let first = client.get_library_page(&server, &query).await.unwrap();
    query.offset = 120;
    let second = client.get_library_page(&server, &query).await.unwrap();
    assert_eq!(first.total_count, Some(345));
    assert_eq!(second.total_count, Some(345));
    assert_eq!(first.items.len(), 120);
    assert_eq!(first.items[0].external_ids.tmdb.as_deref(), Some("42"));
    assert_eq!(second.items[0].external_ids.tmdb.as_deref(), Some("42"));
    assert_eq!(first.items[0].sort_title.as_deref(), Some("Movie 0"));
    // Older disk snapshots without the new ordering key remain readable.
    let mut legacy = serde_json::to_value(&first.items[0]).unwrap();
    legacy.as_object_mut().unwrap().remove("sort_title");
    assert!(
        serde_json::from_value::<cinlum_core::MediaItem>(legacy)
            .unwrap()
            .sort_title
            .is_none()
    );
    assert_eq!(second.items.first().unwrap().id, "120");
    let paths = task.await.unwrap();
    assert!(paths[1].contains("X-Plex-Container-Start=120"));
    for path in paths {
        assert!(path.contains("sort=addedAt:desc"), "{path}");
        assert!(path.contains("unwatched=1"), "{path}");
    }
}

#[tokio::test]
async fn jellyfin_preserves_filtered_total_and_pages_without_repeating_items() {
    let (base, task) = fixture(false).await;
    let server = server(base, ServerType::Jellyfin);
    let client = JellyfinClient::new("test".into());
    let mut query = query();
    let first = client.get_library_page(&server, &query).await.unwrap();
    query.offset = 120;
    let second = client.get_library_page(&server, &query).await.unwrap();
    assert_eq!(first.total_count, Some(345));
    assert_eq!(second.total_count, Some(345));
    assert_eq!(first.items.len(), 120);
    assert_eq!(first.items[0].sort_title.as_deref(), Some("Movie 0"));
    // Older disk snapshots without the new ordering key remain readable.
    let mut legacy = serde_json::to_value(&first.items[0]).unwrap();
    legacy.as_object_mut().unwrap().remove("sort_title");
    assert!(
        serde_json::from_value::<cinlum_core::MediaItem>(legacy)
            .unwrap()
            .sort_title
            .is_none()
    );
    assert_eq!(second.items.first().unwrap().id, "120");
    let paths = task.await.unwrap();
    assert!(paths[1].contains("StartIndex=120"));
    for path in paths {
        assert!(path.contains("SortBy=DateCreated"), "{path}");
        assert!(path.contains("SortOrder=Descending"), "{path}");
        assert!(path.contains("IsPlayed=false"), "{path}");
    }
}

#[tokio::test]
async fn complete_library_fetches_every_capped_page_and_preserves_filters() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut task = tokio::spawn(async move {
        let mut paths = Vec::new();
        for _ in 0..5 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let path = request_target(&mut socket).await;
            let start: usize = url::Url::parse(&format!("http://localhost{path}"))
                .unwrap()
                .query_pairs()
                .find(|(key, _)| key == "StartIndex")
                .unwrap()
                .1
                .parse()
                .unwrap();
            let limit = if path.contains("Limit=2&") { 2 } else { 120 };
            paths.push(path);
            let items: Vec<_> = (start..(start + limit).min(345))
                .map(|id| {
                    serde_json::json!({
                        "Id": id.to_string(), "Name": format!("D title {id}"), "Type": "Movie",
                    })
                })
                .collect();
            let body = serde_json::json!({"TotalRecordCount": 345, "Items": items}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        }
        paths
    });
    let directory = tempfile::tempdir().unwrap();
    let engine = cinlum_core::CinlumEngine::new(directory.path().to_string_lossy().into()).unwrap();
    let mut connection = server(base, ServerType::Jellyfin);
    connection.profile_id = engine.active_profile().unwrap().id;
    engine.add_manual_server(connection).unwrap();
    let mut query = query();
    query.letter = Some("D".into());
    let snapshot = engine.get_complete_library(query).await.unwrap();
    assert_eq!(snapshot.items.len(), 345);
    assert_eq!(snapshot.total_count, Some(345));
    assert_eq!(snapshot.items.last().unwrap().id, "344");
    let paths = tokio::time::timeout(std::time::Duration::from_secs(3), &mut task)
        .await
        .unwrap_or_else(|_| {
            task.abort();
            panic!("Expected three library pages and two boundary probes");
        })
        .unwrap();
    assert_eq!(paths.len(), 5);
    for offset in [0, 120, 240] {
        assert!(
            paths
                .iter()
                .any(|path| path.contains(&format!("StartIndex={offset}")))
        );
    }
    for offset in [119, 239] {
        assert!(
            paths
                .iter()
                .any(|path| path.contains(&format!("StartIndex={offset}&Limit=2&")))
        );
    }
    for path in &paths {
        assert!(
            path.contains("Limit=2000&") || path.contains("Limit=2&"),
            "{path}"
        );
        assert!(path.contains("NameStartsWith=D"), "{path}");
        assert!(path.contains("IsPlayed=false"), "{path}");
        assert!(path.contains("SortBy=DateCreated"), "{path}");
        assert!(path.contains("SortOrder=Descending"), "{path}");
    }
}

#[tokio::test]
async fn plex_folder_navigation_uses_the_parent_token_and_serving_artwork_route() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = format!("http://{}", listener.local_addr().unwrap());
    let mut connection = server("http://127.0.0.1:1".into(), ServerType::Plex);
    connection.alternate_urls = vec![route.clone()];
    let task = tokio::spawn(async move {
        let mut paths = Vec::new();
        for body in [
            r#"{"MediaContainer":{"machineIdentifier":"test"}}"#,
            r#"{"MediaContainer":{"Directory":[{"key":"/library/sections/1/folder?parent=A%2BB","ratingKey":"99","title":"Subfolder"}]}}"#,
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"7","type":"movie","thumb":"/poster"}]}}"#,
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            paths.push(request_target(&mut socket).await);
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
        paths
    });
    let client = PlexClient::new("fixture".into());
    let mut q = query();
    q.folder_mode = true;
    let root = client.get_library_page(&connection, &q).await.unwrap();
    let folder = &root.items[0];
    assert_eq!(folder.media_type, cinlum_core::MediaType::Folder);
    assert_eq!(folder.id, "/library/sections/1/folder?parent=A%2BB");
    q.folder_id = Some(folder.id.clone());
    let page = client.get_library_page(&connection, &q).await.unwrap();
    assert_eq!(page.items[0].id, "7");
    assert!(
        page.items[0]
            .thumb_url
            .as_ref()
            .unwrap()
            .starts_with(&format!("{route}/photo/"))
    );
    let paths = task.await.unwrap();
    assert_eq!(paths[0], "/identity");
    assert!(!paths[1].contains("parent="));
    assert!(paths[2].starts_with("/library/sections/1/folder?"));
    assert!(paths[2].contains("parent=A%2BB"));
    assert!(paths[2].contains("sort=addedAt:desc"));
    assert!(paths[2].contains("unwatched=1"));
}

#[tokio::test]
async fn folders_keep_sort_and_unwatched_and_collections_exclude_movies() {
    let (base, task) = fixture(true).await;
    let connection = server(base, ServerType::Plex);
    let client = PlexClient::new("fixture".into());
    let mut q = query();
    q.folder_mode = true;
    for parent in [None, Some("A+B".into())] {
        q.folder_id = parent;
        client.get_library_page(&connection, &q).await.unwrap();
    }
    let paths = task.await.unwrap();
    assert!(paths.iter().all(|p| p.contains("/folder?")
        && p.contains("sort=addedAt:desc")
        && p.contains("unwatched=1")));
    assert!(paths[1].contains("parent=A%2BB"));
    let (base, mut task) = fixture(false).await;
    let client = JellyfinClient::new("fixture".into());
    for kind in [ServerType::Jellyfin, ServerType::Emby] {
        assert!(
            client
                .get_collections(&server(base.clone(), kind), "1")
                .await
                .unwrap()
                .is_empty()
        );
    }
    let paths = tokio::time::timeout(std::time::Duration::from_secs(3), &mut task)
        .await
        .unwrap_or_else(|_| {
            task.abort();
            panic!("Missing Jellyfin or Emby collection request (expected two BoxSet requests)");
        })
        .unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|p| p.contains("IncludeItemTypes=BoxSet")));
}
