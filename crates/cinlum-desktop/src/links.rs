//! Desktop playback links use the same profile and player paths as clicks.
use cinlum_core::{
    CinlumEngine, DeepLinkAction, ExternalIds, LibraryKind, LibraryQuery, LiveTvChannel, MediaItem,
    MediaType, UserProfile,
};

#[derive(Default)]
pub struct PendingLink(Option<(String, DeepLinkAction)>);

impl PendingLink {
    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn select(&mut self, id: &str) {
        if self.0.as_ref().is_some_and(|(target, _)| target != id) {
            self.clear();
        }
    }

    pub fn unlocked(&mut self, active: Option<&UserProfile>) -> Option<DeepLinkAction> {
        let (target, action) = self.0.take()?;
        (active?.id == target).then_some(action)
    }

    pub fn route(
        &mut self,
        action: DeepLinkAction,
        active: Option<&UserProfile>,
        profiles: &[UserProfile],
    ) -> Result<Option<DeepLinkAction>, &'static str> {
        match &action {
            DeepLinkAction::TuneLiveChannel { start, .. } if start != "live" => {
                return Err("Desktop can only tune live channels from the current broadcast.");
            }
            DeepLinkAction::PlayByExternalId { mode, .. } if mode != "next" => {
                return Err("Desktop only supports the default playback mode for external IDs.");
            }
            _ => {}
        }
        let requested = match &action {
            DeepLinkAction::Open { profile }
            | DeepLinkAction::PlayItem { profile, .. }
            | DeepLinkAction::PlayByExternalId { profile, .. }
            | DeepLinkAction::TuneLiveChannel { profile, .. } => profile,
        };
        let Some(name) = requested else {
            self.clear();
            return Ok(Some(action));
        };
        let target = profiles
            .iter()
            .find(|p| p.id == *name)
            .or_else(|| profiles.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
            .ok_or("The requested Cinlum profile was not found.")?;
        if active.is_some_and(|p| p.id == target.id) {
            self.clear();
            return Ok(Some(action));
        }
        self.0 = Some((target.id.clone(), action));
        Ok(None)
    }
}

pub enum Target {
    Media(Box<MediaItem>),
    Channel(Box<LiveTvChannel>),
}

fn matches_ids(item: &MediaItem, kind: MediaType, ids: &ExternalIds) -> bool {
    if item.media_type != kind {
        return false;
    }
    let other = &item.external_ids;
    let mut matched = false;
    for (requested, actual) in [
        (&ids.imdb, &other.imdb),
        (&ids.tmdb, &other.tmdb),
        (&ids.tvdb, &other.tvdb),
        (&ids.plex_guid, &other.plex_guid),
    ] {
        if let (Some(a), Some(b)) = (requested, actual)
            && !a.trim().is_empty()
            && !b.trim().is_empty()
        {
            if a != b {
                return false;
            }
            matched = true;
        }
    }
    matched
}

fn matches_channel(row: &LiveTvChannel, channel: &str, server: Option<&str>) -> bool {
    server.is_none_or(|id| id == row.server_id)
        && (channel == row.id
            || channel == row.number
            || channel.eq_ignore_ascii_case(&row.call_sign))
}

fn resolve_channel(
    lineup: cinlum_core::LiveTvLineup,
    channel: &str,
    server: Option<&str>,
) -> anyhow::Result<LiveTvChannel> {
    let mut matches: Vec<_> = lineup
        .channels
        .into_iter()
        .filter(|row| matches_channel(row, channel, server))
        .collect();
    if matches.iter().any(|row| row.id == channel) {
        matches.retain(|row| row.id == channel);
    }
    let mut matches = matches.into_iter();
    if let Some(mut selected) = matches.next() {
        for other in matches {
            anyhow::ensure!(
                other.server_id == selected.server_id && other.id == selected.id,
                "This channel is ambiguous. Specify a server and an exact channel ID."
            );
            // Tuner preference only breaks ties for one channel identity.
            if selected.dvr_key.is_none() && other.dvr_key.is_some() {
                selected = other;
            }
        }
        return Ok(selected);
    }
    if lineup
        .failed_server_ids
        .iter()
        .any(|id| server.is_none_or(|s| s == id))
    {
        anyhow::bail!(
            "The channel lookup was incomplete. A server could not be checked. Try again."
        );
    }
    anyhow::bail!("This channel is unavailable on the requested server.")
}

fn metadata_query(server_id: String, library_id: String) -> LibraryQuery {
    LibraryQuery {
        server_id,
        library_id,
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

#[derive(Default)]
struct LibraryLookup {
    incomplete: bool,
}

impl LibraryLookup {
    fn check(
        &mut self,
        page: Result<cinlum_core::LibraryPage, impl std::fmt::Display>,
        verified: impl Fn(&MediaItem) -> bool,
    ) -> Option<MediaItem> {
        match page {
            Ok(page) => page.items.into_iter().find(verified),
            Err(_) => {
                self.incomplete = true;
                None
            }
        }
    }

    fn missing(self) -> anyhow::Error {
        if self.incomplete {
            anyhow::anyhow!(
                "The title lookup was incomplete. Some libraries could not be checked. Try again."
            )
        } else {
            anyhow::anyhow!("No title with the requested external ID was found in your libraries.")
        }
    }
}

pub async fn resolve(engine: &CinlumEngine, action: DeepLinkAction) -> anyhow::Result<Target> {
    match action {
        DeepLinkAction::TuneLiveChannel {
            channel,
            server_id,
            start,
            ..
        } => {
            anyhow::ensure!(
                start == "live",
                "Desktop can only tune live channels from the current broadcast."
            );
            let lineup = engine.get_live_tv_lineup().await?;
            resolve_channel(lineup, &channel, server_id.as_deref())
                .map(|channel| Target::Channel(Box::new(channel)))
        }
        DeepLinkAction::PlayByExternalId {
            media_type,
            tmdb,
            tvdb,
            imdb,
            plex,
            mode,
            ..
        } => {
            anyhow::ensure!(
                mode == "next",
                "Desktop only supports the default playback mode for external IDs."
            );
            let show = media_type == MediaType::Show;
            let plex_guid = plex.map(|key| {
                if key.starts_with("plex://") {
                    key
                } else {
                    format!("plex://{}/{key}", if show { "show" } else { "movie" })
                }
            });
            let ids = ExternalIds {
                tmdb,
                tvdb,
                imdb,
                plex_guid,
            };
            let query = ids
                .imdb
                .as_ref()
                .or(ids.tmdb.as_ref())
                .or(ids.tvdb.as_ref())
                .or(ids.plex_guid.as_ref())
                .ok_or_else(|| anyhow::anyhow!("This link has no media identifier."))?;
            let verified = |item: &MediaItem| matches_ids(item, media_type, &ids);
            // Search is a fast path. Only discovery and metadata coverage
            // determine whether the fallback can rule out a match.
            if let Ok(rows) = engine.search_all_servers(query.clone()).await
                && let Some(item) = rows.movies.into_iter().chain(rows.shows).find(verified)
            {
                return Ok(Target::Media(Box::new(item)));
            }
            let kind = if show {
                LibraryKind::Shows
            } else {
                LibraryKind::Movies
            };
            let (sections, complete) = engine.get_libraries_with_completion().await?;
            let mut lookup = LibraryLookup {
                incomplete: !complete,
            };
            for section in sections {
                if section.kind != kind && section.kind != LibraryKind::Mixed {
                    continue;
                }
                if section.id.trim().is_empty() {
                    lookup.incomplete = true;
                    continue;
                }
                let query = metadata_query(section.server_id, section.id);
                if let Some(item) = lookup.check(engine.get_complete_library(query).await, verified)
                {
                    return Ok(Target::Media(Box::new(item)));
                }
            }
            Err(lookup.missing())
        }
        _ => anyhow::bail!("Expected a channel or external media ID."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cinlum_core::services::deep_links::parse_deep_link;

    #[test]
    fn links_wait_for_the_settled_profile_before_requesting_unlock() {
        let profiles = ["A", "B"].map(|name| UserProfile {
            id: name.into(),
            name: name.into(),
            avatar_url: None,
            plex_home_uuid: None,
            is_pin_protected: true,
            is_active: false,
        });
        let mut queued = Some(parse_deep_link("cinlum://open?profile=A").unwrap());
        let request = crate::state::Refresh::default();
        let modal = crate::state::ActiveModal::ProfileSwitcher;
        let mut pending = PendingLink::default();
        for (loading, active) in [(true, 0), (false, 1)] {
            if request.can_dismiss(Some(&modal), loading) {
                assert_eq!(
                    pending.route(queued.take().unwrap(), Some(&profiles[active]), &profiles),
                    Ok(None)
                );
            }
            assert_eq!(queued.is_some(), loading);
        }
        assert!(pending.unlocked(Some(&profiles[0])).is_some());
    }

    #[test]
    fn only_a_matching_unlock_consumes_the_link_once() {
        let profiles = ["Primary", "Kids"].map(|name| UserProfile {
            id: format!("id-{name}"),
            name: name.into(),
            avatar_url: None,
            plex_home_uuid: None,
            is_pin_protected: true,
            is_active: false,
        });
        let mut pending = PendingLink::default();
        for url in [
            "cinlum://play?server=s&id=i&profile=kids",
            "cinlum://play?imdb=tt1&profile=id-Kids",
            "cinlum://live?channel=12&profile=Kids",
        ] {
            let action = parse_deep_link(url).unwrap();
            let route = |pending: &mut PendingLink| {
                assert_eq!(
                    pending.route(action.clone(), Some(&profiles[0]), &profiles),
                    Ok(None)
                );
            };
            route(&mut pending);
            for invalid in [
                "cinlum://play",
                "cinlum://play?tmdb=1&mode=bad",
                "cinlum://open?profile=missing",
            ] {
                if let Ok(incoming) = parse_deep_link(invalid) {
                    assert!(
                        pending
                            .route(incoming, Some(&profiles[0]), &profiles)
                            .is_err()
                    );
                }
            }
            pending.select("id-Kids");
            assert_eq!(pending.unlocked(Some(&profiles[1])), Some(action.clone()));
            assert_eq!(pending.unlocked(Some(&profiles[1])), None);
            route(&mut pending);
            pending.select("id-Primary");
            assert_eq!(pending.unlocked(Some(&profiles[1])), None);
            route(&mut pending);
            pending.clear();
            assert_eq!(pending.unlocked(Some(&profiles[1])), None);
            route(&mut pending);
            assert_eq!(pending.unlocked(Some(&profiles[0])), None);
            assert_eq!(
                pending.route(action.clone(), Some(&profiles[1]), &profiles),
                Ok(Some(action))
            );
        }
    }

    #[tokio::test]
    async fn unsupported_modes_and_unavailable_targets_report_errors() {
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        for (link, message) in [
            (
                "cinlum://live?channel=12&start=beginning",
                "current broadcast",
            ),
            ("cinlum://play?tmdb=42&mode=random", "default playback mode"),
            ("cinlum://live?channel=12", "unavailable"),
            ("cinlum://play?tmdb=42", "No title"),
        ] {
            let action = parse_deep_link(link).unwrap();
            let error = resolve(&engine, action).await.err().unwrap();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    #[tokio::test]
    async fn external_id_miss_depends_on_library_discovery_not_home_feeds() {
        let empty = r#"{"Items":[],"TotalRecordCount":0}"#;
        let movies = r#"{"Items":[{"Id":"movies","CollectionType":"movies"}]}"#;
        let first = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Other"}]}"#;
        let found = r#"{"Items":[{"Id":"2","Type":"Movie","Name":"Match","ProviderIds":{"Tmdb":"0042"}}],"TotalRecordCount":1}"#;
        for (views_code, views_body, search_code, pages, expected) in [
            (503, "{}", 200, vec![], "incomplete"),
            (200, "{}", 200, vec![], "incomplete"),
            (
                200,
                r#"{"Items":[],"TotalRecordCount":1}"#,
                200,
                vec![],
                "incomplete",
            ),
            (
                200,
                r#"{"Items":[{"Id":"music","CollectionType":"music"}],"TotalRecordCount":2}"#,
                200,
                vec![],
                "incomplete",
            ),
            (200, empty, 200, vec![], "No title"),
            (200, movies, 503, vec![empty], "No title"),
            (200, movies, 503, vec!["{}"], "incomplete"),
            (200, movies, 503, vec![found], "Match"),
            (200, movies, 200, vec!["{}"], "incomplete"),
            (200, movies, 200, vec![r#"{"Items":null}"#], "incomplete"),
            (200, movies, 200, vec![r#"{"Items":[null]}"#], "incomplete"),
            (200, movies, 200, vec![first, "{}"], "incomplete"),
            (200, movies, 200, vec![first, r#"{"Items":[]}"#], "No title"),
            (200, movies, 200, vec![found], "Match"),
        ] {
            let result = resolve_jellyfin_fixture(
                "cinlum://play?tmdb=042",
                views_code,
                views_body,
                search_code,
                pages,
            )
            .await;
            match result {
                Ok(Target::Media(item)) => assert_eq!(item.title, expected),
                Ok(_) => panic!("expected a movie"),
                Err(error) => assert!(error.to_string().contains(expected), "{error}"),
            }
        }
    }

    async fn resolve_jellyfin_fixture(
        link: &str,
        views_code: u16,
        views_body: &str,
        search_code: u16,
        pages: Vec<&str>,
    ) -> anyhow::Result<Target> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let empty = r#"{"Items":[],"TotalRecordCount":0}"#;
        let dir = tempfile::tempdir().unwrap();
        let engine = CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        engine
            .add_manual_server(cinlum_core::ServerConnection {
                plex_linked: false,
                id: "fixture".into(),
                name: "Fixture".into(),
                server_type: cinlum_core::ServerType::Jellyfin,
                base_url: format!("http://{}", listener.local_addr().unwrap()),
                alternate_urls: vec![],
                access_token: "fixture".into(),
                user_id: Some("user".into()),
                machine_id: "fixture".into(),
                is_owned: true,
                is_online: true,
                profile_id: engine.active_profile().unwrap().id,
            })
            .unwrap();
        let provider = async {
            let mut saw_search = false;
            let mut saw_views = false;
            let calls = 2 + pages.len();
            let mut pages = pages.into_iter();
            for _ in 0..calls {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                while !buf.ends_with(b"\r\n\r\n") {
                    buf.push(socket.read_u8().await.unwrap());
                }
                let request = std::str::from_utf8(&buf).unwrap();
                let search = request.starts_with("GET /Users/user/Items?SearchTerm=42");
                let views = request.starts_with("GET /Users/user/Views ");
                saw_search |= search;
                saw_views |= views;
                let (code, body) = if search {
                    (search_code, empty)
                } else if views {
                    (views_code, views_body)
                } else if request.contains("ParentId=shows&StartIndex=") {
                    let recursive = request
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .split(['?', '&'])
                        .any(|param| param == "Recursive=true");
                    let nested = pages.next().unwrap();
                    (200, if recursive { nested } else { empty })
                } else if request.contains("ParentId=movies&StartIndex=") {
                    (200, pages.next().unwrap())
                } else {
                    panic!("Unexpected request during library discovery")
                };
                let response = format!(
                    "HTTP/1.1 {code} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            assert!(saw_search && saw_views && pages.next().is_none());
        };
        let action = parse_deep_link(link).unwrap();
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(resolve(&engine, action), provider)
        })
        .await
        .unwrap();
        result
    }

    #[tokio::test]
    async fn metadata_fallback_requests_recursive_jellyfin_series() {
        let views = r#"{"Items":[{"Id":"shows","CollectionType":"tvshows"}]}"#;
        let series = r#"{"Items":[{"Id":"nested","ParentId":"folder","Name":"Nested","Type":"Series","ProviderIds":{"Tvdb":"42"}}],"TotalRecordCount":1}"#;
        let target = resolve_jellyfin_fixture(
            "cinlum://play?type=show&tvdb=42",
            200,
            views,
            200,
            vec![series],
        )
        .await
        .unwrap();
        assert!(
            matches!(target, Target::Media(item) if item.id == "nested" && item.media_type == MediaType::Show)
        );
    }

    #[test]
    fn metadata_fallback_remembers_incomplete_pages_while_looking_for_series() {
        let series = |id: &str| {
            serde_json::from_value::<MediaItem>(serde_json::json!({
            "id":id,"server_id":"s","server_name":"s","server_type":"Jellyfin","media_type":"Show",
            "title":"Series","duration_ms":0,"view_offset_ms":0,"is_watched":false,"is_favorite":false,
            "genres":[],"badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{"tvdb":id},"alternate_copies":[]
        })).unwrap()
        };
        let mut lookup = LibraryLookup::default();
        let verified = |item: &MediaItem| item.id == "2";
        assert!(lookup.check(Err("offline"), verified).is_none());
        let page = |id| {
            Ok::<_, &str>(cinlum_core::LibraryPage {
                total_count: Some(1),
                items: vec![series(id)],
            })
        };
        assert!(lookup.check(page("1"), verified).is_none());
        assert!(lookup.incomplete);
        assert_eq!(lookup.check(page("2"), verified).unwrap().id, "2");
        assert!(lookup.missing().to_string().contains("incomplete"));
        assert!(
            LibraryLookup::default()
                .missing()
                .to_string()
                .contains("No title")
        );
    }

    #[test]
    fn channel_matching_is_server_scoped_and_external_ids_must_agree() {
        let channel: LiveTvChannel = serde_json::from_value(serde_json::json!({
            "server_id":"s","server_name":"server","id":"ch","number":"12","name":"News","call_sign":"ABC","is_favorite":false
        })).unwrap();
        let lineup = cinlum_core::LiveTvLineup {
            channels: vec![channel.clone()],
            failed_server_ids: vec!["s".into()],
            failed_dvr_keys: Default::default(),
            failed_lineup_ids: Default::default(),
            failed_tuners: vec![],
        };
        assert_eq!(
            resolve_channel(lineup.clone(), "12", Some("s")).unwrap().id,
            "ch"
        );
        let mut duplicates = lineup.clone();
        let mut keyed = channel.clone();
        keyed.dvr_key = Some(42);
        duplicates.channels.push(LiveTvChannel {
            server_id: "other".into(),
            ..keyed.clone()
        });
        for name in ["12", "abc", "ch"] {
            assert!(
                resolve_channel(duplicates.clone(), name, None)
                    .unwrap_err()
                    .to_string()
                    .contains("ambiguous")
            );
        }
        duplicates.channels.push(keyed.clone());
        assert_eq!(
            resolve_channel(duplicates.clone(), "abc", Some("s"))
                .unwrap()
                .dvr_key,
            Some(42)
        );
        duplicates.channels.push(LiveTvChannel {
            id: "12".into(),
            number: "13".into(),
            ..channel.clone()
        });
        let exact = resolve_channel(duplicates.clone(), "12", Some("s")).unwrap();
        assert_eq!(exact.id, "12");
        assert_eq!(exact.dvr_key, None);
        assert!(
            resolve_channel(duplicates, "abc", Some("s"))
                .unwrap_err()
                .to_string()
                .contains("ambiguous")
        );
        for (server, message) in [
            (Some("s"), "incomplete"),
            (None, "incomplete"),
            (Some("other"), "unavailable"),
        ] {
            assert!(
                resolve_channel(lineup.clone(), "missing", server)
                    .unwrap_err()
                    .to_string()
                    .contains(message)
            );
        }
        for name in ["ch", "12", "abc"] {
            assert!(matches_channel(&channel, name, Some("s")));
            assert!(!matches_channel(&channel, name, Some("other")));
        }
        let item:MediaItem = serde_json::from_value(serde_json::json!({
            "id":"a","server_id":"s","server_name":"s","server_type":"Plex","media_type":"Movie",
            "title":"Movie","duration_ms":1000,"view_offset_ms":0,"is_watched":false,"is_favorite":false,
            "genres":[],"badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{"imdb":"tt1","tmdb":"1"},"alternate_copies":[]
        })).unwrap();
        let mut ids = item.external_ids.clone();
        assert!(matches_ids(&item, MediaType::Movie, &ids));
        assert!(!matches_ids(&item, MediaType::Show, &ids));
        ids.tmdb = Some("2".into());
        assert!(!matches_ids(&item, MediaType::Movie, &ids));
        ids.tmdb = None;
        ids.imdb = None;
        assert!(!matches_ids(&item, MediaType::Movie, &ids));
    }
}
