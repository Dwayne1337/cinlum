//! Opt-in smoke test for two disposable servers, each with a populated Movies library.
//! CINLUM_{JELLYFIN,EMBY}_{URL,USER,PASSWORD} must refer to test accounts only.
use cinlum_core::{CinlumEngine, LibraryQuery, MediaType, ServerType, TranscodeQuality};

#[tokio::test]
#[ignore = "requires disposable Jellyfin and Emby servers"]
async fn mixed_home_survives_restart_and_disconnect() {
    let data = tempfile::tempdir().unwrap();
    let open = || CinlumEngine::new(data.path().to_str().unwrap().into()).unwrap();
    let engine = open();
    let mut movies = Vec::new();
    for (name, kind) in [
        ("JELLYFIN", ServerType::Jellyfin),
        ("EMBY", ServerType::Emby),
    ] {
        let var = |key| std::env::var(format!("CINLUM_{name}_{key}")).unwrap();
        let server = engine
            .connect_jellyfin_or_emby(var("URL"), var("USER"), var("PASSWORD"), kind)
            .await
            .unwrap();
        let home = engine.get_server_home(server.id).await.unwrap();
        assert!(home.error.is_none(), "{name}: {:?}", home.error);
        let library = home
            .libraries
            .iter()
            .find(|l| l.title == "Movies")
            .expect("Movies fixture library");
        movies.push(format!("recent_library:{}:{}", home.server.id, library.id));
        let page = engine
            .get_library_page(LibraryQuery {
                server_id: home.server.id,
                library_id: library.id.clone(),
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
                limit: 50,
            })
            .await
            .unwrap();
        assert!(!page.items.is_empty());
        assert!(
            page.items.iter().all(|i| i.media_type == MediaType::Movie),
            "{name} returned a non-movie in its Movies grid"
        );
    }
    drop(engine);
    let engine = open();
    assert_eq!(engine.get_cached_home().unwrap().len(), 2);
    let rows = engine.get_discover_hubs().await.unwrap();
    let rows: Vec<_> = rows
        .iter()
        .filter(|h| movies.contains(&h.hub_key))
        .collect();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].id, rows[1].id);
    for row in &rows {
        let item = &row.items[0];
        assert!(
            row.title
                .contains(&format!("{} — Movies", item.server_name))
        );
        assert_eq!(row.server_id.as_ref(), Some(&item.server_id));
        let detail = engine
            .get_media_detail(item.server_id.clone(), item.id.clone())
            .await
            .unwrap();
        assert_eq!(detail.item.title, item.title);
        let session = engine
            .start_playback_session(
                item.server_id.clone(),
                item.id.clone(),
                None,
                TranscodeQuality::Original,
            )
            .await
            .unwrap();
        let mut response = reqwest::Client::builder()
            .referer(false)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > 10 {
                    return attempt.error("Too many playback redirects");
                }
                if attempt
                    .previous()
                    .first()
                    .is_some_and(|url| url.origin() == attempt.url().origin())
                {
                    attempt.follow()
                } else {
                    attempt.error("Playback redirected to another origin")
                }
            }))
            .build()
            .unwrap()
            .get(session.stream_url)
            .timeout(std::time::Duration::from_secs(8))
            .header("Range", "bytes=0-63")
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .unwrap();
        assert!(
            response.status().is_success(),
            "{}: {}",
            item.server_name,
            response.status()
        );
        assert!(
            response
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)
                .unwrap()
                .is_some_and(|chunk| !chunk.is_empty())
        );
    }
    engine
        .remove_server(rows[0].server_id.clone().unwrap())
        .unwrap();
    let remaining = open().get_cached_home().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(Some(&remaining[0].server.id), rows[1].server_id.as_ref());
}
