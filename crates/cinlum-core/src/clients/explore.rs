use crate::clients::plex::urlencoding;
use crate::error::Result;
use crate::models::*;
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Duration;

pub struct ExploreClient {
    http: Client,
    write_http: Client,
    watchlist_base: String,
}

impl AppSettings {
    // All Seerr consumers use the same local, endpoint-specific permission.
    pub(crate) fn seerr_connection(&self) -> Result<Option<(&str, &str)>> {
        let Some((base, key)) = self.seerr_url.as_deref().zip(self.seerr_api_key.as_deref()) else {
            return Ok(None);
        };
        let base = base.trim();
        if base.is_empty() || key.trim().is_empty() {
            return Ok(None);
        }
        let invalid = || crate::error::CinlumError::InvalidInput {
            message: "Enter the Seerr address including http:// or https:// and any proxy path."
                .into(),
        };
        let url = url::Url::parse(base).map_err(|_| invalid())?;
        if url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        match url.scheme() {
            "https" => {}
            "http" if self.seerr_http_allowed_url.as_deref() == Some(base) => {}
            "http" => return Err(crate::error::CinlumError::InvalidInput {
                message: "Use HTTPS or explicitly allow unencrypted HTTP for this Seerr address in Services.".into()
            }),
            _ => return Err(invalid()),
        }
        Ok(Some((base, key)))
    }
}

impl ExploreResult {
    fn add(
        &mut self,
        id: &str,
        title: &str,
        source: CatalogSource,
        result: Result<Vec<CatalogItem>>,
    ) {
        self.configured = true;
        match result {
            Ok(items) if !items.is_empty() => self.rows.push(CatalogRow {
                id: id.into(),
                title: title.into(),
                source,
                items,
            }),
            Ok(_) => {}
            Err(_) => self.failed_row_ids.push(id.into()),
        }
    }
}

impl ExploreClient {
    pub fn new() -> Self {
        let (http, write_http) = super::http_policy::provider_clients(|| {
            Client::builder().timeout(Duration::from_secs(15))
        });
        Self {
            http,
            write_http,
            watchlist_base: "https://discover.provider.plex.tv".into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_watchlist_base(base: String) -> Self {
        Self {
            watchlist_base: base,
            ..Self::new()
        }
    }

    pub async fn get_explore_result(
        &self,
        settings: &AppSettings,
        plex_token: Option<&str>,
    ) -> ExploreResult {
        let plex = async {
            let token = plex_token?;
            Some(tokio::join!(
                self.plex_discover_watchlist(token),
                self.plex_discover_trending(token)
            ))
        };
        let seerr = async {
            match settings.seerr_connection() {
                Ok(Some((url, key))) => Some(self.seerr_trending(url, key).await),
                Ok(None) => None,
                Err(err) => Some(Err(err)),
            }
        };
        let trakt = async {
            let id = settings
                .trakt_client_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some(
                self.trakt_trending(id, settings.trakt_token.as_deref())
                    .await,
            )
        };
        let anilist = async {
            let token = settings
                .anilist_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some(self.anilist_trending(token).await)
        };
        let (plex, seerr, trakt, anilist) = tokio::join!(plex, seerr, trakt, anilist);
        let mut feeds = ExploreResult::default();
        if let Some((watchlist, trending)) = plex {
            feeds.add(
                "plex-watchlist",
                "Plex Watchlist",
                CatalogSource::PlexDiscover,
                watchlist,
            );
            feeds.add(
                "plex-trending",
                "Trending on Plex Discover",
                CatalogSource::PlexDiscover,
                trending,
            );
        }
        for (id, title, source, result) in [
            (
                "seerr-trending",
                "Trending on Seerr",
                CatalogSource::Seerr,
                seerr,
            ),
            (
                "trakt-trending",
                "Trending on Trakt",
                CatalogSource::Trakt,
                trakt,
            ),
            (
                "anilist-trending",
                "Trending on AniList",
                CatalogSource::AniList,
                anilist,
            ),
        ] {
            if let Some(result) = result {
                feeds.add(id, title, source, result);
            }
        }
        feeds
    }

    pub(crate) async fn plex_discover_watchlist(&self, token: &str) -> Result<Vec<CatalogItem>> {
        tokio::time::timeout(
            Duration::from_secs(30),
            self.plex_catalog_feed(
                token,
                &format!("{}/library/sections/watchlist/all", self.watchlist_base),
                true,
            ),
        )
        .await
        .map_err(|_| crate::error::CinlumError::Network {
            message: "Plex Watchlist refresh timed out.".into(),
        })?
    }

    async fn plex_discover_trending(&self, token: &str) -> Result<Vec<CatalogItem>> {
        self.plex_catalog_feed(
            token,
            &format!(
                "{}/hubs/sections/home/trending?count=25",
                self.watchlist_base
            ),
            false,
        )
        .await
    }

    async fn plex_catalog_feed(
        &self,
        token: &str,
        url: &str,
        watchlist: bool,
    ) -> Result<Vec<CatalogItem>> {
        let incomplete = || crate::error::CinlumError::Protocol {
            message: "Plex returned an incomplete or changing catalog. Please refresh.".into(),
        };
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut total = None;
        loop {
            let start = items.len() as u64;
            let request = if watchlist {
                self.http.get(format!(
                    "{url}?X-Plex-Container-Start={start}&X-Plex-Container-Size=100"
                ))
            } else {
                self.http.get(url)
            };
            let response: Value = request
                .header("Accept", "application/json")
                .header("X-Plex-Token", token)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let container = &response["MediaContainer"];
            let page = match container.get("Metadata") {
                Some(Value::Array(page)) => page.as_slice(),
                None if container["size"].as_u64() == Some(0) => &[],
                _ => return Err(incomplete()),
            };
            if !watchlist {
                return Ok(page
                    .iter()
                    .map(|m| parse_plex_catalog(m, token, false))
                    .collect());
            }
            let count = |key| {
                container
                    .get(key)
                    .map(|v| v.as_u64().ok_or_else(incomplete))
                    .transpose()
            };
            if count("offset")?.is_some_and(|offset| offset != start)
                || count("size")?.is_some_and(|size| size != page.len() as u64)
            {
                return Err(incomplete());
            }
            if let Some(count) = count("totalSize")? {
                if total.is_some_and(|previous| previous != count) {
                    return Err(incomplete());
                }
                total = Some(count);
            }
            for metadata in page {
                let item = parse_plex_catalog(metadata, token, true);
                if item.id.trim().is_empty() || !seen.insert(item.id.clone()) {
                    return Err(incomplete());
                }
                items.push(item);
            }
            // Short pages can reflect a server cap. Without a total, require
            // an empty response before clearing any saved indicators.
            if let Some(count) = total {
                if items.len() as u64 == count {
                    return Ok(items);
                }
                if items.len() as u64 > count || page.is_empty() {
                    return Err(incomplete());
                }
            } else if page.is_empty() {
                return Ok(items);
            }
        }
    }

    async fn seerr_trending(&self, base_url: &str, api_key: &str) -> Result<Vec<CatalogItem>> {
        let url = format!(
            "{}/api/v1/discover/trending",
            base_url.trim_end_matches('/')
        );
        let resp: Value = self
            .http
            .get(&url)
            .header("X-Api-Key", api_key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if !resp["results"].is_array() {
            return Err(crate::error::CinlumError::Protocol {
                message: "Invalid Seerr catalog response.".into(),
            });
        }
        Ok(parse_seerr_results(&resp))
    }

    pub async fn seerr_search(
        &self,
        settings: &AppSettings,
        query: &str,
    ) -> Result<Vec<CatalogItem>> {
        let Some((base_url, api_key)) = settings.seerr_connection()? else {
            return Ok(vec![]);
        };
        let url = format!(
            "{}/api/v1/search?query={}",
            base_url.trim_end_matches('/'),
            urlencoding(query)
        );
        let resp: Value = self
            .http
            .get(&url)
            .header("X-Api-Key", api_key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if !resp["results"].is_array() {
            return Err(crate::error::CinlumError::Protocol {
                message: "Invalid Seerr catalog response.".into(),
            });
        }
        Ok(parse_seerr_results(&resp))
    }

    pub async fn seerr_request(
        &self,
        settings: &AppSettings,
        payload: &SeerrRequestPayload,
    ) -> Result<()> {
        let (base_url, api_key) = settings.seerr_connection()?.ok_or_else(|| {
            crate::error::CinlumError::InvalidInput {
                message: "Configure the Seerr URL and API key in Services.".into(),
            }
        })?;
        let url = format!("{}/api/v1/request", base_url.trim_end_matches('/'));
        let media_type = match payload.media_type {
            MediaType::Movie => "movie",
            MediaType::Show => "tv",
            _ => {
                return Err(crate::error::CinlumError::InvalidInput {
                    message: "Seerr requests must be for a movie or show.".into(),
                });
            }
        };
        let mut body = json!({
            "mediaType": media_type,
            "mediaId": payload.tmdb_id,
            "is4k": payload.is_4k,
        });
        if media_type == "tv" {
            if payload.seasons.is_empty() {
                return Err(crate::error::CinlumError::InvalidInput {
                    message: "Select at least one season to request.".into(),
                });
            }
            body["seasons"] = json!(payload.seasons);
        }
        if let Some(s) = payload.server_id {
            body["serverId"] = json!(s);
        }
        if let Some(p) = payload.profile_id {
            body["profileId"] = json!(p);
        }
        if let Some(r) = &payload.root_folder {
            body["rootFolder"] = json!(r);
        }
        let response = self
            .write_http
            .post(&url)
            .header("X-Api-Key", api_key)
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
        require_request_created(response.status())
    }

    fn trakt_request(&self, id: &str, token: Option<&str>) -> reqwest::RequestBuilder {
        let request = self
            .http
            .get("https://api.trakt.tv/movies/trending?extended=full&limit=20")
            .header("trakt-api-key", id)
            .header("trakt-api-version", "2");
        match token.map(str::trim).filter(|token| !token.is_empty()) {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    async fn trakt_trending(&self, id: &str, token: Option<&str>) -> Result<Vec<CatalogItem>> {
        let resp: Value = self
            .trakt_request(id, token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if !resp.is_array() {
            return Err(crate::error::CinlumError::Protocol {
                message: "Invalid Trakt catalog response.".into(),
            });
        }
        Ok(resp
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|entry| {
                        let m = &entry["movie"];
                        CatalogItem {
                            id: m["ids"]["trakt"].as_i64().unwrap_or(0).to_string(),
                            source: CatalogSource::Trakt,
                            media_type: MediaType::Movie,
                            title: m["title"].as_str().unwrap_or("").to_string(),
                            year: m["year"].as_i64().map(|n| n as i32),
                            summary: m["overview"].as_str().map(|s| s.to_string()),
                            poster_url: None,
                            backdrop_url: None,
                            rating: m["rating"].as_f64(),
                            external_ids: ExternalIds {
                                tmdb: m["ids"]["tmdb"].as_i64().map(|n| n.to_string()),
                                tvdb: m["ids"]["tvdb"].as_i64().map(|n| n.to_string()),
                                imdb: m["ids"]["imdb"].as_str().map(|s| s.to_string()),
                                plex_guid: None,
                            },
                            in_watchlist: false,
                            seerr_status: None,
                            matched_local_items: vec![],
                        }
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn anilist_trending(&self, token: &str) -> Result<Vec<CatalogItem>> {
        let query = r#"
        query {
          Page(page: 1, perPage: 20) {
            media(sort: TRENDING_DESC, type: ANIME) {
              id
              format
              title { romaji english }
              seasonYear
              description
              averageScore
              coverImage { large }
              bannerImage
            }
          }
        }"#;
        let resp: Value = self
            .http
            .post("https://graphql.anilist.co")
            .header("Authorization", format!("Bearer {}", token))
            .json(&json!({ "query": query }))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        if !resp["data"]["Page"]["media"].is_array() {
            return Err(crate::error::CinlumError::Protocol {
                message: "Invalid AniList catalog response.".into(),
            });
        }
        Ok(Self::parse_anilist(&resp))
    }

    fn parse_anilist(resp: &Value) -> Vec<CatalogItem> {
        resp["data"]["Page"]["media"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|m| CatalogItem {
                        id: m["id"].as_i64().unwrap_or(0).to_string(),
                        source: CatalogSource::AniList,
                        media_type: if m["format"] == "MOVIE" {
                            MediaType::Movie
                        } else {
                            MediaType::Show
                        },
                        title: m["title"]["english"]
                            .as_str()
                            .or_else(|| m["title"]["romaji"].as_str())
                            .unwrap_or("Anime")
                            .to_string(),
                        year: m["seasonYear"].as_i64().map(|n| n as i32),
                        summary: m["description"].as_str().map(|s| s.to_string()),
                        poster_url: m["coverImage"]["large"].as_str().map(|s| s.to_string()),
                        backdrop_url: m["bannerImage"].as_str().map(|s| s.to_string()),
                        rating: m["averageScore"].as_f64().map(|s| s / 10.0),
                        external_ids: ExternalIds {
                            tmdb: None,
                            tvdb: None,
                            imdb: None,
                            plex_guid: None,
                        },
                        in_watchlist: false,
                        seerr_status: None,
                        matched_local_items: vec![],
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub async fn fetch_mdblist_scores(
        &self,
        api_key: &str,
        imdb_id: &str,
    ) -> Result<Vec<TrackerScore>> {
        let url = format!(
            "https://mdblist.com/api/?apikey={}&i={}",
            urlencoding(api_key),
            urlencoding(imdb_id)
        );
        let resp: Value = self
            .http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        let mut scores = Vec::new();
        if let Some(ratings) = resp["ratings"].as_array() {
            for r in ratings {
                let source = r["source"].as_str().unwrap_or("").to_string();
                let value = match &r["value"] {
                    Value::Number(n) => n.to_string(),
                    Value::String(s) => s.clone(),
                    _ => continue,
                };
                scores.push(TrackerScore {
                    source,
                    value,
                    normalized_percent: r["score"].as_i64().map(|n| n as i32),
                    url: r["url"].as_str().map(|s| s.to_string()),
                });
            }
        }
        Ok(scores)
    }

    pub async fn toggle_plex_watchlist(
        &self,
        plex_token: &str,
        rating_key: &str,
        add: bool,
    ) -> Result<()> {
        self.toggle_plex_watchlist_at(&self.watchlist_base, plex_token, rating_key, add)
            .await
    }

    async fn toggle_plex_watchlist_at(
        &self,
        base: &str,
        plex_token: &str,
        rating_key: &str,
        add: bool,
    ) -> Result<()> {
        let action = if add {
            "addToWatchlist"
        } else {
            "removeFromWatchlist"
        };
        let url = format!(
            "{base}/actions/{}?ratingKey={}",
            action,
            urlencoding(rating_key)
        );
        let response = self
            .write_http
            .put(&url)
            .header("X-Plex-Token", plex_token)
            .send()
            .await?
            .error_for_status()?;
        if !response.status().is_success() {
            return Err(crate::error::CinlumError::Protocol {
                message: "Plex did not confirm the watchlist update.".into(),
            });
        }
        Ok(())
    }
}

impl Default for ExploreClient {
    fn default() -> Self {
        Self::new()
    }
}

fn require_request_created(status: reqwest::StatusCode) -> Result<()> {
    match status {
        reqwest::StatusCode::CREATED => Ok(()),
        reqwest::StatusCode::ACCEPTED => Err(crate::error::CinlumError::Protocol {
            message:
                "No new request was created. The selection may already be available or requested."
                    .into(),
        }),
        _ => Err(crate::error::CinlumError::Protocol {
            message: "Seerr did not confirm request creation.".into(),
        }),
    }
}

fn seerr_title(value: &Value) -> Option<&str> {
    ["title", "name"]
        .into_iter()
        .filter_map(|field| value[field].as_str())
        .find(|text| !text.trim().is_empty())
}

fn parse_seerr_results(resp: &Value) -> Vec<CatalogItem> {
    resp["results"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|r| {
                    matches!(
                        r["mediaType"].as_str().or(r["media_type"].as_str()),
                        Some("movie" | "tv")
                    ) && r["id"].as_i64().is_some_and(|id| id > 0)
                })
                .map(|r| {
                    let is_tv = r["mediaType"].as_str().or(r["media_type"].as_str()) == Some("tv");
                    let poster = r["posterPath"]
                        .as_str()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .map(|p| format!("https://image.tmdb.org/t/p/w500{}", p));
                    let backdrop = r["backdropPath"]
                        .as_str()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .map(|p| format!("https://image.tmdb.org/t/p/w1280{}", p));
                    let status = r["mediaInfo"]["status"].as_i64().map(|s| match s {
                        5 => "Available".into(),
                        4 => "Partially Available".into(),
                        3 => "Processing".into(),
                        2 => "Pending".into(),
                        _ => "Unknown".into(),
                    });
                    CatalogItem {
                        id: r["id"].as_i64().unwrap_or(0).to_string(),
                        source: CatalogSource::Seerr,
                        media_type: if is_tv {
                            MediaType::Show
                        } else {
                            MediaType::Movie
                        },
                        title: seerr_title(r).unwrap_or("Untitled").to_string(),
                        year: r["releaseDate"]
                            .as_str()
                            .or_else(|| r["firstAirDate"].as_str())
                            .and_then(|d| d.get(0..4))
                            .and_then(|y| y.parse().ok()),
                        summary: r["overview"].as_str().map(|s| s.to_string()),
                        poster_url: poster,
                        backdrop_url: backdrop,
                        rating: r["voteAverage"].as_f64(),
                        external_ids: ExternalIds {
                            tmdb: r["id"].as_i64().map(|n| n.to_string()),
                            tvdb: None,
                            imdb: None,
                            plex_guid: None,
                        },
                        in_watchlist: false,
                        seerr_status: status,
                        matched_local_items: vec![],
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

impl ExploreClient {
    pub async fn catalog_detail(
        &self,
        seed: &CatalogItem,
        settings: &AppSettings,
        token: Option<&str>,
    ) -> Result<CatalogDetail> {
        let mut detail = CatalogDetail {
            metadata_error: None,
            item: seed.clone(),
            genres: vec![],
            cast: vec![],
            seasons: vec![],
            recommendations: vec![],
            local_items: vec![],
        };
        if seed.source == CatalogSource::PlexDiscover
            && let Some(token) = token
        {
            let url = format!(
                "https://metadata.provider.plex.tv/library/metadata/{}?includeGuids=1&includeRelated=1",
                urlencoding(&seed.id)
            );
            let response: Value = self
                .http
                .get(url)
                .header("Accept", "application/json")
                .header("X-Plex-Token", token)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            merge_plex_detail(
                &mut detail,
                &response["MediaContainer"]["Metadata"][0],
                token,
            );
            if detail.metadata_error.is_some() {
                return Ok(detail);
            }
        }
        if let Some(id) = &detail.item.external_ids.tmdb {
            let (base, key) = match settings.seerr_connection() {
                Ok(Some(connection)) => connection,
                Ok(None) => return Ok(detail),
                Err(err) => {
                    detail.metadata_error = Some(err.to_string());
                    return Ok(detail);
                }
            };
            // Plex GUIDs may use leading zeros. Seerr returns a numeric
            // identifier, so compare against the same canonical decimal ID.
            let Some(id) = id.parse::<i64>().ok().filter(|id| *id > 0) else {
                detail.metadata_error = Some("The title has an invalid TMDB ID.".into());
                return Ok(detail);
            };
            detail.item.external_ids.tmdb = Some(id.to_string());
            let kind = seerr_detail_kind(&detail);
            let response: Result<Value> = async {
                Ok(self
                    .http
                    .get(format!("{}/api/v1/{kind}/{id}", base.trim_end_matches('/')))
                    .header("X-Api-Key", key)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?)
            }
            .await;
            match response {
                Ok(value) => merge_seerr_detail(&mut detail, seed, kind, &value),
                Err(error) => detail.metadata_error = Some(error.to_string()),
            }
        }
        Ok(detail)
    }

    pub async fn person_detail(
        &self,
        person: &PersonCredit,
        settings: &AppSettings,
    ) -> Result<PersonDetail> {
        let (base, key) =
            settings
                .seerr_connection()?
                .ok_or_else(|| crate::error::CinlumError::NotFound {
                    message: "No person metadata service connected".into(),
                })?;
        let id = if let Some(id) = person.id.strip_prefix("tmdb:") {
            id.parse::<i64>().ok()
        } else {
            let response: Value = self
                .http
                .get(format!(
                    "{}/api/v1/search?query={}",
                    base.trim_end_matches('/'),
                    urlencoding(&person.name)
                ))
                .header("X-Api-Key", key)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            response["results"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| {
                    p["mediaType"] == "person"
                        && p["name"]
                            .as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&person.name))
                })
                .and_then(|p| p["id"].as_i64())
        }
        .filter(|&id| id > 0)
        .ok_or_else(|| crate::error::CinlumError::NotFound {
            message: "Person metadata unavailable".into(),
        })?;
        let value: Value = self
            .http
            .get(format!(
                "{}/api/v1/person/{}",
                base.trim_end_matches('/'),
                id
            ))
            .header("X-Api-Key", key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if value["id"].as_i64() != Some(id) {
            return Err(crate::error::CinlumError::Protocol {
                message: "Seerr returned an unexpected person identity.".into(),
            });
        }
        let mut credit = person.clone();
        if let Some(path) = value["profilePath"].as_str() {
            credit.thumb_url = Some(format!("https://image.tmdb.org/t/p/w500{path}"));
        }
        let credits: Value = match self
            .http
            .get(format!(
                "{}/api/v1/person/{}/combined_credits",
                base.trim_end_matches('/'),
                id
            ))
            .header("X-Api-Key", key)
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                response.json().await.unwrap_or(Value::Null)
            }
            _ => Value::Null,
        };
        Ok(PersonDetail {
            person: credit,
            biography: value["biography"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            birthday: value["birthday"].as_str().map(str::to_string),
            birthplace: value["placeOfBirth"].as_str().map(str::to_string),
            movies: vec![],
            shows: vec![],
            known_for: parse_credits(&credits),
            library_incomplete: false,
        })
    }
}

fn merge_plex_detail(detail: &mut CatalogDetail, m: &Value, token: &str) {
    let seed = &mut detail.item;
    if seed.id.trim().is_empty() || m["ratingKey"].as_str() != Some(seed.id.as_str()) {
        detail.metadata_error =
            Some("Plex did not return the requested title. Please retry.".into());
        return;
    }
    // A localized title may differ. Keep seed values when the matching
    // response omits fields, including links to other metadata providers.
    let item = parse_plex_catalog(m, token, seed.in_watchlist);
    if m["title"]
        .as_str()
        .is_some_and(|title| !title.trim().is_empty())
    {
        seed.title = item.title;
    }
    if matches!(m["type"].as_str(), Some("movie" | "show")) {
        seed.media_type = item.media_type;
    }
    seed.year = item.year.or(seed.year);
    seed.rating = item.rating.or(seed.rating);
    for (field, update) in [
        (&mut seed.summary, item.summary),
        (&mut seed.poster_url, item.poster_url),
        (&mut seed.backdrop_url, item.backdrop_url),
        (&mut seed.external_ids.tmdb, item.external_ids.tmdb),
        (&mut seed.external_ids.tvdb, item.external_ids.tvdb),
        (&mut seed.external_ids.imdb, item.external_ids.imdb),
        (
            &mut seed.external_ids.plex_guid,
            item.external_ids.plex_guid,
        ),
    ] {
        if update
            .as_ref()
            .is_some_and(|value| !value.trim().is_empty())
        {
            *field = update;
        }
    }
    detail.genres = m["Genre"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["tag"].as_str().map(str::to_string))
        .collect();
    detail.cast = m["Role"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| PersonCredit {
            id: p["id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| p["id"].as_i64().map(|id| id.to_string()))
                .unwrap_or_default(),
            name: p["tag"].as_str().unwrap_or("").to_string(),
            role: p["role"].as_str().map(str::to_string),
            kind: "actor".into(),
            thumb_url: plex_catalog_image(p["thumb"].as_str(), token),
        })
        .collect();
    detail.recommendations = m["Related"]["Hub"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|h| h["Metadata"].as_array().into_iter().flatten())
        .map(|m| parse_plex_catalog(m, token, false))
        .collect();
}

fn seerr_detail_kind(detail: &CatalogDetail) -> &'static str {
    if detail.item.media_type == MediaType::Show {
        "tv"
    } else {
        "movie"
    }
}

fn merge_seerr_detail(detail: &mut CatalogDetail, seed: &CatalogItem, kind: &str, value: &Value) {
    // Validate the response before replacing any metadata or retaining the
    // seed's catalog key. A requestable title may have no mediaInfo yet.
    let parsed = value.as_object().and_then(|object| {
        if ["mediaType", "media_type"].iter().any(|key| {
            object
                .get(*key)
                .is_some_and(|field| field.as_str() != Some(kind))
        }) || (!value["mediaInfo"].is_null() && value["mediaInfo"]["status"].as_i64().is_none())
        {
            return None;
        }
        let mut normalized = value.clone();
        normalized["mediaType"] = json!(kind);
        parse_seerr_results(&json!({"results":[normalized]})).pop()
    });
    let Some(mut item) =
        parsed.filter(|item| item.external_ids.tmdb == detail.item.external_ids.tmdb)
    else {
        detail.metadata_error =
            Some("Seerr did not return the requested title. Please retry.".into());
        return;
    };
    if seerr_title(value).is_none() {
        item.title = std::mem::take(&mut detail.item.title);
    }
    item.id = seed.id.clone();
    item.source = seed.source;
    item.in_watchlist = seed.in_watchlist;
    item.external_ids.imdb = value["externalIds"]["imdbId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| detail.item.external_ids.imdb.clone());
    item.external_ids.tvdb = value["externalIds"]["tvdbId"]
        .as_i64()
        .filter(|id| *id > 0)
        .map(|id| id.to_string())
        .or_else(|| detail.item.external_ids.tvdb.clone());
    item.external_ids.plex_guid = detail
        .item
        .external_ids
        .plex_guid
        .clone()
        .or_else(|| seed.external_ids.plex_guid.clone());
    item.summary = item
        .summary
        .filter(|text| !text.trim().is_empty())
        .or_else(|| detail.item.summary.take());
    item.year = item.year.filter(|year| *year > 0).or(detail.item.year);
    item.rating = item
        .rating
        .filter(|score| *score > 0.0 && *score <= 10.0)
        .or(detail.item.rating);
    item.poster_url = item.poster_url.or_else(|| detail.item.poster_url.clone());
    item.backdrop_url = item
        .backdrop_url
        .or_else(|| detail.item.backdrop_url.clone());
    detail.item = item;
    let genres: Vec<_> = value["genres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            g["name"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .map(str::to_string)
        })
        .collect();
    if !genres.is_empty() {
        detail.genres = genres;
    }
    detail.seasons = value["seasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["seasonNumber"].as_i64())
        .filter(|n| *n > 0)
        .map(|n| n as i32)
        .collect();
    let cast: Vec<_> = value["credits"]["cast"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|person| {
            person["id"].as_i64().is_some_and(|id| id > 0)
                && person["name"]
                    .as_str()
                    .is_some_and(|name| !name.trim().is_empty())
        })
        .map(seerr_person)
        .collect();
    if !cast.is_empty() {
        detail.cast = cast;
    }
    let mut related = value["recommendations"].clone();
    if let Some(rows) = related.get_mut("results").and_then(Value::as_array_mut) {
        rows.retain(Value::is_object);
        for row in rows {
            if row.get("mediaType").is_none() && row.get("media_type").is_none() {
                row["mediaType"] = json!(kind);
            }
        }
    }
    let replacements = parse_seerr_results(&related);
    if !replacements.is_empty() {
        detail.recommendations = replacements;
    }
}

fn parse_credits(credits: &Value) -> Vec<CatalogItem> {
    let mut rows = credits["cast"].as_array().cloned().unwrap_or_default();
    rows.retain(Value::is_object);
    for row in &mut rows {
        row["mediaType"] = row["mediaType"]
            .as_str()
            .or(row["media_type"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| "movie".into())
            .into();
    }
    parse_seerr_results(&json!({"results":rows}))
}

fn seerr_person(p: &Value) -> PersonCredit {
    PersonCredit {
        id: format!("tmdb:{}", p["id"].as_i64().unwrap_or(0)),
        name: p["name"].as_str().unwrap_or("").into(),
        role: p["character"].as_str().map(str::to_string),
        kind: "actor".into(),
        thumb_url: p["profilePath"]
            .as_str()
            .map(|s| format!("https://image.tmdb.org/t/p/w500{s}")),
    }
}

pub(crate) fn plex_catalog_image(path: Option<&str>, token: &str) -> Option<String> {
    let path = path?;
    let mut url = if path.starts_with("http") {
        reqwest::Url::parse(path).ok()?
    } else {
        let base = reqwest::Url::parse("https://metadata.provider.plex.tv").ok()?;
        let relative = base.join(path).ok()?;
        if relative.origin() != base.origin()
            || !relative.username().is_empty()
            || relative.password().is_some()
        {
            return None;
        }
        relative
    };
    if url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some("metadata.provider.plex.tv" | "discover.provider.plex.tv")
        )
    {
        url.query_pairs_mut().append_pair("X-Plex-Token", token);
    }
    Some(url.into())
}

fn parse_plex_catalog(m: &Value, token: &str, in_watchlist: bool) -> CatalogItem {
    let mut ids = ExternalIds {
        tmdb: None,
        tvdb: None,
        imdb: None,
        plex_guid: m["guid"].as_str().map(str::to_string),
    };
    for guid in m["Guid"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["id"].as_str())
    {
        if let Some(id) = guid.strip_prefix("tmdb://") {
            ids.tmdb = Some(ExternalIds::canonical_tmdb(id));
        }
        if let Some(id) = guid.strip_prefix("imdb://") {
            ids.imdb = Some(id.into());
        }
        if let Some(id) = guid.strip_prefix("tvdb://") {
            ids.tvdb = Some(id.into());
        }
    }
    CatalogItem {
        id: m["ratingKey"].as_str().unwrap_or("").into(),
        source: CatalogSource::PlexDiscover,
        media_type: if m["type"] == "show" {
            MediaType::Show
        } else {
            MediaType::Movie
        },
        title: m["title"].as_str().unwrap_or("Untitled").into(),
        year: m["year"].as_i64().map(|y| y as i32),
        summary: m["summary"].as_str().map(str::to_string),
        poster_url: plex_catalog_image(m["thumb"].as_str(), token),
        backdrop_url: plex_catalog_image(m["art"].as_str(), token),
        rating: m["audienceRating"].as_f64().or(m["rating"].as_f64()),
        external_ids: ids,
        in_watchlist,
        seerr_status: None,
        matched_local_items: vec![],
    }
}

#[cfg(test)]
mod browse_tests {
    use super::*;

    #[test]
    fn seerr_transport_consent_is_bound_to_the_explicit_address() {
        let mut settings = AppSettings {
            seerr_api_key: Some("fixture".into()),
            ..Default::default()
        };
        assert!(settings.seerr_connection().unwrap().is_none());
        settings.seerr_url = Some("https://media.example/proxy/seerr".into());
        assert_eq!(
            settings.seerr_connection().unwrap().unwrap().0,
            "https://media.example/proxy/seerr"
        );
        settings.seerr_url = Some("http://media.local:5055/path".into());
        assert!(settings.seerr_connection().is_err());
        settings.seerr_http_allowed_url = settings.seerr_url.clone();
        assert_eq!(
            settings.seerr_connection().unwrap().unwrap().0,
            "http://media.local:5055/path"
        );
        settings.seerr_url = Some("http://media.local:5055/other".into());
        assert!(settings.seerr_connection().is_err());
    }

    #[tokio::test]
    async fn seerr_person_requires_the_selected_or_resolved_identity_before_enrichment() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let settings = AppSettings {
            seerr_url: Some(base.clone()),
            seerr_api_key: Some("fixture".into()),
            seerr_http_allowed_url: Some(base),
            ..Default::default()
        };
        let task = tokio::spawn(async move {
            for (path, body) in [
                (
                    "/api/v1/person/42",
                    r#"{"id":43,"profilePath":"/other","biography":"Other"}"#,
                ),
                ("/api/v1/person/42", r#"{"biography":"Unidentified"}"#),
                (
                    "/api/v1/person/42",
                    r#"{"id":42,"profilePath":"/actor","biography":"Biography"}"#,
                ),
                ("/api/v1/person/42/combined_credits", "{}"),
                (
                    "/api/v1/search?query=Actor",
                    r#"{"results":[{"mediaType":"person","name":"Actor","id":42}]}"#,
                ),
                ("/api/v1/person/42", r#"{"id":44,"biography":"Other"}"#),
            ] {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(3), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with(&format!("GET {path} ")));
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let client = ExploreClient::new();
        let mut person = seerr_person(&json!({"id":42,"name":"Actor"}));
        for _ in 0..2 {
            assert!(matches!(
                client.person_detail(&person, &settings).await,
                Err(crate::error::CinlumError::Protocol { .. })
            ));
        }
        let detail = client.person_detail(&person, &settings).await.unwrap();
        assert_eq!(detail.biography.as_deref(), Some("Biography"));
        assert_eq!(
            detail.person.thumb_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w500/actor")
        );
        person.id = "local".into();
        assert!(matches!(
            client.person_detail(&person, &settings).await,
            Err(crate::error::CinlumError::Protocol { .. })
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn watchlist_changes_require_success_for_both_actions() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            for action in ["addToWatchlist", "removeFromWatchlist"] {
                for status in ["304 Not Modified", "204 No Content"] {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    assert!(req.starts_with(&format!("PUT /actions/{action}?ratingKey=42 ")));
                    socket
                        .write_all(
                            format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n").as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            }
        });
        let client = ExploreClient::new();
        for add in [true, false] {
            let toggle = || client.toggle_plex_watchlist_at(&base, "fixture", "42", add);
            assert!(matches!(
                toggle().await,
                Err(crate::error::CinlumError::Protocol { .. })
            ));
            toggle().await.unwrap();
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn malformed_watchlist_counts_mark_the_row_failed_instead_of_clearing_it() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/watchlist", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            for page in [
                json!({"Metadata":[],"totalSize":"unknown"}),
                json!({"Metadata":[],"offset":null}),
                json!({"Metadata":[],"size":-1}),
                json!({"Metadata":[]}),
            ] {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(3), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                crate::clients::plex::read_fixture_headers(&mut socket).await;
                let body = json!({"MediaContainer":page}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let client = ExploreClient::new();
        for _ in 0..3 {
            let result = client.plex_catalog_feed("fixture", &url, true).await;
            assert!(matches!(
                result,
                Err(crate::error::CinlumError::Protocol { .. })
            ));
            let mut feeds = ExploreResult::default();
            feeds.add(
                "plex-watchlist",
                "Watchlist",
                CatalogSource::PlexDiscover,
                result,
            );
            assert_eq!(feeds.failed_row_ids, ["plex-watchlist"]);
            assert!(feeds.rows.is_empty());
        }
        assert!(
            client
                .plex_catalog_feed("fixture", &url, true)
                .await
                .unwrap()
                .is_empty()
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn watchlist_publishes_only_complete_pages_including_empty_success() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        for scenario in [
            "capped",
            "missing-total",
            "failed",
            "empty",
            "absent",
            "null",
            "object",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/watchlist", listener.local_addr().unwrap());
            let fixture = tokio::spawn(async move {
                let mut start = 0;
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let req = crate::clients::plex::read_fixture_headers(&mut socket).await;
                    assert!(req.starts_with(&format!(
                        "GET /watchlist?X-Plex-Container-Start={start}&X-Plex-Container-Size=100 "
                    )));
                    let total = if matches!(scenario, "empty" | "absent" | "null" | "object") {
                        0
                    } else {
                        101
                    };
                    let end = (start + 64).min(total);
                    let failed = scenario == "failed" && start > 0;
                    let data = (start..end)
                        .map(|id| json!({"ratingKey":id.to_string()}))
                        .collect::<Vec<_>>();
                    let mut page = json!({"offset":start,"Metadata":data,"size":end-start});
                    match scenario {
                        "absent" => {
                            page.as_object_mut().unwrap().remove("Metadata");
                        }
                        "null" => page["Metadata"] = Value::Null,
                        "object" => page["Metadata"] = json!({}),
                        _ => {}
                    }
                    if scenario != "missing-total" {
                        page["totalSize"] = json!(total);
                    }
                    let body = json!({"MediaContainer":page}).to_string();
                    let status = if failed { "503 Unavailable" } else { "200 OK" };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    if failed || start == end || (end == total && scenario != "missing-total") {
                        break;
                    }
                    start = end;
                }
            });
            let result = ExploreClient::new()
                .plex_catalog_feed("fixture", &url, true)
                .await;
            match scenario {
                "empty" | "absent" => assert!(result.unwrap().is_empty()),
                "failed" | "null" | "object" => assert!(result.is_err()),
                _ => {
                    let rows = result.unwrap();
                    assert_eq!(rows.len(), 101);
                    assert_eq!(rows[100].id, "100");
                    assert!(rows[100].in_watchlist);
                }
            }
            tokio::time::timeout(Duration::from_secs(3), fixture)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[test]
    fn explore_distinguishes_absent_empty_and_partial_feeds() {
        let mut feeds = ExploreResult::default();
        assert!(!feeds.configured);
        let plex = CatalogSource::PlexDiscover;
        feeds.add("plex-watchlist", "Watchlist", plex, Ok(vec![]));
        assert!(feeds.configured && feeds.rows.is_empty() && feeds.failed_row_ids.is_empty());
        feeds.add(
            "plex-watchlist",
            "Watchlist",
            plex,
            Err(crate::error::CinlumError::Network {
                message: "Offline".into(),
            }),
        );
        feeds.add(
            "plex-trending",
            "Trending",
            plex,
            Ok(vec![parse_plex_catalog(
                &json!({"title":"Movie"}),
                "fixture",
                false,
            )]),
        );
        assert_eq!(feeds.failed_row_ids, ["plex-watchlist"]);
        assert_eq!(feeds.rows[0].items[0].title, "Movie");
    }

    #[test]
    fn plex_detail_requires_the_seed_key_and_merges_localized_metadata() {
        let seed = parse_plex_catalog(
            &json!({
                "ratingKey":"42", "title":"Seed", "type":"show", "thumb":"/poster",
                "Guid":[{"id":"imdb://tt42"}]
            }),
            "fixture",
            true,
        );
        let initial = CatalogDetail {
            item: seed.clone(),
            metadata_error: None,
            genres: vec![],
            cast: vec![],
            seasons: vec![],
            recommendations: vec![],
            local_items: vec![],
        };
        let mut metadata = json!({
            "ratingKey":"43", "title":"Localized", "year":2024,
            "Guid":[{"id":"tmdb://7"}], "Genre":[{"tag":"Drama"}],
            "Role":[{"tag":"Actor"}],
            "Related":{"Hub":[{"Metadata":[{"ratingKey":"99"}]}]}
        });
        for invalid in [
            metadata.clone(),
            json!({"title":"Missing key"}),
            Value::Null,
        ] {
            let mut detail = initial.clone();
            merge_plex_detail(&mut detail, &invalid, "fixture");
            assert!(detail.metadata_error.is_some());
            assert_eq!(json!(detail.item), json!(seed));
            assert!(
                detail.genres.is_empty()
                    && detail.cast.is_empty()
                    && detail.recommendations.is_empty()
            );
        }
        let mut detail = initial;
        metadata["ratingKey"] = json!("42");
        merge_plex_detail(&mut detail, &metadata, "fixture");
        assert!(detail.metadata_error.is_none());
        assert_eq!(detail.item.id, "42");
        assert_eq!(detail.item.title, "Localized");
        assert_eq!(detail.item.year, Some(2024));
        assert_eq!(detail.item.media_type, MediaType::Show);
        assert!(detail.item.in_watchlist);
        assert_eq!(detail.item.poster_url, seed.poster_url);
        assert_eq!(detail.item.external_ids.imdb.as_deref(), Some("tt42"));
        assert_eq!(detail.item.external_ids.tmdb.as_deref(), Some("7"));
        assert_eq!(detail.genres, ["Drama"]);
        assert_eq!(detail.cast[0].name, "Actor");
        assert_eq!(detail.recommendations[0].id, "99");
    }

    #[test]
    fn resolved_show_uses_tv_enrichment_and_retains_plex_action_key() {
        let seed = parse_plex_catalog(&json!({"ratingKey":"plex-key"}), "fixture", true);
        let mut detail = CatalogDetail {
            item: seed.clone(),
            metadata_error: None,
            genres: vec![],
            cast: vec![],
            seasons: vec![],
            recommendations: vec![],
            local_items: vec![],
        };
        assert_eq!(seerr_detail_kind(&detail), "movie");
        merge_plex_detail(
            &mut detail,
            &json!({
                "ratingKey":"plex-key", "type":"show", "Guid":[{"id":"tmdb://7"}]
            }),
            "fixture",
        );
        let kind = seerr_detail_kind(&detail);
        assert_eq!(kind, "tv");
        merge_seerr_detail(
            &mut detail,
            &seed,
            kind,
            &json!({"id":7,"mediaType":"tv","name":"Show"}),
        );
        assert!(detail.metadata_error.is_none());
        assert_eq!(detail.item.media_type, MediaType::Show);
        assert_eq!(detail.item.id, "plex-key");
        assert_eq!(detail.item.source, CatalogSource::PlexDiscover);
        assert!(detail.item.in_watchlist);
    }

    #[test]
    fn relative_catalog_images_preserve_query_and_catalog_origin() {
        for path in ["/image", "image?width=320&title=A%2BB"] {
            let image = plex_catalog_image(Some(path), "fixture").unwrap();
            let url = reqwest::Url::parse(&image).unwrap();
            assert_eq!(url.path(), "/image");
            assert_eq!(url.host_str(), Some("metadata.provider.plex.tv"));
            let query = url
                .query_pairs()
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(query["X-Plex-Token"], "fixture");
            if path.contains('?') {
                assert_eq!(query["width"], "320");
                assert_eq!(query["title"], "A+B");
            }
        }
        assert!(plex_catalog_image(Some("//discover.provider.plex.tv/image"), "fixture").is_none());
    }

    #[test]
    fn watchlist_details_preserve_identity_and_private_image_auth() {
        let item = parse_plex_catalog(
            &json!({"ratingKey":"abc","type":"movie","title":"A Film","year":2000,
            "thumb":"/library/metadata/abc/thumb","guid":"plex://movie/abc",
            "Guid":[{"id":"tmdb://123"},{"id":"imdb://tt123"}]}),
            "private-token",
            true,
        );
        assert_eq!(item.external_ids.tmdb.as_deref(), Some("123"));
        assert_eq!(item.external_ids.imdb.as_deref(), Some("tt123"));
        assert!(item.in_watchlist);
        assert!(
            item.poster_url
                .unwrap()
                .contains("X-Plex-Token=private-token")
        );
        let external = plex_catalog_image(
            Some("https://image.tmdb.org/t/p/w500/photo.jpg"),
            "private-token",
        )
        .unwrap();
        assert!(!external.contains("private-token"));
    }

    #[test]
    fn provider_requests_keep_distinct_credentials_and_confirm_creation() {
        let request = ExploreClient::new()
            .trakt_request("client", Some("fixture"))
            .build()
            .unwrap();
        assert_eq!(request.headers()["trakt-api-key"], "client");
        assert_eq!(request.headers()["Authorization"], "Bearer fixture");
        assert!(require_request_created(reqwest::StatusCode::CREATED).is_ok());
        assert!(require_request_created(reqwest::StatusCode::ACCEPTED).is_err());
        assert!(
            !plex_catalog_image(Some("http://metadata.provider.plex.tv/image"), "fixture")
                .unwrap()
                .contains("fixture")
        );
    }

    #[tokio::test]
    async fn seerr_enrichment_is_optional_and_validates_response_shape() {
        use tokio::io::AsyncWriteExt;
        let client = ExploreClient::new();
        let mut seed = parse_plex_catalog(
            &json!({"title":"Movie","thumb":"/poster","art":"/art","Guid":[{"id":"tmdb://042"}]}),
            "fixture",
            false,
        );
        assert_eq!(seed.external_ids.tmdb.as_deref(), Some("42"));
        // A persisted seed can predate normalization at provider ingestion.
        seed.external_ids.tmdb = Some("042".into());
        for (status, body, failed) in [
            (503, "{}", true),
            (200, "[]", true),
            (200, "{}", true),
            (200, r#"{"id":0,"title":"Missing"}"#, true),
            (200, r#"{"id":"42","title":"Invalid"}"#, true),
            (
                200,
                r#"{"id":43,"title":"Wrong","mediaInfo":{"status":5},"genres":[{"name":"Drama"}]}"#,
                true,
            ),
            (
                200,
                r#"{"id":42,"mediaType":"tv","name":"Wrong type"}"#,
                true,
            ),
            (
                200,
                r#"{"id":42,"title":"Movie","mediaInfo":{"status":"invalid"}}"#,
                true,
            ),
            (
                200,
                r#"{"id":42,"title":"Movie","recommendations":{"results":[null,{"id":4,"title":"Other"}]}}"#,
                false,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let settings = AppSettings {
                seerr_url: Some(format!("http://{}", listener.local_addr().unwrap())),
                seerr_api_key: Some("fixture".into()),
                seerr_http_allowed_url: Some(format!("http://{}", listener.local_addr().unwrap())),
                ..Default::default()
            };
            let task = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = crate::clients::plex::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("GET /api/v1/movie/42 "));
                socket.write_all(format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
            let detail = client.catalog_detail(&seed, &settings, None).await.unwrap();
            assert_eq!(detail.metadata_error.is_some(), failed);
            assert_eq!(detail.item.poster_url, seed.poster_url);
            assert_eq!(detail.item.backdrop_url, seed.backdrop_url);
            assert_eq!(detail.item.id, seed.id);
            assert_eq!(detail.item.external_ids.tmdb.as_deref(), Some("42"));
            assert_eq!(detail.item.title, seed.title);
            assert!(detail.genres.is_empty());
            assert!(detail.item.seerr_status.is_none());
            if !failed {
                assert_eq!(detail.recommendations.len(), 1);
            }
            task.await.unwrap();
        }
        let mut payload = SeerrRequestPayload {
            tmdb_id: 42,
            media_type: MediaType::Show,
            seasons: vec![],
            profile_id: None,
            server_id: None,
            root_folder: None,
            is_4k: false,
        };
        for kind in [MediaType::Show, MediaType::Episode, MediaType::Unknown] {
            payload.media_type = kind;
            assert!(matches!(
                client
                    .seerr_request(
                        &AppSettings {
                            seerr_url: Some("https://seerr.example".into()),
                            seerr_api_key: Some("fixture".into()),
                            ..Default::default()
                        },
                        &payload
                    )
                    .await,
                Err(crate::error::CinlumError::InvalidInput { .. })
            ));
        }
    }

    #[test]
    fn anilist_distinguishes_movies_from_series() {
        let items = ExploreClient::parse_anilist(&json!({"data":{"Page":{"media":[
            {"id":1,"format":"MOVIE"}, {"id":2,"format":"TV"}
        ]}}}));
        assert_eq!(items[0].media_type, MediaType::Movie);
        assert_eq!(items[1].media_type, MediaType::Show);
    }

    #[test]
    fn successful_seerr_detail_preserves_plex_identity_and_recommendations() {
        let mut seed = parse_plex_catalog(
            &json!({"ratingKey":"plex-id","title":"Movie"}),
            "fixture",
            false,
        );
        let full = parse_plex_catalog(
            &json!({"guid":"plex://movie/full","title":"Movie","Guid":[{"id":"tmdb://42"}]}),
            "fixture",
            false,
        );
        let mut detail = CatalogDetail {
            item: full,
            metadata_error: None,
            cast: vec![],
            genres: vec![],
            local_items: vec![],
            seasons: vec![],
            recommendations: vec![seed.clone()],
        };
        detail
            .cast
            .push(seerr_person(&json!({"name":"Original","id":1})));
        detail.genres.push("Drama".into());
        detail.item.external_ids.imdb = Some("tt1".into());
        detail.item.external_ids.tvdb = Some("2".into());
        detail.item.summary = Some("Plex summary".into());
        detail.item.poster_url = Some("plex-poster".into());
        detail.item.backdrop_url = Some("plex-backdrop".into());
        detail.item.year = Some(1999);
        detail.item.rating = Some(8.5);
        merge_seerr_detail(
            &mut detail,
            &seed,
            "movie",
            &json!({"id":42,"title":"  ","name":"New title"}),
        );
        assert_eq!(detail.item.title, "New title");
        for sparse in [json!({"id":42}), json!({"id":42,"title":" ","name":" "})] {
            merge_seerr_detail(&mut detail, &seed, "movie", &sparse);
            assert_eq!(detail.item.title, "New title");
            assert!(detail.metadata_error.is_none());
        }
        for sparse in [
            json!({"id":42,"title":"Movie","overview":null,"releaseDate":"","voteAverage":null}),
            json!({"id":42,"title":"Movie","overview":"  ","releaseDate":"0000","voteAverage":0}),
            json!({"id":42,"title":"Movie","posterPath":"","backdropPath":"  "}),
            json!({"id":42,"title":"Movie",
            "genres":[{"name":" "}], "credits":{"cast":[{},{"id":2,"name":""}]},
            "externalIds":{"imdbId":null,"tvdbId":null}}),
        ] {
            merge_seerr_detail(&mut detail, &seed, "movie", &sparse);
            assert_eq!(detail.item.summary.as_deref(), Some("Plex summary"));
            assert_eq!(detail.item.poster_url.as_deref(), Some("plex-poster"));
            assert_eq!(detail.item.backdrop_url.as_deref(), Some("plex-backdrop"));
            assert_eq!(detail.item.year, Some(1999));
            assert_eq!(detail.item.rating, Some(8.5));
            assert_eq!(detail.genres, ["Drama"]);
            assert_eq!(detail.cast[0].name, "Original");
            assert_eq!(detail.item.external_ids.imdb.as_deref(), Some("tt1"));
            assert_eq!(detail.item.external_ids.tvdb.as_deref(), Some("2"));
        }
        assert!(detail.metadata_error.is_none());
        let mut response = json!({"id":42,"title":"Movie","mediaInfo":{"status":2},"externalIds":{"imdbId":"tt42"},
            "posterPath":"/poster.jpg","backdropPath":"/art.jpg",
            "overview":"New summary","releaseDate":"2024-01-02","voteAverage":9.0,
            "credits":{"cast":[{"id":3,"name":"New"}]}});
        merge_seerr_detail(&mut detail, &seed, "movie", &response);
        assert_eq!(detail.item.seerr_status.as_deref(), Some("Pending"));
        assert_eq!(detail.item.summary.as_deref(), Some("New summary"));
        assert_eq!(
            detail.item.poster_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w500/poster.jpg")
        );
        assert_eq!(
            detail.item.backdrop_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w1280/art.jpg")
        );
        assert_eq!(detail.item.year, Some(2024));
        assert_eq!(detail.item.rating, Some(9.0));
        assert_eq!(detail.cast[0].name, "New");
        assert_eq!(detail.genres, ["Drama"]);
        merge_seerr_detail(&mut detail, &seed, "movie", &response);
        assert_eq!(
            detail.item.external_ids.plex_guid.as_deref(),
            Some("plex://movie/full")
        );
        assert_eq!(detail.item.external_ids.imdb.as_deref(), Some("tt42"));
        assert_eq!(detail.recommendations[0].id, "plex-id");
        seed.external_ids.plex_guid = Some("plex://movie/seed".into());
        detail.item.external_ids.plex_guid = None;
        response["recommendations"] = json!({"results":[{},{"id":1,"mediaType":"collection"}]});
        merge_seerr_detail(&mut detail, &seed, "movie", &response);
        assert_eq!(
            detail.item.external_ids.plex_guid,
            seed.external_ids.plex_guid
        );
        assert_eq!(detail.recommendations[0].id, "plex-id");
        for malformed in [
            json!([]),
            json!("other"),
            json!(42),
            json!({"results":false}),
        ] {
            response["recommendations"] = malformed;
            merge_seerr_detail(&mut detail, &seed, "movie", &response);
            assert_eq!(detail.recommendations[0].id, "plex-id");
        }
        response["recommendations"] = json!({"results":[{"id":43,"title":"Other"}]});
        merge_seerr_detail(&mut detail, &seed, "movie", &response);
        assert_eq!(detail.recommendations[0].id, "43");
    }

    #[test]
    fn catalog_search_does_not_turn_people_into_movies() {
        assert_eq!(
            parse_credits(&json!({"cast":["unknown",{"id":2,"title":"Film"}]})).len(),
            1
        );
        let items = parse_seerr_results(&json!({"results":[
            {"id":1,"mediaType":"person","name":"An Actor"},
            {"id":2,"mediaType":"movie","title":"Movie","releaseDate":"2025-01-01"},
            {"id":2,"media_type":"tv","name":"Series","firstAirDate":"2024-01-01"},
            {"id":3,"mediaType":"collection","name":"Set"},
            {"id":4,"title":"Untyped"}
        ]}));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].media_type, MediaType::Movie);
        assert_eq!(items[1].media_type, MediaType::Show);
        assert_eq!(items[0].id, "2");
        assert_eq!(items[1].id, "2");
    }
}
