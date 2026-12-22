use crate::clients::plex::urlencoding;
use crate::error::{CinlumError, Result};
use crate::models::*;
use reqwest::{Client, header};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::UdpSocket;

/// A partial refresh replaces even empty feeds, preserving only failed rows.
pub struct HubRefresh {
    pub hubs: Vec<Hub>,
    pub failed_feed: Option<(&'static str, CinlumError)>,
}

enum CatalogQuery<'a> {
    Filtered(&'a str),
    EmbyCatalog {
        title: &'a str,
        ids: &'a ExternalIds,
        title_hits: &'a std::collections::HashSet<&'a str>,
    },
}

// Both queries address one server. Reconcile what they know about a single
// physical copy before the engine considers a title-only match.
fn reconcile_catalog_rows(
    primary: Vec<MediaItem>,
    other: Vec<MediaItem>,
    mut complete: bool,
) -> (Vec<MediaItem>, bool) {
    // Repeated rows may occur within a page, across pages or across queries.
    // Keep every title variant but reconcile identifiers for the whole group.
    let mut groups = std::collections::HashMap::<String, usize>::new();
    let mut rows: Vec<MediaItem> = Vec::new();
    let mut conflicts = std::collections::HashSet::new();
    for row in primary.into_iter().chain(other) {
        if let Some(&index) = groups.get(&row.id) {
            let first = &mut rows[index];
            if !crate::services::dedup::merge_missing_ids(first, &row) {
                conflicts.insert(row.id.clone());
                complete = false;
            }
            first.year = first.year.or(row.year);
        } else {
            groups.insert(row.id.clone(), rows.len());
        }
        rows.push(row);
    }
    for i in 0..rows.len() {
        let first = groups[&rows[i].id];
        if first != i {
            rows[i].external_ids = rows[first].external_ids.clone();
            rows[i].year = rows[i].year.or(rows[first].year);
        }
    }
    rows.retain(|row| !conflicts.contains(&row.id));
    (rows, complete)
}

pub struct JellyfinClient {
    http: Client,
    write_http: Client,
    device_id: String,
}

impl JellyfinClient {
    pub fn new(device_id: String) -> Self {
        let (http, write_http) = super::http_policy::provider_clients(|| {
            Client::builder().timeout(Duration::from_secs(20))
        });
        Self {
            http,
            write_http,
            device_id,
        }
    }

    fn auth_header(&self, server_type: ServerType, token: Option<&str>) -> header::HeaderMap {
        let mut h = header::HeaderMap::new();
        let scheme = match server_type {
            ServerType::Emby => "Emby",
            _ => "MediaBrowser",
        };
        let mut val = format!(
            "{} Client=\"Cinlum\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
            scheme,
            super::DEVICE,
            self.device_id,
            env!("CARGO_PKG_VERSION")
        );
        if let Some(t) = token {
            val.push_str(&format!(", Token=\"{}\"", t));
            if let Ok(v) = header::HeaderValue::from_str(t) {
                h.insert("X-Emby-Token", v);
            }
        }
        if let Ok(v) = header::HeaderValue::from_str(&val) {
            h.insert("X-Emby-Authorization", v.clone());
            h.insert(header::AUTHORIZATION, v);
        }
        h.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        );
        h
    }

    /// Broadcast UDP discovery for Jellyfin/Emby servers on LAN (port 7359).
    pub async fn discover_local_servers(&self) -> Result<Vec<DiscoveredServer>> {
        let socket = UdpSocket::bind("0.0.0.0:0").await?;
        socket.set_broadcast(true)?;
        let _ = socket
            .send_to(b"who is JellyfinServer?", "255.255.255.255:7359")
            .await;
        let _ = socket
            .send_to(b"who is EmbyServer?", "255.255.255.255:7359")
            .await;

        Self::receive_discovery(&socket).await
    }

    async fn receive_discovery(socket: &UdpSocket) -> Result<Vec<DiscoveredServer>> {
        let mut found = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await {
                Ok(Ok((len, _))) => {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf[..len]) {
                        let id = v["Id"].as_str().unwrap_or("").to_string();
                        let name = v["Name"].as_str().unwrap_or("Media Server").to_string();
                        let address = v["Address"].as_str().unwrap_or("").to_string();
                        if !address.is_empty()
                            && !found
                                .iter()
                                .any(|s: &DiscoveredServer| s.address == address)
                        {
                            let server_type = if name.to_lowercase().contains("emby") {
                                ServerType::Emby
                            } else {
                                ServerType::Jellyfin
                            };
                            found.push(DiscoveredServer {
                                id,
                                name,
                                address,
                                server_type,
                            });
                        }
                    }
                }
                Ok(Err(error)) => return Err(error.into()),
                Err(_) => break,
            }
        }
        Ok(found)
    }

    pub async fn authenticate(
        &self,
        base_url: &str,
        username: &str,
        password: &str,
        server_type: ServerType,
        profile_id: &str,
    ) -> Result<ServerConnection> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{}/Users/AuthenticateByName", base);
        let response = self
            .write_http
            .post(&url)
            .headers(self.auth_header(server_type, None))
            .json(&json!({ "Username": username, "Pw": password }))
            .send()
            .await?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err(CinlumError::Auth {
                message: "Sign-in rejected. Check your username, password and server access."
                    .into(),
            });
        }
        let resp: Value = super::http_policy::confirmed_write(response)?
            .json()
            .await?;

        let (access_token, user_id) = authentication_credentials(&resp)?;
        let server_id = authentication_server_id(&resp, base, server_type)?;

        let name = self.server_name(base, server_type).await;
        let prefix = match server_type {
            ServerType::Emby => "emby",
            _ => "jf",
        };
        Ok(ServerConnection {
            plex_linked: false,
            id: format!("{}-{}", prefix, server_id),
            name,
            server_type,
            base_url: base.to_string(),
            alternate_urls: Vec::new(),
            access_token,
            user_id: Some(user_id),
            machine_id: server_id,
            is_owned: true,
            is_online: true,
            profile_id: profile_id.to_string(),
        })
    }

    async fn server_name(&self, base: &str, kind: ServerType) -> String {
        let fallback = if kind == ServerType::Emby {
            "Emby Server"
        } else {
            "Jellyfin Server"
        };
        if let Ok(response) = self
            .http
            .get(format!("{base}/System/Info/Public"))
            .send()
            .await
            && let Ok(info) = response.json::<Value>().await
            && let Some(name) = info["ServerName"].as_str().filter(|s| !s.trim().is_empty())
        {
            return name.into();
        }
        fallback.into()
    }

    pub async fn initiate_quick_connect(&self, base_url: &str) -> Result<QuickConnectState> {
        let url = format!("{}/QuickConnect/Initiate", base_url.trim_end_matches('/'));
        let response = self
            .write_http
            .post(&url)
            .headers(self.auth_header(ServerType::Jellyfin, None))
            .send()
            .await?;
        let resp: Value = super::http_policy::confirmed_write(response)?
            .json()
            .await?;

        Self::quick_connect_state(&resp)
    }
    fn quick_connect_state(resp: &Value) -> Result<QuickConnectState> {
        let required = |field: &str| {
            resp[field]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| CinlumError::Protocol {
                    message: format!("Quick Connect returned no {field}."),
                })
        };
        Ok(QuickConnectState {
            secret: required("Secret")?,
            code: required("Code")?,
            authenticated: resp["Authenticated"].as_bool().unwrap_or(false),
        })
    }

    pub async fn poll_quick_connect(
        &self,
        base_url: &str,
        secret: &str,
        profile_id: &str,
    ) -> Result<Option<ServerConnection>> {
        self.poll_quick_connect_guarded(base_url, secret, profile_id, || Ok(()))
            .await
    }

    pub(crate) async fn poll_quick_connect_guarded(
        &self,
        base_url: &str,
        secret: &str,
        profile_id: &str,
        before_exchange: impl FnOnce() -> Result<()>,
    ) -> Result<Option<ServerConnection>> {
        let base = base_url.trim_end_matches('/');
        let check_url = format!(
            "{}/QuickConnect/Connect?secret={}",
            base,
            urlencoding(secret)
        );
        let check: Value = self
            .http
            .get(&check_url)
            .headers(self.auth_header(ServerType::Jellyfin, None))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if !check["Authenticated"].as_bool().unwrap_or(false) {
            return Ok(None);
        }

        before_exchange()?;
        let auth_url = format!("{}/Users/AuthenticateWithQuickConnect", base);
        let response = self
            .write_http
            .post(&auth_url)
            .headers(self.auth_header(ServerType::Jellyfin, None))
            .json(&json!({ "Secret": secret }))
            .send()
            .await?;
        let resp: Value = super::http_policy::confirmed_write(response)?
            .json()
            .await?;

        let (access_token, user_id) = authentication_credentials(&resp)?;
        let server_id = authentication_server_id(&resp, base, ServerType::Jellyfin)?;

        Ok(Some(ServerConnection {
            plex_linked: false,
            id: format!("jf-{}", server_id),
            name: self.server_name(base, ServerType::Jellyfin).await,
            server_type: ServerType::Jellyfin,
            base_url: base.to_string(),
            alternate_urls: Vec::new(),
            access_token,
            user_id: Some(user_id),
            machine_id: server_id,
            is_owned: true,
            is_online: true,
            profile_id: profile_id.to_string(),
        }))
    }

    async fn get_json(&self, server: &ServerConnection, path: &str) -> Result<Value> {
        let base = server.base_url.trim_end_matches('/');
        let url = format!("{}{}", base, path);
        let resp = self
            .http
            .get(&url)
            .headers(self.auth_header(server.server_type, Some(&server.access_token)))
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        Ok(resp)
    }

    fn user_id<'a>(&self, server: &'a ServerConnection) -> Result<&'a str> {
        server.user_id.as_deref().ok_or_else(|| CinlumError::Auth {
            message: "Missing user_id for Jellyfin/Emby server".into(),
        })
    }

    pub fn image_url(server: &ServerConnection, item_id: &str, image_type: &str) -> String {
        format!(
            "{}/Items/{}/Images/{}?maxWidth=600&api_key={}",
            server.base_url.trim_end_matches('/'),
            item_id,
            image_type,
            urlencoding(&server.access_token)
        )
    }

    pub async fn get_libraries(&self, server: &ServerConnection) -> Result<Vec<LibrarySection>> {
        self.get_libraries_with_completion(server)
            .await
            .map(|(sections, _)| sections)
    }

    pub(crate) async fn get_libraries_with_completion(
        &self,
        server: &ServerConnection,
    ) -> Result<(Vec<LibrarySection>, bool)> {
        let uid = self.user_id(server)?;
        let json = self
            .get_json(server, &format!("/Users/{}/Views", uid))
            .await?;
        let mut sections = Vec::new();
        if let Some(items) = json["Items"].as_array() {
            for item in items {
                let id = item["Id"].as_str().unwrap_or("").to_string();
                let title = item["Name"].as_str().unwrap_or("Library").to_string();
                let ctype = item["CollectionType"].as_str().unwrap_or("");
                let kind = match ctype {
                    "movies" => LibraryKind::Movies,
                    "tvshows" => LibraryKind::Shows,
                    "music" => LibraryKind::Music,
                    "homevideos" => LibraryKind::HomeVideos,
                    "photos" => LibraryKind::Photos,
                    "boxsets" => LibraryKind::Collections,
                    "playlists" => LibraryKind::Playlists,
                    _ => LibraryKind::Mixed,
                };
                sections.push(LibrarySection {
                    id: id.clone(),
                    server_id: server.id.clone(),
                    server_name: server.name.clone(),
                    server_type: server.server_type,
                    title,
                    kind,
                    item_count: item["ChildCount"].as_i64().map(|n| n as i32),
                    art_url: Some(Self::image_url(server, &id, "Primary")),
                });
            }
        } else {
            return Err(CinlumError::Protocol {
                message: "Library discovery returned no items list.".into(),
            });
        }
        let complete = json
            .get("TotalRecordCount")
            .is_none_or(|value| value.as_u64() == Some(sections.len() as u64));
        if !complete && sections.is_empty() {
            return Err(CinlumError::Protocol {
                message: "Library discovery omitted the advertised sections.".into(),
            });
        }
        Ok((sections, complete))
    }

    pub async fn get_hubs(&self, server: &ServerConnection) -> Result<HubRefresh> {
        let uid = self.user_id(server)?;
        let mut hubs = Vec::new();
        let mut failed_feed = None;

        let resume_path = format!(
            "/Users/{uid}/Items/Resume?Limit=20&Fields=Overview,Genres,MediaSources,ProviderIds"
        );
        let next_path =
            format!("/Shows/NextUp?UserId={uid}&Limit=20&Fields=Overview,MediaSources,ProviderIds");
        let (resume, next) = tokio::join!(
            self.get_json(server, &resume_path),
            self.get_json(server, &next_path)
        );
        for (result, key, title, suffix) in [
            (resume, "continue_watching", "Continue Watching", "continue"),
            (next, "next_up", "Next Up", "nextup"),
        ] {
            let feed = result.and_then(|feed| {
                feed["Items"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|v| parse_jf_item(server, v))
                            .collect::<Vec<_>>()
                    })
                    .ok_or_else(|| CinlumError::Protocol {
                        message: format!("{title} returned no items list."),
                    })
            });
            let items = match feed {
                Ok(items) => items,
                Err(error) => {
                    if let Some((_, prior)) = failed_feed {
                        return Err(prior);
                    }
                    failed_feed = Some((key, error));
                    continue;
                }
            };
            if !items.is_empty() {
                hubs.push(Hub {
                    id: format!("{}:{suffix}", server.id),
                    title: title.into(),
                    hub_key: key.into(),
                    server_id: Some(server.id.clone()),
                    items,
                });
            }
        }

        Ok(HubRefresh { hubs, failed_feed })
    }

    pub async fn get_library_recently_added(
        &self,
        server: &ServerConnection,
        library: &LibrarySection,
    ) -> Result<Hub> {
        let uid = self.user_id(server)?;
        // /Latest may omit watched items depending on the user's server preferences.
        // Recently Added is chronological; watching a movie shouldn't remove it.
        let types = match library.kind {
            LibraryKind::Movies => "Movie",
            LibraryKind::Shows => "Episode",
            LibraryKind::Music => "MusicAlbum",
            LibraryKind::HomeVideos => "Video,Movie",
            LibraryKind::Photos => "Photo",
            LibraryKind::Collections => "BoxSet",
            LibraryKind::Playlists => "Playlist",
            LibraryKind::Mixed => "Movie,Episode,MusicAlbum,Video",
        };
        let path = format!(
            "/Users/{uid}/Items?ParentId={}&Recursive=true&IncludeItemTypes={types}&SortBy=DateCreated&SortOrder=Descending&Limit=24&Fields=Overview,Genres,MediaSources,ProviderIds",
            urlencoding(&library.id)
        );
        let latest = self.get_json(server, &path).await?;
        let items = latest["Items"]
            .as_array()
            .ok_or_else(|| CinlumError::Protocol {
                message: "Invalid Recently Added item list.".into(),
            })?
            .iter()
            .map(|value| {
                let mut item = parse_jf_item(server, value);
                item.library_title = Some(library.title.clone());
                item
            })
            .collect();
        let id = format!("recent_library:{}:{}", server.id, library.id);
        Ok(Hub {
            id: id.clone(),
            hub_key: id,
            server_id: Some(server.id.clone()),
            title: format!("Recently Added · {} — {}", server.name, library.title),
            items,
        })
    }

    pub async fn get_collections(
        &self,
        server: &ServerConnection,
        library_id: &str,
    ) -> Result<Vec<MediaItem>> {
        let uid = self.user_id(server)?;
        let path = format!(
            "/Users/{}/Items?ParentId={}&Recursive=true&IncludeItemTypes=BoxSet&Fields=Overview,Genres,MediaSources,ProviderIds",
            urlencoding(uid),
            urlencoding(library_id)
        );
        Ok(self
            .required_items(server, &path, MediaType::Collection)
            .await?
            .into_iter()
            .filter(|item| item.media_type == MediaType::Collection)
            .collect())
    }

    async fn required_items(
        &self,
        server: &ServerConnection,
        path: &str,
        parent: MediaType,
    ) -> Result<Vec<MediaItem>> {
        use crate::services::library::{MissingTotal, PlaylistPage, collect_declared_items};
        collect_declared_items(MissingTotal::SingleResponse, |offset, limit| async move {
            let path = if offset == 0 && limit == 0 {
                path.to_owned()
            } else {
                format!("{path}&StartIndex={offset}&Limit={limit}")
            };
            let json = self.get_json(server, &path).await?;
            let page = jf_library_page(server, &json, offset)?;
            let playlist = (parent == MediaType::Playlist).then(|| {
                PlaylistPage::new(
                    json.get("StartIndex").is_some(),
                    json["Items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| &row["PlaylistItemId"]),
                )
            });
            Ok((page, playlist))
        })
        .await
    }

    pub async fn get_library_page(
        &self,
        server: &ServerConnection,
        query: &LibraryQuery,
    ) -> Result<LibraryPage> {
        let uid = self.user_id(server)?;
        let parent_id = query.folder_id.as_deref().unwrap_or(&query.library_id);
        let sort_field = match query.sort_by.as_str() {
            "year" => "ProductionYear",
            "rating" => "CommunityRating",
            "added" | "addedAt" => "DateCreated",
            "duration" => "Runtime",
            _ => "SortName",
        };
        let sort_order = if query.sort_descending {
            "Descending"
        } else {
            "Ascending"
        };
        let mut params = vec![
            format!("ParentId={}", parent_id),
            format!("StartIndex={}", query.offset),
            format!("Limit={}", query.limit),
            format!("SortBy={}", sort_field),
            format!("SortOrder={}", sort_order),
            "Fields=Overview,Genres,MediaSources,ProviderIds".into(),
        ];
        if !query.folder_mode {
            params.push("Recursive=true".into());
            params.push("ExcludeItemTypes=Folder,CollectionFolder".into());
        }
        if query.unwatched_only {
            params.push("IsPlayed=false".into());
        }
        if query.favorites_only {
            params.push("IsFavorite=true".into());
        }
        if let Some(g) = &query.genre {
            params.push(format!("Genres={}", urlencoding(g)));
        }
        if let Some(y) = query.year {
            params.push(format!("Years={}", y));
        }
        if let Some(letter) = &query.letter {
            params.push(format!("NameStartsWith={}", urlencoding(letter)));
        }

        let path = format!("/Users/{}/Items?{}", uid, params.join("&"));
        let json = self.get_json(server, &path).await?;
        jf_library_page(server, &json, query.offset)
    }

    pub async fn get_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.load_detail(server, item_id, true).await
    }

    pub(crate) async fn get_overview(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.load_detail(server, item_id, false).await
    }

    pub(crate) async fn get_playback_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.load_item(server, item_id, true).await
    }

    async fn load_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
        full: bool,
    ) -> Result<MediaDetail> {
        let mut detail = self.load_item(server, item_id, full).await?;
        let uid = self.user_id(server)?;
        detail.extras = self
            .get_json(
                server,
                &format!("/Users/{}/Items/{}/SpecialFeatures", uid, item_id),
            )
            .await
            .ok()
            .and_then(|j| {
                j.as_array()
                    .map(|a| a.iter().map(|v| parse_jf_item(server, v)).collect())
            })
            .unwrap_or_default();

        detail.related = self
            .get_json(
                server,
                &format!("/Items/{}/Similar?UserId={}&Limit=12", item_id, uid),
            )
            .await
            .ok()
            .and_then(|j| {
                j["Items"]
                    .as_array()
                    .map(|a| a.iter().map(|v| parse_jf_item(server, v)).collect())
            })
            .unwrap_or_default();

        Ok(detail)
    }

    // Playback needs sources, chapters and complete episode lists, but
    // should never wait for optional detail-page requests.
    async fn load_item(
        &self,
        server: &ServerConnection,
        item_id: &str,
        require_children: bool,
    ) -> Result<MediaDetail> {
        let uid = self.user_id(server)?;
        let json = self
            .get_json(server, &format!("/Users/{}/Items/{}", uid, item_id))
            .await?;
        if item_id.trim().is_empty() || json["Id"].as_str() != Some(item_id) {
            return Err(CinlumError::Protocol {
                message: "The server did not return the requested item.".into(),
            });
        }
        let item = parse_jf_item(server, &json);

        let versions = parse_jf_versions(server, &json);
        let chapters = json["Chapters"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(i, c)| Chapter {
                        id: i.to_string(),
                        title: c["Name"].as_str().unwrap_or("Chapter").to_string(),
                        start_ms: c["StartPositionTicks"].as_i64().unwrap_or(0) / 10_000,
                        end_ms: 0,
                        thumb_url: None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut cast = Vec::new();
        let mut directors = Vec::new();
        if let Some(people) = json["People"].as_array() {
            for p in people {
                let kind = p["Type"].as_str().unwrap_or("Actor").to_string();
                let pid = p["Id"].as_str().unwrap_or("").to_string();
                let credit = PersonCredit {
                    id: pid.clone(),
                    name: p["Name"].as_str().unwrap_or("").to_string(),
                    role: p["Role"].as_str().map(|s| s.to_string()),
                    kind: kind.clone(),
                    thumb_url: if pid.is_empty() {
                        None
                    } else {
                        Some(Self::image_url(server, &pid, "Primary"))
                    },
                };
                if kind == "Director" {
                    directors.push(credit);
                } else {
                    cast.push(credit);
                }
            }
        }

        let children = match item.media_type {
            MediaType::Show
            | MediaType::Season
            | MediaType::Artist
            | MediaType::Album
            | MediaType::Collection
            | MediaType::Playlist => {
                let path = format!(
                    "/Users/{}/Items?ParentId={}&Fields=Overview,MediaSources,ProviderIds",
                    uid, item_id
                );
                let children = self.required_items(server, &path, item.media_type).await;
                if require_children || item.media_type == MediaType::Season {
                    children?
                } else {
                    children.unwrap_or_default()
                }
            }
            _ => Vec::new(),
        };

        Ok(MediaDetail {
            item,
            versions,
            chapters,
            markers: Vec::new(),
            cast,
            directors,
            extras: Vec::new(),
            related: Vec::new(),
            children,
            tracker_scores: Vec::new(),
        })
    }

    pub async fn person_items(
        &self,
        server: &ServerConnection,
        person: &PersonCredit,
        resolve_name: bool,
    ) -> Result<PersonDetail> {
        let uid = self.user_id(server)?;
        let mut person = person.clone();
        if resolve_name {
            let matches = self
                .get_json(
                    server,
                    &format!("/Persons?SearchTerm={}", urlencoding(&person.name)),
                )
                .await?;
            let invalid = || CinlumError::Protocol {
                message: "Invalid person search response.".into(),
            };
            let rows = matches["Items"].as_array().ok_or_else(invalid)?;
            person.id = rows
                .iter()
                .find(|p| {
                    p["Name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(&person.name))
                })
                .and_then(|p| p["Id"].as_str())
                .unwrap_or("")
                .to_string();
            if person.id.trim().is_empty()
                && (rows.iter().any(|row| {
                    ["Id", "Name"]
                        .iter()
                        .any(|key| row[*key].as_str().is_none_or(|s| s.trim().is_empty()))
                }) || matches
                    .get("TotalRecordCount")
                    .is_some_and(|n| n.as_u64() != Some(rows.len() as u64)))
            {
                return Err(invalid());
            }
        }
        if person.id.trim().is_empty() {
            return Err(CinlumError::NotFound {
                message: "Person is not in this library".into(),
            });
        }
        let metadata = self
            .get_json(
                server,
                &format!("/Users/{uid}/Items/{}", urlencoding(&person.id)),
            )
            .await?;
        // A localized name may differ. Only the resolved library ID identifies
        // whose biography belongs alongside the independently fetched credits.
        let metadata = if metadata["Id"].as_str() == Some(&person.id) {
            metadata
        } else {
            Value::Null
        };
        let items = self.get_json(server, &format!("/Users/{uid}/Items?PersonIds={}&Recursive=true&IncludeItemTypes=Movie,Series&Fields=Overview,MediaSources,ProviderIds&Limit=500",urlencoding(&person.id))).await?;
        let page = jf_library_page(server, &items, 0)?;
        let all = page.items;
        let library_incomplete = page
            .total_count
            .map_or(all.len() >= 500, |n| n as usize != all.len())
            || all.iter().any(|m| m.media_type == MediaType::Unknown);
        Ok(PersonDetail {
            person,
            biography: metadata["Overview"].as_str().map(str::to_string),
            birthday: metadata["PremiereDate"]
                .as_str()
                .and_then(|d| d.get(..10))
                .map(str::to_string),
            birthplace: metadata["ProductionLocations"][0]
                .as_str()
                .map(str::to_string),
            movies: all
                .iter()
                .filter(|m| m.media_type == MediaType::Movie)
                .cloned()
                .collect(),
            shows: all
                .into_iter()
                .filter(|m| m.media_type == MediaType::Show)
                .collect(),
            known_for: vec![],
            library_incomplete,
        })
    }

    // General search is intentionally capped. A catalog lookup also needs
    // evidence that there were no more pages before it may report absence.
    pub(crate) async fn catalog_candidates(
        &self,
        server: &ServerConnection,
        title: &str,
        ids: &ExternalIds,
    ) -> (Vec<MediaItem>, bool) {
        let Ok(uid) = self.user_id(server) else {
            return (vec![], false);
        };
        let by_title = format!("SearchTerm={}", urlencoding(title));
        let providers = [
            ("Imdb", &ids.imdb),
            ("Tmdb", &ids.tmdb),
            ("Tvdb", &ids.tvdb),
        ]
        .into_iter()
        .filter_map(|(name, id)| {
            let id = id.as_deref()?.trim();
            (!id.is_empty()).then(|| format!("{name}.{id}"))
        })
        .collect::<Vec<_>>()
        .join(",");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let title_search =
            self.catalog_pages(server, uid, CatalogQuery::Filtered(&by_title), deadline);
        if providers.is_empty() {
            let (items, complete) = title_search.await;
            return reconcile_catalog_rows(items, vec![], complete);
        }
        if server.server_type == ServerType::Emby {
            // Emby lacks Jellyfin's provider-ID filter. Keep title matches
            // even if the bounded catalog scan fails or runs out of time.
            let (items, title_complete) = title_search.await;
            let title_hits = items.iter().map(|item| item.id.as_str()).collect();
            let (catalog, complete) = self
                .catalog_pages(
                    server,
                    uid,
                    CatalogQuery::EmbyCatalog {
                        title,
                        ids,
                        title_hits: &title_hits,
                    },
                    deadline,
                )
                .await;
            // A partial title hit may lack the scan's exact provider ID.
            // The engine deduplicates physical copies after matching both.
            return reconcile_catalog_rows(items, catalog, title_complete && complete);
        }

        let filter = format!("AnyProviderIdEquals={}", urlencoding(&providers));
        let exact = self.catalog_pages(server, uid, CatalogQuery::Filtered(&filter), deadline);
        let ((items, exact_complete), (by_title, title_complete)) =
            tokio::join!(exact, title_search);
        reconcile_catalog_rows(items, by_title, exact_complete && title_complete)
    }

    async fn catalog_pages(
        &self,
        server: &ServerConnection,
        uid: &str,
        query: CatalogQuery<'_>,
        deadline: tokio::time::Instant,
    ) -> (Vec<MediaItem>, bool) {
        enum ScanRow {
            Retained,
            Skipped(MediaType, ExternalIds),
            Conflicting,
        }
        let mut items = Vec::new();
        let mut seen = std::collections::HashMap::new();
        let mut expected = None;
        let (filter, fields, limit) = match query {
            CatalogQuery::Filtered(filter) => (
                format!("{filter}&"),
                "Overview,MediaSources,ProviderIds",
                40,
            ),
            // Omit expanded media sources when scanning up to 5,000 titles.
            CatalogQuery::EmbyCatalog { .. } => (String::new(), "ProviderIds", 500),
        };
        // Keep partial matches on timeouts, unstable pages or excessive result sets.
        for _ in 0..10 {
            let path = format!(
                "/Users/{uid}/Items?{filter}Recursive=true&IncludeItemTypes=Movie,Series&Fields={fields}&Limit={limit}&StartIndex={}",
                seen.len()
            );
            let Ok(Ok(response)) =
                tokio::time::timeout_at(deadline, self.get_json(server, &path)).await
            else {
                break;
            };
            if !matches_start_index(&response, seen.len() as i64) {
                break;
            }
            let Some(page) = response["Items"].as_array() else {
                break;
            };
            let cap = match query {
                CatalogQuery::Filtered(_) => page.len(),
                CatalogQuery::EmbyCatalog { .. } => limit,
            };
            let mut consistent = page.len() <= cap;
            if let Some(total) = response.get("TotalRecordCount") {
                consistent &= total
                    .as_u64()
                    .is_some_and(|count| expected.is_none_or(|prior| count == prior));
                expected = total.as_u64();
            }
            for value in page.iter().take(cap) {
                let mut item = parse_jf_item(server, value);
                // A malformed filtered hit must neither establish absence nor
                // mask a usable row from the provider-ID scan for the same ID.
                if item.id.trim().is_empty()
                    || !matches!(item.media_type, MediaType::Movie | MediaType::Show)
                    || value["Name"]
                        .as_str()
                        .is_none_or(|name| name.trim().is_empty())
                    || value.get("ProviderIds").is_some_and(|ids| !ids.is_object())
                {
                    consistent = false;
                    continue;
                }
                let previous = seen.get(&item.id);
                if previous.is_some() {
                    // Repeated rows invalidate paging, but a later row may be
                    // the first one to identify a localized copy.
                    consistent = false;
                }
                if let CatalogQuery::EmbyCatalog {
                    title,
                    ids,
                    title_hits,
                } = query
                    && !title_hits.contains(item.id.as_str())
                    && !matches!(previous, Some(ScanRow::Retained))
                {
                    if matches!(previous, Some(ScanRow::Conflicting)) {
                        continue;
                    }
                    // Save only identity evidence for unrelated rows. Check it
                    // before promoting a later match, in either response order.
                    if let Some(ScanRow::Skipped(kind, prior_ids)) = previous {
                        let prior = MediaItem {
                            media_type: *kind,
                            external_ids: prior_ids.clone(),
                            ..item.clone()
                        };
                        if !crate::services::dedup::merge_missing_ids(&mut item, &prior) {
                            seen.insert(item.id, ScanRow::Conflicting);
                            continue;
                        }
                    }
                    if !crate::services::versions::matches_title(
                        item.media_type,
                        ids,
                        title,
                        None,
                        &item,
                    ) {
                        seen.insert(
                            item.id,
                            ScanRow::Skipped(item.media_type, item.external_ids),
                        );
                        continue;
                    }
                }
                // Once retained, keep all subsequent evidence for reconciliation.
                seen.insert(item.id.clone(), ScanRow::Retained);
                items.push(item);
            }
            if !consistent || expected.is_some_and(|total| total < seen.len() as u64) {
                break;
            }
            if expected == Some(seen.len() as u64) || (page.is_empty() && expected.is_none()) {
                return (items, true);
            }
            if page.is_empty() {
                break;
            }
        }
        (items, false)
    }

    pub async fn search(&self, server: &ServerConnection, query: &str) -> Result<SearchResults> {
        let uid = self.user_id(server)?;
        let path = format!(
            "/Users/{}/Items?SearchTerm={}&Recursive=true&Limit=40&Fields=Overview,MediaSources,ProviderIds",
            uid,
            urlencoding(query)
        );
        let json = self.get_json(server, &path).await?;
        let mut results = SearchResults {
            failed_servers: vec![],
            movies: vec![],
            shows: vec![],
            episodes: vec![],
            music: vec![],
            people: vec![],
        };
        let items = json["Items"]
            .as_array()
            .ok_or_else(|| CinlumError::Protocol {
                message: "Invalid search item list.".into(),
            })?;
        for v in items {
            if v["Type"] == "Person" {
                let id = v["Id"].as_str().unwrap_or("").to_string();
                results.people.push(PersonCredit {
                    thumb_url: Some(Self::image_url(server, &id, "Primary")),
                    id,
                    name: v["Name"].as_str().unwrap_or("").to_string(),
                    role: None,
                    kind: "actor".into(),
                });
                continue;
            }
            let item = parse_jf_item(server, v);
            match item.media_type {
                MediaType::Movie | MediaType::Clip => results.movies.push(item),
                MediaType::Show => results.shows.push(item),
                MediaType::Episode => results.episodes.push(item),
                MediaType::Artist | MediaType::Album | MediaType::Track => results.music.push(item),
                _ => {}
            }
        }
        Ok(results)
    }

    pub fn build_playback_session(
        &self,
        server: &ServerConnection,
        detail: &MediaDetail,
        version_id: Option<&str>,
        quality: TranscodeQuality,
    ) -> Result<PlaybackSessionInfo> {
        let version = version_id
            .and_then(|vid| detail.versions.iter().find(|v| v.id == vid))
            .or_else(|| detail.versions.first());

        let source_id = version
            .map(|v| v.id.clone())
            .unwrap_or_else(|| detail.item.id.clone());
        let base = server.base_url.trim_end_matches('/');
        let token = urlencoding(&server.access_token);

        let hls_url = if detail.item.media_type == MediaType::Track {
            None
        } else {
            let bps = quality.max_bitrate_kbps().unwrap_or(20000) * 1000;
            // Jellyfin's HLS endpoint requires ApiKey even when legacy api_key
            // still works for static files. Child playlists inherit this query.
            let key = if server.server_type == ServerType::Jellyfin {
                "ApiKey"
            } else {
                "api_key"
            };
            Some(format!(
                "{}/Videos/{}/master.m3u8?MediaSourceId={}&VideoBitrate={}&{key}={}",
                base,
                detail.item.id,
                urlencoding(&source_id),
                bps,
                token
            ))
        };

        let (stream_url, is_direct_play) = if detail.item.media_type == MediaType::Track {
            (
                format!(
                    "{}/Audio/{}/universal?api_key={}&Container=mp3,flac,aac,opus{}",
                    base,
                    urlencoding(&detail.item.id),
                    token,
                    version
                        .map(|v| format!("&MediaSourceId={}", urlencoding(&v.id)))
                        .unwrap_or_default()
                ),
                true,
            )
        } else if quality == TranscodeQuality::Original {
            (
                format!(
                    "{}/Videos/{}/stream?Static=true&MediaSourceId={}&api_key={}",
                    base,
                    urlencoding(&detail.item.id),
                    urlencoding(&source_id),
                    token
                ),
                true,
            )
        } else {
            (hls_url.clone().unwrap_or_default(), false)
        };

        let (audio_streams, subtitle_streams) = match version {
            Some(v) => (
                v.streams
                    .iter()
                    .filter(|s| s.kind == StreamKind::Audio)
                    .cloned()
                    .collect(),
                v.streams
                    .iter()
                    .filter(|s| s.kind == StreamKind::Subtitle)
                    .cloned()
                    .collect(),
            ),
            None => (vec![], vec![]),
        };

        Ok(PlaybackSessionInfo {
            stream_url,
            hls_stream_url: hls_url,
            container: version.and_then(|v| v.container.clone()),
            is_direct_play,
            is_offline: false,
            headers: vec![KeyValue {
                key: "X-Emby-Token".into(),
                value: server.access_token.clone(),
            }],
            version_id: source_id,
            audio_streams,
            subtitle_streams,
            chapters: detail.chapters.clone(),
            markers: detail.markers.clone(),
            resume_position_ms: detail.item.view_offset_ms,
            next_item: None,
            scrub_bif_url: None,
            progress_owner: Some(server.into()),
        })
    }

    fn require_success(response: reqwest::Response) -> Result<()> {
        super::http_policy::confirmed_write(response).map(|_| ())
    }

    pub async fn report_progress(
        &self,
        server: &ServerConnection,
        item_id: &str,
        position_ms: i64,
        state: &str,
    ) -> Result<()> {
        let suffix = match state {
            "started" => "",
            "stopped" => "/Stopped",
            _ => "/Progress",
        };
        let url = format!(
            "{}/Sessions/Playing{suffix}",
            server.base_url.trim_end_matches('/')
        );
        let mut event = json!({
            "ItemId": item_id,
            "PositionTicks": position_ms.saturating_mul(10_000),
        });
        if state != "stopped" {
            event["IsPaused"] = json!(state != "playing" && state != "started");
        }
        let response = self
            .write_http
            .post(&url)
            .headers(self.auth_header(server.server_type, Some(&server.access_token)))
            .json(&event)
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn set_watched(
        &self,
        server: &ServerConnection,
        item_id: &str,
        watched: bool,
    ) -> Result<()> {
        let uid = self.user_id(server)?;
        let url = format!(
            "{}/Users/{}/PlayedItems/{}",
            server.base_url.trim_end_matches('/'),
            uid,
            item_id
        );
        let req = if watched {
            self.write_http.post(&url)
        } else {
            self.write_http.delete(&url)
        };
        let response = req
            .headers(self.auth_header(server.server_type, Some(&server.access_token)))
            .send()
            .await?;
        super::http_policy::confirmed_watch_write(response)
    }

    pub async fn set_favorite(
        &self,
        server: &ServerConnection,
        item_id: &str,
        favorite: bool,
    ) -> Result<()> {
        let uid = self.user_id(server)?;
        let url = format!(
            "{}/Users/{}/FavoriteItems/{}",
            server.base_url.trim_end_matches('/'),
            uid,
            item_id
        );
        let req = if favorite {
            self.write_http.post(&url)
        } else {
            self.write_http.delete(&url)
        };
        let response = req
            .headers(self.auth_header(server.server_type, Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn get_instant_mix(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<Vec<MediaItem>> {
        let uid = self.user_id(server)?;
        let json = self
            .get_json(
                server,
                &format!("/Items/{}/InstantMix?UserId={}&Limit=50", item_id, uid),
            )
            .await?;
        Ok(json["Items"]
            .as_array()
            .map(|a| a.iter().map(|v| parse_jf_item(server, v)).collect())
            .unwrap_or_default())
    }

    pub async fn get_lyrics(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<Vec<LyricsLine>> {
        let json = self
            .get_json(server, &format!("/Audio/{}/Lyrics", item_id))
            .await?;
        let mut lines = Vec::new();
        if let Some(arr) = json["Lyrics"].as_array() {
            for l in arr {
                lines.push(LyricsLine {
                    timestamp_ms: l["Start"].as_i64().map(|ticks| ticks / 10_000),
                    text: l["Text"].as_str().unwrap_or("").to_string(),
                });
            }
        }
        Ok(lines)
    }

    pub async fn get_live_tv_channels(
        &self,
        server: &ServerConnection,
    ) -> Result<Vec<LiveTvChannel>> {
        let uid = self.user_id(server)?;
        let json = self
            .get_json(
                server,
                &format!("/LiveTv/Channels?UserId={}&AddCurrentProgram=true", uid),
            )
            .await?;
        let mut channels = Vec::new();
        if let Some(arr) = json["Items"].as_array() {
            for ch in arr {
                let cid = ch["Id"].as_str().unwrap_or("").to_string();
                let current_program = ch["CurrentProgram"].as_object().map(|p| LiveTvProgram {
                    id: p
                        .get("Id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    channel_id: cid.clone(),
                    title: p
                        .get("Name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    subtitle: p
                        .get("EpisodeTitle")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    summary: p
                        .get("Overview")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    start_epoch: 0,
                    end_epoch: 0,
                    is_live: true,
                    is_new: false,
                    thumb_url: None,
                });
                channels.push(LiveTvChannel {
                    id: cid.clone(),
                    server_id: server.id.clone(),
                    server_name: server.name.clone(),
                    number: ch["Number"].as_str().unwrap_or("").to_string(),
                    call_sign: ch["ChannelNumber"].as_str().unwrap_or("").to_string(),
                    name: ch["Name"].as_str().unwrap_or("Channel").to_string(),
                    thumb_url: Some(Self::image_url(server, &cid, "Primary")),
                    is_favorite: ch["UserData"]["IsFavorite"].as_bool().unwrap_or(false),
                    current_program,
                    dvr_key: None,
                    lineup_id: None,
                });
            }
        }
        Ok(channels)
    }
}

fn authentication_server_id(response: &Value, base: &str, kind: ServerType) -> Result<String> {
    use sha2::{Digest, Sha256};
    if let Some(value) = response.get("ServerId") {
        return value
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| CinlumError::Protocol {
                message: "Invalid sign-in server ID.".into(),
            });
    }
    // Some compatible servers omit this field. Include the reverse-proxy path
    // and provider so unrelated servers on one origin remain distinct.
    let url =
        url::Url::parse(base.trim_end_matches('/')).map_err(|_| CinlumError::InvalidInput {
            message: "Invalid server URL.".into(),
        })?;
    let identity = serde_json::to_vec(&(kind, url.as_str()))?;
    Ok(format!(
        "endpoint-{}",
        crate::encoding::hex_lower(&Sha256::digest(identity))
    ))
}

fn authentication_credentials(response: &Value) -> Result<(String, String)> {
    let nonempty = |value: &Value| {
        value
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let token = nonempty(&response["AccessToken"]);
    let user_id = nonempty(&response["User"]["Id"]);
    match (token, user_id) {
        (Some(token), Some(user_id)) => Ok((token, user_id)),
        _ => Err(CinlumError::Auth {
            message: "The server returned an incomplete sign-in response. Try signing in again."
                .into(),
        }),
    }
}

fn matches_start_index(json: &Value, requested: i64) -> bool {
    json.get("StartIndex")
        .is_none_or(|value| value.as_i64() == Some(requested))
}

fn jf_library_page(server: &ServerConnection, json: &Value, offset: i32) -> Result<LibraryPage> {
    if !matches_start_index(json, i64::from(offset)) {
        return Err(CinlumError::Protocol {
            message: "The server returned a different page than requested.".into(),
        });
    }
    // A missing list on any page must not terminate an uncounted
    // traversal or replace a previously complete cached library.
    let invalid = || CinlumError::Protocol {
        message: "Invalid library page. Please try again.".into(),
    };
    let rows = json["Items"].as_array().ok_or_else(invalid)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        if ["Id", "Type"].iter().any(|key| {
            row[*key]
                .as_str()
                .is_none_or(|value| value.trim().is_empty())
        }) {
            return Err(invalid());
        }
        items.push(parse_jf_item(server, row));
    }
    let total_count = json
        .get("TotalRecordCount")
        .map(|value| {
            value
                .as_u64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(invalid)
        })
        .transpose()?;
    Ok(LibraryPage { items, total_count })
}

fn parse_jf_item(server: &ServerConnection, v: &Value) -> MediaItem {
    let id = v["Id"].as_str().unwrap_or("").to_string();
    let media_type = match v["Type"].as_str().unwrap_or("") {
        "Movie" => MediaType::Movie,
        "Video" => MediaType::Clip,
        "Series" => MediaType::Show,
        "Season" => MediaType::Season,
        "Episode" => MediaType::Episode,
        "MusicArtist" => MediaType::Artist,
        "MusicAlbum" => MediaType::Album,
        "Audio" => MediaType::Track,
        "BoxSet" => MediaType::Collection,
        "Playlist" => MediaType::Playlist,
        "Folder" => MediaType::Folder,
        "Photo" => MediaType::Photo,
        "TvChannel" => MediaType::Channel,
        _ => MediaType::Unknown,
    };

    let pids = &v["ProviderIds"];
    let external_ids = ExternalIds {
        tmdb: pids["Tmdb"].as_str().map(ExternalIds::canonical_tmdb),
        tvdb: pids["Tvdb"].as_str().map(|s| s.to_string()),
        imdb: pids["Imdb"].as_str().map(|s| s.to_string()),
        plex_guid: None,
    };

    let streams = v["MediaSources"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|s| s["MediaStreams"].as_array());

    let video_stream = streams.and_then(|arr| arr.iter().find(|s| s["Type"] == "Video"));
    let audio_stream = streams.and_then(|arr| arr.iter().find(|s| s["Type"] == "Audio"));

    let resolution = video_stream.and_then(|vs| vs["Height"].as_i64()).map(|h| {
        if h >= 2000 {
            "4K".into()
        } else if h >= 1000 {
            "1080P".into()
        } else if h >= 700 {
            "720P".into()
        } else {
            format!("{}P", h)
        }
    });

    let video_range = video_stream
        .and_then(|vs| vs["VideoRangeType"].as_str())
        .unwrap_or("");
    let badges = MediaBadges {
        resolution,
        is_hdr: video_range.contains("HDR") || video_range.contains("DOVI"),
        is_dolby_vision: video_range.contains("DOVI"),
        audio_codec: audio_stream
            .and_then(|a| a["Codec"].as_str())
            .map(|s| s.to_uppercase()),
        audio_channels: audio_stream
            .and_then(|a| a["Channels"].as_i64())
            .map(|ch| match ch {
                8 => "7.1".into(),
                6 => "5.1".into(),
                2 => "2.0".into(),
                n => format!("{}.0", n),
            }),
        is_atmos: audio_stream
            .and_then(|a| a["DisplayTitle"].as_str())
            .map(|s| s.to_lowercase().contains("atmos"))
            .unwrap_or(false),
    };

    let genres = v["Genres"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let duration_ms = v["RunTimeTicks"].as_i64().unwrap_or(0) / 10_000;
    let view_offset_ms = v["UserData"]["PlaybackPositionTicks"].as_i64().unwrap_or(0) / 10_000;
    let is_watched = v["UserData"]["Played"].as_bool().unwrap_or(false);
    let is_favorite = v["UserData"]["IsFavorite"].as_bool().unwrap_or(false);

    MediaItem {
        library_title: None,
        id: id.clone(),
        server_id: server.id.clone(),
        server_name: server.name.clone(),
        server_type: server.server_type,
        media_type,
        title: v["Name"].as_str().unwrap_or("Untitled").to_string(),
        sort_title: v["SortName"].as_str().map(str::to_string),
        subtitle: v["SeriesName"].as_str().map(|s| s.to_string()),
        summary: v["Overview"].as_str().map(|s| s.to_string()),
        tagline: v["Taglines"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|s| s.as_str())
            .map(|s| s.to_string()),
        year: v["ProductionYear"].as_i64().map(|n| n as i32),
        content_rating: v["OfficialRating"].as_str().map(|s| s.to_string()),
        rating: v["CommunityRating"].as_f64(),
        audience_rating: v["CriticRating"].as_f64().map(|n| n / 10.0),
        duration_ms,
        view_offset_ms,
        is_watched,
        is_favorite,
        thumb_url: Some(JellyfinClient::image_url(server, &id, "Primary")),
        art_url: v["BackdropImageTags"]
            .as_array()
            .filter(|tags| !tags.is_empty())
            .map(|_| JellyfinClient::image_url(server, &id, "Backdrop")),
        square_art_url: None,
        clear_logo_url: Some(JellyfinClient::image_url(server, &id, "Logo")),
        parent_id: v["SeasonId"]
            .as_str()
            .or_else(|| v["AlbumId"].as_str())
            .map(|s| s.to_string()),
        parent_title: v["SeasonName"]
            .as_str()
            .or_else(|| v["Album"].as_str())
            .map(|s| s.to_string()),
        grandparent_id: v["SeriesId"].as_str().map(|s| s.to_string()),
        grandparent_title: v["SeriesName"].as_str().map(|s| s.to_string()),
        index_number: v["IndexNumber"].as_i64().map(|n| n as i32),
        parent_index_number: v["ParentIndexNumber"].as_i64().map(|n| n as i32),
        child_count: v["ChildCount"].as_i64().map(|n| n as i32),
        leaf_count: v["RecursiveItemCount"].as_i64().map(|n| n as i32),
        viewed_leaf_count: None,
        studio: v["Studios"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|s| s["Name"].as_str())
            .map(|s| s.to_string()),
        genres,
        badges,
        external_ids,
        added_at: None,
        alternate_copies: Vec::new(),
    }
}

fn subtitle_url(
    server: &ServerConnection,
    item: &str,
    source: &str,
    stream: &Value,
) -> Option<String> {
    let index = u32::try_from(stream["Index"].as_i64()?).ok()?;
    let codec = stream["Codec"].as_str()?.to_ascii_lowercase();
    let format = match codec.as_str() {
        "subrip" => "srt",
        "webvtt" => "vtt",
        other if !other.is_empty() && other.bytes().all(|b| b.is_ascii_alphanumeric()) => other,
        _ => return None,
    };
    let mut url = url::Url::parse(&server.base_url).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || [item, source]
            .iter()
            .any(|id| matches!(*id, "" | "." | ".."))
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    url.path_segments_mut().ok()?.pop_if_empty().extend([
        "Videos",
        item,
        source,
        "Subtitles",
        &index.to_string(),
        &format!("Stream.{format}"),
    ]);
    url.query_pairs_mut()
        .append_pair("api_key", &server.access_token);
    Some(url.into())
}

fn parse_jf_versions(server: &ServerConnection, v: &Value) -> Vec<MediaVersion> {
    let mut versions = Vec::new();
    if let Some(sources) = v["MediaSources"].as_array() {
        for src in sources {
            let sid = src["Id"].as_str().unwrap_or("").to_string();
            let streams = src["MediaStreams"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let kind = match s["Type"].as_str().unwrap_or("") {
                                "Video" => StreamKind::Video,
                                "Audio" => StreamKind::Audio,
                                "Subtitle" => StreamKind::Subtitle,
                                _ => return None,
                            };
                            let idx = s["Index"].as_i64().unwrap_or(0) as i32;
                            Some(MediaStream {
                                id: idx.to_string(),
                                index: idx,
                                kind,
                                codec: s["Codec"].as_str().unwrap_or("").to_string(),
                                display_title: s["DisplayTitle"]
                                    .as_str()
                                    .unwrap_or("Stream")
                                    .to_string(),
                                language: s["Language"].as_str().map(|x| x.to_string()),
                                language_code: s["Language"].as_str().map(|x| x.to_string()),
                                is_default: s["IsDefault"].as_bool().unwrap_or(false),
                                is_forced: s["IsForced"].as_bool().unwrap_or(false),
                                is_selected: s["IsDefault"].as_bool().unwrap_or(false),
                                is_external: s["IsExternal"].as_bool().unwrap_or(false),
                                external_url: if kind == StreamKind::Subtitle
                                    && s["IsExternal"] == true
                                {
                                    subtitle_url(
                                        server,
                                        v["Id"].as_str().unwrap_or_default(),
                                        &sid,
                                        s,
                                    )
                                } else {
                                    None
                                },
                                bitrate: s["BitRate"].as_i64(),
                                channels: s["Channels"].as_i64().map(|n| n as i32),
                                width: s["Width"].as_i64().map(|n| n as i32),
                                height: s["Height"].as_i64().map(|n| n as i32),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            versions.push(MediaVersion {
                provider_index: None,
                id: sid.clone(),
                part_id: sid,
                part_key: None,
                title: src["Name"].as_str().unwrap_or("Default").to_string(),
                file_path: src["Path"].as_str().map(|s| s.to_string()),
                container: src["Container"].as_str().map(|s| s.to_string()),
                size_bytes: src["Size"].as_i64(),
                bitrate: src["Bitrate"].as_i64(),
                video_resolution: None,
                video_codec: None,
                audio_codec: None,
                audio_channels: None,
                streams,
            });
        }
    }
    versions
}

#[cfg(test)]
mod authentication_tests {
    use super::*;

    async fn responses(
        rows: Vec<(&'static str, u16, impl AsRef<str> + Send + 'static)>,
    ) -> (ServerConnection, tokio::task::JoinHandle<()>) {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = serde_json::from_value(json!({
            "id":"fixture", "name":"Test", "server_type":"Jellyfin",
            "base_url":format!("http://{}", listener.local_addr().unwrap()), "alternate_urls":[],
            "access_token":"fixture", "machine_id":"id", "user_id":"user",
            "is_owned":true, "is_online":true, "profile_id":"default"
        }))
        .unwrap();
        let task = tokio::spawn(async move {
            for (prefix, status, body) in rows {
                let body = body.as_ref();
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(3), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with(prefix), "Expected {prefix}");
                socket.write_all(format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        (server, task)
    }

    #[tokio::test]
    async fn wrong_start_index_rejects_browse_and_keeps_only_valid_catalog_pages() {
        let path = "GET /Users/user/Items?SearchTerm=Title";
        let wrong = r#"{"StartIndex":0,"TotalRecordCount":2,"Items":[{"Id":"2","Type":"Movie","Name":"Title"}]}"#;
        let (server, task) = responses(vec![
            (
                path,
                200,
                r#"{"TotalRecordCount":2,"Items":[{"Id":"1","Type":"Movie","Name":"Title"}]}"#,
            ),
            (path, 200, wrong),
        ])
        .await;
        let mut page: Value = serde_json::from_str(wrong).unwrap();
        assert!(jf_library_page(&server, &page, 1).is_err());
        page["StartIndex"] = 1.into();
        assert!(jf_library_page(&server, &page, 1).is_ok());
        page.as_object_mut().unwrap().remove("StartIndex");
        assert!(jf_library_page(&server, &page, 1).is_ok());

        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(!complete);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "1");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn emby_catalog_finds_translations_and_confirms_absence_after_exhaustion() {
        let title = "GET /Users/user/Items?SearchTerm=Title";
        let first = "GET /Users/user/Items?Recursive=true&IncludeItemTypes=Movie,Series&Fields=ProviderIds&Limit=500&StartIndex=0 ";
        let second = "GET /Users/user/Items?Recursive=true&IncludeItemTypes=Movie,Series&Fields=ProviderIds&Limit=500&StartIndex=1 ";
        let empty = (title, 200, r#"{"Items":[],"TotalRecordCount":0}"#);
        let unrelated = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Different","ProviderIds":{"Tmdb":"1"}}],"TotalRecordCount":2}"#;
        let translated = r#"{"Items":[{"Id":"2","Type":"Movie","Name":"Titre","ProviderIds":{"Tmdb":"42"}}],"TotalRecordCount":2}"#;
        let (mut server, task) = responses(vec![
            empty,
            (first, 200, unrelated),
            (second, 200, translated),
            empty,
            (first, 200, unrelated),
            (second, 200, translated),
            empty,
        ])
        .await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let mut ids: ExternalIds = serde_json::from_value(json!({"tmdb":"42"})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(complete);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Titre");
        ids.tmdb = Some("99".into());
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(items.is_empty() && complete);
        ids.tmdb = None;
        assert!(client.catalog_candidates(&server, "Title", &ids).await.1);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn malformed_filtered_hits_cannot_hide_a_valid_catalog_copy_or_confirm_absence() {
        let title = "GET /Users/user/Items?SearchTerm=Title";
        let malformed = (
            title,
            200,
            r#"{"Items":[{"Id":"1","Name":"Title"}],"TotalRecordCount":1}"#,
        );
        let (mut server, task) = responses(vec![
            malformed,
            malformed,
            ("GET /Users/user/Items?Recursive=true&", 200,
             r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Titre","ProviderIds":{"Tmdb":"42"}}],"TotalRecordCount":1}"#),
        ]).await;
        let client = JellyfinClient::new("test".into());
        let mut ids: ExternalIds = serde_json::from_value(json!({})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(items.is_empty() && !complete);
        server.server_type = ServerType::Emby;
        ids.tmdb = Some("42".into());
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(!complete);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Titre");
        assert_eq!(items[0].media_type, MediaType::Movie);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn emby_scan_can_identify_a_title_hit_without_provider_ids() {
        let (mut server, task) = responses(vec![
            ("GET /Users/user/Items?SearchTerm=Alien", 200,
             r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien (Director's Cut)"}],"TotalRecordCount":1}"#),
            ("GET /Users/user/Items?Recursive=true&", 200,
             r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien (Director's Cut)","ProviderIds":{"Tmdb":"0348"}}],"TotalRecordCount":1}"#),
        ]).await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({"tmdb":"348"})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Alien", &ids).await;
        assert!(complete);
        let matches = items
            .into_iter()
            .filter(|row| {
                crate::services::versions::matches_title(MediaType::Movie, &ids, "Alien", None, row)
            })
            .collect();
        let copies = crate::services::dedup::deduplicate_continue_watching(matches);
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].external_ids.tmdb.as_deref(), Some("348"));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn emby_title_fallback_cannot_override_a_conflicting_id_in_either_response() {
        let title = "GET /Users/user/Items?SearchTerm=Alien";
        let scan = "GET /Users/user/Items?Recursive=true&";
        let sparse = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien"}],"TotalRecordCount":1}"#;
        let different = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien","ProviderIds":{"Tmdb":"99"}}],"TotalRecordCount":1}"#;
        let exact = r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien","ProviderIds":{"Tmdb":"348"}}],"TotalRecordCount":1}"#;
        let (mut server, task) = responses(vec![
            (title, 200, sparse),
            (scan, 200, different),
            (title, 200, different),
            (scan, 200, sparse),
            (title, 200, exact),
            (scan, 200, different),
        ])
        .await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({"tmdb":"348"})).unwrap();
        for expected_complete in [true, true, false] {
            let (items, complete) = client.catalog_candidates(&server, "Alien", &ids).await;
            assert_eq!(complete, expected_complete);
            assert!(
                !items
                    .iter()
                    .any(|row| crate::services::versions::matches_title(
                        MediaType::Movie,
                        &ids,
                        "Alien",
                        None,
                        row
                    ))
            );
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn repeated_emby_scan_id_can_supply_late_matching_evidence() {
        let title = (
            "GET /Users/user/Items?SearchTerm=Alien",
            200,
            r#"{"Items":[]}"#,
        );
        let scan = "GET /Users/user/Items?Recursive=true&";
        let exact = (
            scan,
            200,
            r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Translated","ProviderIds":{"Tmdb":"348"}}],"TotalRecordCount":2}"#,
        );
        let (mut server, task) = responses(vec![
            title,
            (scan, 200, r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Translated"}],"TotalRecordCount":2}"#),
            exact,
            title,
            (scan, 200, r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Translated","ProviderIds":{"Tmdb":"99"}}],"TotalRecordCount":2}"#),
            exact,
        ]).await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({"tmdb":"348"})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Alien", &ids).await;
        assert!(!complete);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].external_ids.tmdb.as_deref(), Some("348"));
        let (items, complete) = client.catalog_candidates(&server, "Alien", &ids).await;
        assert!(!complete);
        assert!(items.is_empty());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn repeated_emby_scan_id_cannot_keep_a_contradicted_match() {
        let scan = "GET /Users/user/Items?Recursive=true&";
        let (mut server, task) = responses(vec![
            ("GET /Users/user/Items?SearchTerm=Alien", 200,
             r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien"}],"TotalRecordCount":1}"#),
            (scan,200,r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien","ProviderIds":{"Tmdb":"348"}},{"Id":"2","Type":"Movie","Name":"Alien"}],"TotalRecordCount":3}"#),
            (scan,200,r#"{"Items":[{"Id":"1","Type":"Movie","Name":"Alien","ProviderIds":{"Tmdb":"99"}}],"TotalRecordCount":3}"#),
        ]).await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({"tmdb":"348"})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Alien", &ids).await;
        assert!(!complete);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "2");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn emby_keeps_unique_matches_on_failed_or_unstable_scans() {
        let title = "GET /Users/user/Items?SearchTerm=Title";
        let scan = "GET /Users/user/Items?Recursive=true&";
        let matched = (
            title,
            200,
            r#"{"Items":[{"Id":"1","Name":"Title","Type":"Movie"}],"TotalRecordCount":1}"#,
        );
        let page = (
            scan,
            200,
            r#"{"Items":[{"Id":"1","Name":"Title","Type":"Movie"},{"Id":"2","Name":"Titre","Type":"Movie","ProviderIds":{"Imdb":"tt42"}}],"TotalRecordCount":3}"#,
        );
        let (mut server, task) = responses(vec![
            matched,
            page,
            (scan, 503, ""),
            matched,
            page,
            page,
            matched,
            page,
            (scan, 200, r#"{"Items":[]}"#),
        ])
        .await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let ids = serde_json::from_value(json!({"imdb":"tt42"})).unwrap();
        for _ in 0..3 {
            let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
            assert!(!complete);
            let items = crate::services::dedup::deduplicate_continue_watching(items);
            assert_eq!(
                items
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                ["1", "2"]
            );
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn emby_catalog_does_not_confirm_absence_at_the_page_cap() {
        let empty = (
            "GET /Users/user/Items?SearchTerm=Title",
            200,
            r#"{"Items":[],"TotalRecordCount":0}"#.to_owned(),
        );
        let mut rows = vec![empty.clone()];
        rows.extend((1..=10).map(|id| (
            "GET /Users/user/Items?Recursive=true&", 200,
            json!({"Items":[{"Id":id.to_string(),"Name":"Other","Type":"Movie"}],"TotalRecordCount":11}).to_string()
        )));
        // A subsequent title search must be next, without an eleventh scan page.
        rows.push(empty);
        let (mut server, task) = responses(rows).await;
        server.server_type = ServerType::Emby;
        let client = JellyfinClient::new("test".into());
        let mut ids: ExternalIds = serde_json::from_value(json!({"tmdb":"42"})).unwrap();
        let (items, complete) = client.catalog_candidates(&server, "Title", &ids).await;
        assert!(items.is_empty() && !complete);
        ids.tmdb = None;
        assert!(client.catalog_candidates(&server, "Title", &ids).await.1);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn playback_checks_requested_id_before_loading_children() {
        let path = "GET /Users/user/Items/A ";
        let (mut server, fixture) = responses(vec![
            (path, 200, r#"{"Id":"B","Type":"Season"}"#),
            (path, 200, r#"{"Type":"Movie"}"#),
            (path, 200, r#"{"Id":"A","Type":"Movie","Name":"Updated"}"#),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        for kind in [ServerType::Jellyfin, ServerType::Emby] {
            server.server_type = kind;
            assert!(matches!(
                client.get_playback_detail(&server, "A").await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        let detail = client.get_playback_detail(&server, "A").await.unwrap();
        assert_eq!(detail.item.title, "Updated");
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn playback_keeps_episode_sources_and_chapters_without_detail_requests() {
        let episode = (
            "GET /Users/user/Items/ep ",
            200,
            r#"{"Id":"ep","Type":"Episode","SeasonId":"season","IndexNumber":2,
                "MediaSources":[{"Id":"source","MediaStreams":[{"Type":"Audio","Index":1}]}],
                "Chapters":[{"Name":"Start","StartPositionTicks":15000000}]}"#,
        );
        let (server, task) = responses(vec![
            (
                "GET /Users/user/Items/season ",
                200,
                r#"{"Id":"season","Type":"Season"}"#,
            ),
            (
                "GET /Users/user/Items?ParentId=season&",
                200,
                r#"{"Items":[{"Id":"ep","Type":"Episode"}]}"#,
            ),
            episode,
            episode,
            (
                "GET /Users/user/Items/ep/SpecialFeatures ",
                200,
                r#"[{"Id":"extra","Type":"Video"}]"#,
            ),
            (
                "GET /Items/ep/Similar?",
                200,
                r#"{"Items":[{"Id":"similar","Type":"Movie"}]}"#,
            ),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        let season = client.get_playback_detail(&server, "season").await.unwrap();
        assert_eq!(season.children[0].id, "ep");
        let playback = client.get_playback_detail(&server, "ep").await.unwrap();
        assert_eq!(playback.item.parent_id.as_deref(), Some("season"));
        assert_eq!(playback.item.index_number, Some(2));
        assert_eq!(playback.versions[0].id, "source");
        assert_eq!(playback.versions[0].streams[0].index, 1);
        assert_eq!(playback.chapters[0].start_ms, 1500);
        assert!(playback.extras.is_empty() && playback.related.is_empty());
        let full = client.get_detail(&server, "ep").await.unwrap();
        assert_eq!(full.extras[0].id, "extra");
        assert_eq!(full.related[0].id, "similar");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn person_biography_uses_the_resolved_id_even_when_the_name_differs() {
        let search = (
            "GET /Persons?SearchTerm=Actor ",
            200,
            r#"{"Items":[{"Id":"42","Name":"Actor"}]}"#,
        );
        let metadata = "GET /Users/user/Items/42 ";
        let credits = (
            "GET /Users/user/Items?PersonIds=42&",
            200,
            r#"{"Items":[{"Id":"7","Type":"Movie"}]}"#,
        );
        let (server, task) = responses(vec![
            search,
            (metadata, 200, r#"{"Id":"43","Name":"Actor","Overview":"Other","PremiereDate":"2000-01-01","ProductionLocations":["Elsewhere"]}"#),
            credits,
            search,
            (metadata, 200, r#"{"Id":"42","Name":"Localized","Overview":"Biography","PremiereDate":"1980-10-10","ProductionLocations":["City"]}"#),
            credits,
        ]).await;
        let client = JellyfinClient::new("test".into());
        let credit = PersonCredit {
            id: "external".into(),
            name: "Actor".into(),
            kind: "actor".into(),
            thumb_url: None,
            role: None,
        };
        let other = client.person_items(&server, &credit, true).await.unwrap();
        assert_eq!(other.person.id, "42");
        assert_eq!(other.movies[0].id, "7");
        assert!(
            other.biography.is_none() && other.birthday.is_none() && other.birthplace.is_none()
        );
        let detail = client.person_items(&server, &credit, true).await.unwrap();
        assert_eq!(detail.biography.as_deref(), Some("Biography"));
        assert_eq!(detail.birthday.as_deref(), Some("1980-10-10"));
        assert_eq!(detail.birthplace.as_deref(), Some("City"));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn search_includes_playable_home_videos_alongside_movies() {
        let (server, task) = responses(vec![(
            "GET /Users/user/Items?SearchTerm=Home", 200,
            r#"{"Items":[{"Id":"7","Type":"Video","Name":"Home recording"},{"Id":"8","Type":"Movie","Name":"Home"}]}"#,
        )]).await;
        let client = JellyfinClient::new("test".into());
        let results = client.search(&server, "Home").await.unwrap();
        assert_eq!(results.movies.len(), 2);
        assert_eq!(results.movies[0].id, "7");
        assert_eq!(results.movies[0].media_type, MediaType::Clip);
        assert_eq!(results.movies[1].id, "8");
        assert_eq!(results.movies[1].media_type, MediaType::Movie);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn search_requires_an_explicit_items_array() {
        let path = "GET /Users/user/Items?SearchTerm=Alien";
        let (server, task) = responses(vec![
            (path, 200, "{}"),
            (path, 200, r#"{"Items":null}"#),
            (path, 200, r#"{"Items":{}}"#),
            (path, 200, r#"{"Items":[]}"#),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        for _ in 0..3 {
            assert!(matches!(
                client.search(&server, "Alien").await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        assert!(
            client
                .search(&server, "Alien")
                .await
                .unwrap()
                .movies
                .is_empty()
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn recently_added_requires_an_explicit_items_array() {
        let path = "GET /Users/user/Items?ParentId=1&";
        let (server, task) = responses(vec![
            (
                "GET /Users/user/Views ",
                200,
                r#"{"Items":[{"Id":"1","Name":"Movies","CollectionType":"movies"}]}"#,
            ),
            (path, 200, "{}"),
            (path, 200, r#"{"Items":null}"#),
            (path, 200, r#"{"Items":{}}"#),
            (path, 200, r#"{"Items":[]}"#),
            (path, 200, r#"{"Items":[{"Id":"7","Type":"Movie"}]}"#),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        let libraries = client.get_libraries(&server).await.unwrap();
        let load = || client.get_library_recently_added(&server, &libraries[0]);
        for _ in 0..3 {
            assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        }
        assert!(load().await.unwrap().items.is_empty());
        let hub = load().await.unwrap();
        assert_eq!(hub.items[0].id, "7");
        assert_eq!(hub.items[0].library_title.as_deref(), Some("Movies"));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn favorites_require_final_success() {
        let (server, task) = responses(vec![
            ("POST /Users/user/FavoriteItems/1 ", 304, ""),
            ("DELETE /Users/user/FavoriteItems/1 ", 204, ""),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        assert!(matches!(
            client.set_favorite(&server, "1", true).await,
            Err(CinlumError::Protocol { .. })
        ));
        client.set_favorite(&server, "1", false).await.unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn single_page_playlist_validates_jellyfin_entry_ids() {
        let path = "GET /Users/user/Items?ParentId=1";
        let (server, task) = responses(vec![
            (path, 200, r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"},{"Id":"8","Type":"Audio","PlaylistItemId":"one"}]}"#),
            (path, 200, r#"{"TotalRecordCount":2,"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"},{"Id":"7","Type":"Audio","PlaylistItemId":"one"}]}"#),
            (path, 200, r#"{"TotalRecordCount":2,"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"},{"Id":"7","Type":"Audio","PlaylistItemId":"two"}]}"#),
        ]).await;
        let client = JellyfinClient::new("test".into());
        let load =
            || client.required_items(&server, "/Users/user/Items?ParentId=1", MediaType::Playlist);
        for _ in 0..2 {
            assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        }
        let items = load().await.unwrap();
        assert_eq!(
            items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["7", "7"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn paged_playlist_without_start_index_distinguishes_entry_ids() {
        let path = "GET /Users/user/Items?ParentId=1";
        let first =
            r#"{"TotalRecordCount":2,"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"}]}"#;
        let (server, task) = responses(vec![
            (path, 200, first),
            (path, 200, first),
            (path, 200, first),
            (
                path,
                200,
                r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"two"}]}"#,
            ),
            (path, 200, r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"},{"Id":"7","Type":"Audio","PlaylistItemId":"two"}]}"#),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        let load =
            || client.required_items(&server, "/Users/user/Items?ParentId=1", MediaType::Playlist);
        assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        let items = load().await.unwrap();
        assert_eq!(
            items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["7", "7"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn playlist_boundary_checks_entry_ids_on_both_edges_even_with_a_one_row_cap() {
        let first = (
            "GET /Users/user/Items?ParentId=1 ",
            200,
            r#"{"TotalRecordCount":2,"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"one"}]}"#,
        );
        let second = (
            "GET /Users/user/Items?ParentId=1&StartIndex=1&Limit=1 ",
            200,
            r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"two"}]}"#,
        );
        let probe = "GET /Users/user/Items?ParentId=1&StartIndex=0&Limit=2 ";
        let moved_left = (
            probe,
            200,
            r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"other"},{"Id":"7","Type":"Audio","PlaylistItemId":"two"}]}"#,
        );
        let moved_right = (
            second.0,
            200,
            r#"{"Items":[{"Id":"7","Type":"Audio","PlaylistItemId":"other"}]}"#,
        );
        let capped = (probe, 200, first.2);
        let (server, task) = responses(vec![
            first,
            second,
            moved_left,
            first,
            second,
            capped,
            moved_right,
            first,
            second,
            capped,
            second,
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        let load =
            || client.required_items(&server, "/Users/user/Items?ParentId=1", MediaType::Playlist);
        // Both attempts moved despite identical track IDs and totals.
        assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        let stable = load().await.unwrap();
        assert_eq!(
            stable.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["7", "7"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn paged_playlist_preserves_repeats_but_rejects_a_wrong_start_index() {
        let metadata = (
            "GET /Users/user/Items/1 ",
            200,
            r#"{"Id":"1","Type":"Playlist"}"#,
        );
        let children = (
            "GET /Users/user/Items?ParentId=1&",
            200,
            r#"{"Items":[{"Id":"7","Type":"Audio"}],"TotalRecordCount":2}"#,
        );
        let second = "GET /Users/user/Items?ParentId=1&Fields=Overview,MediaSources,ProviderIds&StartIndex=1&Limit=1 ";
        let (server, task) = responses(vec![
            metadata,
            children,
            (
                second,
                200,
                r#"{"StartIndex":0,"Items":[{"Id":"7","Type":"Audio"}],"TotalRecordCount":2}"#,
            ),
            metadata,
            children,
            (
                second,
                200,
                r#"{"StartIndex":1,"Items":[{"Id":"7","Type":"Audio"}],"TotalRecordCount":2}"#,
            ),
            ("GET /Users/user/Items?ParentId=1&Fields=Overview,MediaSources,ProviderIds&StartIndex=0&Limit=2 ", 200, r#"{"Items":[{"Id":"7","Type":"Audio"},{"Id":"7","Type":"Audio"}]}"#),
            ("GET /Users/user/Items/1/SpecialFeatures ", 503, ""),
            ("GET /Items/1/Similar?", 503, ""),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        assert!(client.get_detail(&server, "1").await.is_err());
        let detail = client.get_detail(&server, "1").await.unwrap();
        assert_eq!(
            detail
                .children
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["7", "7"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn collections_require_valid_rows_and_finish_advertised_pages() {
        let path = "GET /Users/user/Items?ParentId=1&";
        let (server, task) = responses(vec![
            (path, 200, "{}"),
            (path, 200, r#"{"Items":null}"#),
            (path, 200, r#"{"Items":[],"TotalRecordCount":1}"#),
            (path, 200, r#"{"Items":[]}"#),
            (
                path,
                200,
                r#"{"Items":[{"Id":"1","Type":"BoxSet"}],"TotalRecordCount":2}"#,
            ),
            (
                path,
                200,
                r#"{"Items":[{"Id":"2","Type":"BoxSet"}],"TotalRecordCount":2}"#,
            ),
            (
                path,
                200,
                r#"{"Items":[{"Id":"1","Type":"BoxSet"},{"Id":"2","Type":"BoxSet"}]}"#,
            ),
        ])
        .await;
        let client = JellyfinClient::new("test".into());
        for _ in 0..3 {
            assert!(client.get_collections(&server, "1").await.is_err());
        }
        assert!(
            client
                .get_collections(&server, "1")
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(client.get_collections(&server, "1").await.unwrap().len(), 2);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn required_children_distinguish_failure_empty_and_recovery() {
        let client = JellyfinClient::new("test".into());
        for body in [
            r#"{"Id":"1","Type":"Season"}"#,
            r#"{"Id":"1","Type":"MusicAlbum"}"#,
            r#"{"Id":"1","Type":"MusicArtist"}"#,
            r#"{"Id":"1","Type":"BoxSet"}"#,
        ] {
            let metadata = ("GET /Users/user/Items/1 ", 200, body);
            let children = "GET /Users/user/Items?ParentId=1&";
            let extras = ("GET /Users/user/Items/1/SpecialFeatures ", 503, "");
            let related = ("GET /Items/1/Similar?", 503, "");
            let (server, task) = responses(vec![
                metadata,
                (children, 503, ""),
                metadata,
                (children, 200, "{}"),
                metadata,
                (children, 200, r#"{"Items":[],"TotalRecordCount":1}"#),
                metadata,
                (children, 200, r#"{"Items":[]}"#),
                extras,
                related,
                metadata,
                (children, 200, r#"{"Items":[{"Id":"2","Type":"Audio"}]}"#),
                extras,
                related,
            ])
            .await;
            assert!(matches!(
                client.get_detail(&server, "1").await,
                Err(CinlumError::Network { .. })
            ));
            assert!(matches!(
                client.get_detail(&server, "1").await,
                Err(CinlumError::Protocol { .. })
            ));
            assert!(client.get_detail(&server, "1").await.is_err());
            assert!(
                client
                    .get_detail(&server, "1")
                    .await
                    .unwrap()
                    .children
                    .is_empty()
            );
            assert_eq!(
                client.get_detail(&server, "1").await.unwrap().children[0].id,
                "2"
            );
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn discovery_includes_late_first_response() {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (found, _) = tokio::join!(JellyfinClient::receive_discovery(&socket), async {
            tokio::time::sleep(Duration::from_millis(350)).await;
            other
                .send_to(
                    br#"{"Address":"http://fixture","Name":"test"}"#,
                    socket.local_addr().unwrap(),
                )
                .await
                .unwrap();
        });
        assert_eq!(found.unwrap().len(), 1);
    }

    #[test]
    fn quick_connect_and_unlabelled_sources_are_validated() {
        for response in [json!({"Secret":"s"}), json!({"Secret":" ","Code":"code"})] {
            assert!(JellyfinClient::quick_connect_state(&response).is_err());
        }
        assert!(JellyfinClient::quick_connect_state(&json!({"Code":"code","Secret":"s"})).is_ok());
        let server:ServerConnection=serde_json::from_value(json!({"id":"fixture","name":"Server","server_type":"Jellyfin","base_url":"http://localhost","alternate_urls":[],"access_token":"fixture","machine_id":"id","is_owned":true,"is_online":true,"profile_id":"default"})).unwrap();
        let partial = parse_jf_versions(
            &server,
            &json!({"MediaSources":[
                {"Id":"narrow","MediaStreams":[{"Type":"Video","Width":1280}]},
                {"Id":"wide","MediaStreams":[{"Type":"Video","Width":3840}]},
                {"Id":"known","MediaStreams":[{"Type":"Video","Height":720}]}
            ]}),
        );
        assert_eq!(
            crate::services::versions::preferred_version(&partial[..2])
                .unwrap()
                .id,
            "wide"
        );
        assert_eq!(
            crate::services::versions::preferred_version(&partial)
                .unwrap()
                .id,
            "known"
        );
        let versions = parse_jf_versions(
            &server,
            &json!({"MediaSources":[
            {"Id":"sd","MediaStreams":[{"Type":"Video","Height":720}]},
            {"Id":"uhd","MediaStreams":[{"Type":"Video","Height":2160}]}]}),
        );
        assert_eq!(
            crate::services::versions::preferred_version(&versions)
                .unwrap()
                .id,
            "uhd"
        );
    }

    #[test]
    fn selected_source_exposes_only_external_subtitles_and_ranks_equal_heights() {
        let server:ServerConnection=serde_json::from_value(json!({"id":"fixture","name":"Server","server_type":"Jellyfin","base_url":"http://localhost/proxy/","alternate_urls":[],"access_token":"a+b","machine_id":"id","is_owned":true,"is_online":true,"profile_id":"default"})).unwrap();
        let data = json!({"Id":"movie", "Type":"Movie", "MediaSources":[
            {"Id":"first","MediaStreams":[{"Type":"Video","Height":1600,"Width":2560}]},
            {"Id":"wide","MediaStreams":[{"Type":"Video","Height":1600,"Width":3840},
                {"Type":"Subtitle","Index":1,"Codec":"srt"},
                {"Type":"Subtitle","Index":3,"Codec":"srt","IsExternal":true}]},
            {"Id":"last","MediaStreams":[{"Type":"Video","Height":1600,"Width":3840}]}
        ]});
        let detail = MediaDetail {
            item: parse_jf_item(&server, &data),
            versions: parse_jf_versions(&server, &data),
            chapters: vec![],
            markers: vec![],
            cast: vec![],
            directors: vec![],
            extras: vec![],
            related: vec![],
            children: vec![],
            tracker_scores: vec![],
        };
        let preferred = crate::services::versions::preferred_version(&detail.versions).unwrap();
        assert_eq!(preferred.id, "wide");
        let client = JellyfinClient::new("fixture".into());
        let session = |id| {
            client
                .build_playback_session(&server, &detail, Some(id), TranscodeQuality::Original)
                .unwrap()
        };
        assert_eq!(session("first").version_id, "first");
        let tracks = session(&preferred.id).subtitle_streams;
        assert_eq!(tracks[0].index, 1);
        assert!(tracks[0].external_url.is_none());
        assert_eq!(
            tracks[1].external_url.as_deref(),
            Some("http://localhost/proxy/Videos/movie/wide/Subtitles/3/Stream.srt?api_key=a%2Bb")
        );
    }

    #[test]
    fn authentication_requires_nonblank_or_stable_endpoint_identity() {
        let id =
            |response: &Value, base: &str, kind| authentication_server_id(response, base, kind);
        let jf = ServerType::Jellyfin;
        for bad in [json!(" "), json!(""), json!(null), json!(5)] {
            assert!(id(&json!({"ServerId":bad}), "http://fixture", jf).is_err());
        }
        let missing = json!({});
        let first = id(&missing, "http://fixture/a", jf).unwrap();
        assert_eq!(first, id(&missing, "http://FIXTURE:80/a/", jf).unwrap());
        assert_ne!(first, id(&missing, "http://fixture/b", jf).unwrap());
        assert_ne!(
            first,
            id(&missing, "http://fixture/a", ServerType::Emby).unwrap()
        );
        assert_eq!(
            id(&json!({"ServerId":"stable"}), "http://fixture", jf).unwrap(),
            "stable"
        );
    }

    #[test]
    fn authentication_requires_token_and_user_identity() {
        for response in [
            json!({}),
            json!({"AccessToken": "", "User": {"Id": "user"}}),
            json!({"AccessToken": " \t", "User": {"Id": "user"}}),
            json!({"AccessToken": "token"}),
            json!({"AccessToken": "token", "User": {"Id": " "}}),
        ] {
            assert!(authentication_credentials(&response).is_err());
        }
        assert_eq!(
            authentication_credentials(&json!({"AccessToken": "token", "User": {"Id": "user"}}))
                .unwrap(),
            ("token".into(), "user".into())
        );
    }
}
