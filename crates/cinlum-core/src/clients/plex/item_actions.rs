//! Item-scoped operations for the desktop card menu. Only typed actions cross
//! the engine boundary. IDs from lists are validated again before a write.
use super::{PlexClient, history_page, plex_container_rows, urlencoding};
use crate::error::{CinlumError, Result};
use crate::models::{
    CatalogItem, CatalogSource, MediaItem, MediaType, ProgressOwner, ServerConnection, ServerType,
};
use crate::storage::Storage;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Shared metadata invalidation does not grant permission to write.
#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum MetadataScope {
    Machine(String),
    Connection(ProgressOwner),
}

impl MetadataScope {
    pub fn for_server(server: &ServerConnection) -> Self {
        if server.machine_id.trim().is_empty() {
            Self::Connection(server.into())
        } else {
            Self::Machine(server.machine_id.clone())
        }
    }

    pub(crate) fn item_key(&self, id: &str) -> String {
        let bytes = serde_json::to_vec(&(self, id)).expect("serializable Plex metadata identity");
        crate::encoding::hex_lower(&Sha256::digest(bytes))
    }
}

/// A retained card needs fresh metadata. For an uncertain write the new
/// association must also match the requested GUID. An unmatch has no target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogCheck {
    FreshLookup,
    AwaitingMatch(String),
    AwaitingUnmatch,
}

impl CatalogCheck {
    pub fn allows(&self, guid: Option<&str>) -> bool {
        match self {
            Self::FreshLookup => true,
            Self::AwaitingMatch(expected) => guid.is_some_and(|id| guid_digest(id) == *expected),
            Self::AwaitingUnmatch => false,
        }
    }
}

/// Capture before resolving a local movie or show. A second confirmed
/// match still has a distinct attempt even though both say FreshLookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchlistAssociation {
    pub(crate) owner: ProgressOwner,
    pub(crate) item_id: String,
    pub(crate) key: String,
    pub(crate) revision: Option<(i64, CatalogCheck)>,
    pub(crate) member: String,
}

impl WatchlistAssociation {
    /// Opaque in-memory key, independent of which member currently owns Explore.
    pub fn member(&self) -> &str {
        &self.member
    }

    pub fn needs_lookup(&self) -> bool {
        self.revision.is_some()
    }

    pub fn allows(&self, item: &crate::models::MediaItem) -> bool {
        item.server_id == self.owner.server_id
            && item.id == self.item_id
            && self
                .revision
                .as_ref()
                .is_none_or(|(_, check)| check.allows(item.external_ids.plex_guid.as_deref()))
    }
}

/// Use identical evidence when choosing a Discover title and when rechecking
/// it against a fresh server overview at submission.
pub fn matches_watchlist_target(item: &MediaItem, target: &CatalogItem) -> bool {
    if target.source != CatalogSource::PlexDiscover
        || target.media_type != item.media_type
        || target.id.is_empty()
    {
        return false;
    }
    let prefix = match item.media_type {
        MediaType::Movie => "plex://movie/",
        MediaType::Show => "plex://show/",
        _ => return false,
    };
    let ids = &item.external_ids;
    if let Some(guid) = ids
        .plex_guid
        .as_deref()
        .filter(|guid| guid.starts_with("plex://"))
    {
        return guid.strip_prefix(prefix) == Some(target.id.as_str());
    }
    // A legacy or missing GUID needs an explicit shared identifier and
    // no conflicting ones. A title/year match alone is insufficient.
    let other = &target.external_ids;
    let legacy = crate::services::versions::legacy_imdb_id(item);
    (legacy.is_some() && legacy == other.imdb.as_deref()
        || [
            (&ids.imdb, &other.imdb),
            (&ids.tmdb, &other.tmdb),
            (&ids.tvdb, &other.tvdb),
        ]
        .iter()
        .any(|(x, y)| x.as_ref().is_some_and(|id| !id.trim().is_empty()) && x == y))
        && crate::services::versions::matches_title(
            target.media_type,
            other,
            &target.title,
            target.year,
            item,
        )
}

fn guid_digest(guid: &str) -> String {
    crate::encoding::hex_lower(&Sha256::digest(guid.as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Dismiss,
    Refresh,
    Analyze,
    Matches,
    OptimizationProfiles,
    Optimize {
        profile: String,
        title: String,
        playlist: String,
        tag: String,
        section: String,
    },
    Match {
        guid: String,
        name: String,
    },
    Unmatch,
    History,
    Lists,
    AddToPlaylist(String),
    AddToCollection(String),
}

pub enum Outcome {
    Updated,
    MatchRejected(u16),
    Choices {
        items: Vec<(String, Action)>,
        collections_unavailable: bool,
    },
    History(Vec<(i64, String)>),
}

fn invalid() -> CinlumError {
    CinlumError::InvalidInput {
        message: "Invalid Plex item or destination.".into(),
    }
}

fn key(id: &str) -> Result<&str> {
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
        return Err(invalid());
    }
    Ok(id)
}

impl Action {
    pub fn changes_metadata(&self) -> bool {
        matches!(
            self,
            Self::Match { .. } | Self::Unmatch | Self::Refresh | Self::Analyze
        )
    }

    fn check(&self, server: &ServerConnection) -> Result<()> {
        if server.server_type != ServerType::Plex
            || (!server.is_owned
                && !matches!(self, Self::Dismiss | Self::Lists | Self::AddToPlaylist(_)))
        {
            return Err(CinlumError::Auth {
                message: "This action requires the Plex server owner.".into(),
            });
        }
        Ok(())
    }

    fn write_path(&self, machine: &str, id: &str) -> Result<String> {
        let base = format!("/library/metadata/{}", key(id)?);
        Ok(match self {
            Self::Optimize {
                playlist,
                tag,
                title,
                section,
                ..
            } => {
                let uri = if section.is_empty() {
                    format!(
                        "library:///directory/{}",
                        urlencoding(&format!("{base}/children"))
                    )
                } else {
                    if !section
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                    {
                        return Err(invalid());
                    }
                    format!("library://{section}/item/{}", urlencoding(&base))
                };
                let params = url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs([
                        ("Item[type]", "42"),
                        ("Item[title]", title.as_str()),
                        ("Item[target]", ""),
                        ("Item[targetTagID]", key(tag)?),
                        ("Item[locationID]", "-1"),
                        ("Item[Location][uri]", uri.as_str()),
                        ("Item[Policy][scope]", "all"),
                        ("Item[Policy][value]", "0"),
                        ("Item[Policy][unwatched]", "0"),
                    ])
                    .finish();
                format!("/playlists/{}/items?{params}", key(playlist)?)
            }
            Self::Dismiss => format!("/actions/removeFromContinueWatching?ratingKey={id}"),
            Self::Refresh => format!("{base}/refresh"),
            Self::Analyze => format!("{base}/analyze"),
            Self::Unmatch => format!("{base}/unmatch"),
            Self::Match { guid, name } if !guid.is_empty() && !name.is_empty() => format!(
                "{base}/match?guid={}&name={}",
                urlencoding(guid),
                urlencoding(name)
            ),
            Self::AddToPlaylist(list) | Self::AddToCollection(list) => {
                if machine.is_empty()
                    || !machine
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                {
                    return Err(invalid());
                }
                let path = if matches!(self, Self::AddToPlaylist(_)) {
                    "playlists"
                } else {
                    "library/collections"
                };
                let uri = format!("server://{machine}/com.plexapp.plugins.library{base}");
                format!("/{path}/{}/items?uri={}", key(list)?, urlencoding(&uri))
            }
            _ => return Err(invalid()),
        })
    }
}

fn optimization_playlist(rows: &[Value]) -> Result<&str> {
    let [job] = rows else {
        return Err(invalid());
    };
    // Some server versions ignore unknown filters. An ordinary playlist
    // must never become the destination of a background-processing job.
    if job["playlistType"] != "backgroundProcessing" {
        return Err(invalid());
    }
    key(job["ratingKey"].as_str().ok_or_else(invalid)?)
}

fn choices(rows: Vec<Value>, collection: bool) -> Vec<(String, Action)> {
    rows.into_iter()
        .filter_map(|row| {
            if super::plex_flag(&row["smart"]) || (!collection && row["playlistType"] != "video") {
                return None;
            }
            let id = key(row["ratingKey"].as_str()?).ok()?.to_string();
            let name = row["title"].as_str()?;
            Some(if collection {
                (format!("Collection · {name}"), Action::AddToCollection(id))
            } else {
                (format!("Playlist · {name}"), Action::AddToPlaylist(id))
            })
        })
        .collect()
}

fn list_choices(
    mut items: Vec<(String, Action)>,
    collections: Result<Vec<(String, Action)>>,
) -> Outcome {
    let collections_unavailable = collections.is_err();
    if let Ok(choices) = collections {
        items.extend(choices);
    }
    Outcome::Choices {
        items,
        collections_unavailable,
    }
}

impl PlexClient {
    async fn collection_choices(
        &self,
        server: &ServerConnection,
        path: &str,
        id: &str,
    ) -> Result<Vec<(String, Action)>> {
        let detail = self.get_json(server, path).await?;
        let info = &detail["MediaContainer"];
        let item = &info["Metadata"][0];
        if item["ratingKey"] != id {
            return Err(invalid());
        }
        let Some(section) = item["librarySectionID"]
            .as_u64()
            .or_else(|| info["librarySectionID"].as_u64())
        else {
            return Ok(vec![]);
        };
        let json = self
            .get_json(server, &format!("/library/sections/{section}/collections"))
            .await?;
        let mut rows = plex_container_rows(json, "Metadata")?;
        rows.retain(|row| row["subtype"] == item["type"]);
        Ok(choices(rows, true))
    }

    pub(crate) async fn item_action(
        &self,
        server: &ServerConnection,
        id: &str,
        action: Action,
        storage: &Storage,
    ) -> Result<Outcome> {
        action.check(server)?;
        let path = format!("/library/metadata/{}", key(id)?);
        match action {
            Action::OptimizationProfiles => {
                // Plex stores optimizations in a special background-processing
                // playlist. Never use a regular user playlist as a fallback.
                let (jobs, tags, detail) = tokio::try_join!(
                    self.get_json(server, "/playlists?type=42"),
                    self.get_json(server, "/library/tags?type=42"),
                    self.get_json(server, &path)
                )?;
                let jobs = plex_container_rows(jobs, "Metadata")?;
                let playlist = optimization_playlist(&jobs)?;
                let info = &detail["MediaContainer"];
                let item = &info["Metadata"][0];
                if item["ratingKey"] != id {
                    return Err(invalid());
                }
                let title = item["title"].as_str().ok_or_else(invalid)?;
                let section = match item["type"].as_str() {
                    Some("show" | "season") => "",
                    Some("movie" | "episode") => item["librarySectionUUID"]
                        .as_str()
                        .or_else(|| info["librarySectionUUID"].as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?,
                    _ => return Err(invalid()),
                };
                let profiles = plex_container_rows(tags, "Tag")?
                    .into_iter()
                    .filter_map(|row| {
                        let profile = row["tag"].as_str()?.to_owned();
                        let tag = row["id"]
                            .as_u64()
                            .map(|n| n.to_string())
                            .or_else(|| row["id"].as_str().map(str::to_owned))?;
                        key(&tag).ok()?;
                        Some((
                            profile.clone(),
                            Action::Optimize {
                                profile,
                                title: title.to_owned(),
                                playlist: playlist.into(),
                                tag,
                                section: section.into(),
                            },
                        ))
                    })
                    .collect();
                Ok(Outcome::Choices {
                    items: profiles,
                    collections_unavailable: false,
                })
            }
            Action::History => {
                let history = format!(
                    "/status/sessions/history/all?metadataItemID={id}&sort=viewedAt:desc&X-Plex-Container-Size=100"
                );
                let json = self.get_json(server, &history).await?;
                let (rows, _) = history_page(json)?;
                let entries = rows
                    .iter()
                    .filter(|row| row["ratingKey"] == id)
                    .filter_map(|row| {
                        let account = row["accountID"].as_i64()?;
                        Some((row["viewedAt"].as_i64()?, format!("User #{account}")))
                    })
                    .collect();
                Ok(Outcome::History(entries))
            }
            Action::Matches => {
                let json = self
                    .get_json(server, &format!("{path}/matches?manual=1"))
                    .await?;
                let rows = plex_container_rows(json, "SearchResult")?;
                Ok(Outcome::Choices {
                    collections_unavailable: false,
                    items: rows
                        .into_iter()
                        .filter_map(|row| {
                            let name = row["name"].as_str()?.to_string();
                            let guid = row["guid"].as_str()?.to_string();
                            let label = match row["year"].as_i64() {
                                Some(y) => format!("{name} ({y})"),
                                None => name.clone(),
                            };
                            Some((label, Action::Match { guid, name }))
                        })
                        .collect(),
                })
            }
            Action::Lists => {
                let rows = plex_container_rows(
                    self.get_json(server, "/playlists?playlistType=video&smart=0")
                        .await?,
                    "Metadata",
                )?;
                let playlists = choices(rows, false);
                let collections = if server.is_owned {
                    self.collection_choices(server, &path, id).await
                } else {
                    Ok(vec![])
                };
                Ok(list_choices(playlists, collections))
            }
            action => {
                let suffix = action.write_path(&server.machine_id, id)?;
                let route = self.server_write_base(server).await?;
                if let Action::Optimize { playlist, .. } = &action {
                    let jobs = self
                        .request_json_at(server, &route.base, "/playlists?type=42")
                        .await?
                        .json()
                        .await?;
                    let rows = plex_container_rows(jobs, "Metadata")?;
                    if optimization_playlist(&rows)? != playlist {
                        return Err(invalid());
                    }
                }
                let request = self
                    .write_http
                    .put(format!("{}{suffix}", route.base.trim_end_matches('/')))
                    .body("")
                    .headers(self.base_headers(Some(&server.access_token)))
                    .build()?;
                // Commit the guard before dispatch. A crash, transport error,
                // redirect or temporary refusal leaves it intact for restart.
                let begin = |expected: Option<&str>| {
                    storage.begin_plex_match(&MetadataScope::for_server(server), id, expected)
                };
                let attempt = match &action {
                    Action::Match { guid, .. } => Some(begin(Some(&guid_digest(guid)))?),
                    Action::Unmatch => Some(begin(None)?),
                    _ => None,
                };
                let response = self.write_http.execute(request).await;
                if let (Some(attempt), Ok(reply)) = (attempt, &response)
                    && crate::clients::http_policy::write_rejected(reply.status())
                {
                    if let Err(error) = storage.reject_plex_match(attempt) {
                        tracing::warn!(%error, "Could not record the rejected Plex match");
                    }
                    return Ok(Outcome::MatchRejected(reply.status().as_u16()));
                }
                let result = match response {
                    Ok(reply)
                        if attempt.is_some() && reply.status() == reqwest::StatusCode::ACCEPTED =>
                    {
                        Err(CinlumError::Protocol {
                            message: "Plex is still processing the metadata change.".into(),
                        })
                    }
                    Ok(reply) => Self::require_success(reply),
                    Err(error) => Err(error.into()),
                };
                // The pre-dispatch guard survives a failed transaction. Keep
                // the provider result so the engine still expires stale pages
                // and callers do not retry an already successful write.
                if let Some(attempt) = attempt
                    && let Err(error) = storage.finish_plex_match(attempt, result.is_ok())
                {
                    tracing::warn!(%error, "Could not finalize the Plex match check");
                }
                result?;
                Ok(Outcome::Updated)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_users_can_edit_their_own_lists_but_not_the_library() {
        let mut server: ServerConnection = serde_json::from_value(serde_json::json!({
            "server_type":"Plex","id":"p","machine_id":"host","name":"Server",
            "access_token":"","base_url":"","alternate_urls":[], "is_online":true,
            "profile_id":"guest","is_owned":false
        }))
        .unwrap();
        for action in [
            Action::Refresh,
            Action::Analyze,
            Action::Unmatch,
            Action::OptimizationProfiles,
            Action::History,
            Action::Matches,
            Action::AddToCollection("4".into()),
        ] {
            assert!(action.check(&server).is_err());
        }
        assert!(Action::Dismiss.check(&server).is_ok());
        assert!(Action::AddToPlaylist("2".into()).check(&server).is_ok());
        server.is_owned = true;
        assert!(Action::Analyze.check(&server).is_ok());
        server.server_type = ServerType::Jellyfin;
        assert!(Action::Dismiss.check(&server).is_err());
    }

    #[test]
    fn plex_item_operations_are_scoped_to_library_ids_and_encoded() {
        assert_eq!(
            Action::Dismiss.write_path("a", "57").unwrap(),
            "/actions/removeFromContinueWatching?ratingKey=57"
        );
        for (op, verb) in [
            (Action::Refresh, "refresh"),
            (Action::Analyze, "analyze"),
            (Action::Unmatch, "unmatch"),
        ] {
            assert_eq!(
                op.write_path("a", "1").unwrap(),
                format!("/library/metadata/1/{verb}")
            );
            assert!(op.write_path("a", "1/2").is_err());
        }
        let path = Action::Match {
            guid: "plex://movie/42".into(),
            name: "A & B".into(),
        }
        .write_path("a", "1")
        .unwrap();
        assert_eq!(
            path,
            "/library/metadata/1/match?guid=plex%3A%2F%2Fmovie%2F42&name=A+%26+B"
        );
        assert!(
            Action::AddToPlaylist("1?".into())
                .write_path("a", "2")
                .is_err()
        );
        assert_eq!(
            Action::AddToCollection("4".into())
                .write_path("abc", "1")
                .unwrap(),
            "/library/collections/4/items?uri=server%3A%2F%2Fabc%2Fcom.plexapp.plugins.library%2Flibrary%2Fmetadata%2F1"
        );
    }
    #[test]
    fn optimization_rejects_regular_or_ambiguous_playlists() {
        let job = serde_json::json!({"ratingKey":"4","playlistType":"backgroundProcessing"});
        let normal = serde_json::json!({"ratingKey":"2","playlistType":"video"});
        assert_eq!(
            optimization_playlist(std::slice::from_ref(&job)).unwrap(),
            "4"
        );
        assert!(optimization_playlist(std::slice::from_ref(&normal)).is_err());
        assert!(optimization_playlist(&[job, normal]).is_err());
        assert!(optimization_playlist(&[]).is_err());
        assert!(optimization_playlist(&[serde_json::json!({"ratingKey":"4"})]).is_err());
        assert!(
            optimization_playlist(&[serde_json::json!({"ratingKey":"4","playlistType":"unknown"})])
                .is_err()
        );
    }

    #[test]
    fn playlist_choices_survive_collection_failure() {
        let playlists = vec![("Films".into(), Action::AddToPlaylist("12".into()))];
        let Outcome::Choices {
            items,
            collections_unavailable,
        } = list_choices(playlists.clone(), Err(invalid()))
        else {
            panic!()
        };
        assert_eq!(items, playlists);
        assert!(collections_unavailable);
        let Outcome::Choices {
            items,
            collections_unavailable,
        } = list_choices(
            playlists,
            Ok(vec![(
                "Favorites".into(),
                Action::AddToCollection("4".into()),
            )]),
        )
        else {
            panic!()
        };
        assert_eq!(items.len(), 2);
        assert!(!collections_unavailable);
    }

    #[test]
    fn optimization_targets_the_item_not_the_database() {
        let job = Action::Optimize {
            profile: "Mobile".into(),
            title: "One & Two".into(),
            playlist: "7".into(),
            tag: "5".into(),
            section: "films-001".into(),
        };
        let path = job.write_path("server", "123").unwrap();
        let (endpoint, query) = path.split_once('?').unwrap();
        assert_eq!(endpoint, "/playlists/7/items");
        let fields = url::form_urlencoded::parse(query.as_bytes())
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(fields["Item[title]"], "One & Two");
        assert_eq!(fields["Item[targetTagID]"], "5");
        assert_eq!(
            fields["Item[Location][uri]"],
            "library://films-001/item/%2Flibrary%2Fmetadata%2F123"
        );
    }

    #[test]
    fn smart_playlists_and_collections_are_never_editable() {
        use serde_json::json;
        for collection in [false, true] {
            for (smart, editable) in [
                (json!(true), false),
                (json!(1), false),
                (json!("1"), false),
                (json!(false), true),
                (json!(0), true),
                (json!("0"), true),
            ] {
                let row = json!({
                    "ratingKey":"7","title":"Films","playlistType":"video","smart":smart
                });
                assert_eq!(
                    !choices(vec![row], collection).is_empty(),
                    editable,
                    "{smart}"
                );
            }
        }
    }

    #[test]
    fn only_editable_video_playlists_are_offered() {
        let rows = serde_json::json!([
            {"ratingKey":"1","title":"Music","playlistType":"audio"},
            {"ratingKey":"2","title":"Dynamic","playlistType":"video","smart":true},
            {"ratingKey":"3","title":"Films","playlistType":"video","smart":false}
        ]);
        assert_eq!(
            choices(rows.as_array().unwrap().clone(), false),
            vec![("Playlist · Films".into(), Action::AddToPlaylist("3".into()))]
        );
    }
}
