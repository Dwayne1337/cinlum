use super::connection_cache::{ConnectionCache, freshness};
use crate::error::{CinlumError, Result};
use crate::models::*;
use reqwest::{Client, header};
use serde_json::Value;
use std::time::{Duration, Instant};

const PLEX_PRODUCT: &str = "Cinlum";
const PLEX_VERSION: &str = env!("CARGO_PKG_VERSION");
use super::{DEVICE, PLATFORM as PLEX_PLATFORM};

pub mod item_actions;
mod live;
mod routes;
pub use routes::PlexPlaybackPart;

/// Keep provider keys alongside parsed tracks until direct play chooses
/// a route. Absolute keys are opaque even if they contain Plex parameters.
#[derive(Default)]
pub(crate) struct PlaybackResources {
    tracks: Vec<Vec<Option<String>>>,
    chapters: Vec<Option<String>>,
}

impl PlaybackResources {
    pub(crate) fn bind(&self, detail: &mut MediaDetail, server: &ServerConnection) {
        for (edition, keys) in detail.versions.iter_mut().zip(&self.tracks) {
            for (stream, key) in edition.streams.iter_mut().zip(keys) {
                stream.external_url = PlexClient::resource_url(server, key.as_deref());
            }
        }
        for (chapter, key) in detail.chapters.iter_mut().zip(&self.chapters) {
            chapter.thumb_url = PlexClient::image_url(server, key.as_deref());
        }
    }
}

#[cfg(test)]
type LinkedMember = dyn Fn(&ServerConnection) -> Result<Option<String>> + Send + Sync;

#[derive(Clone, Copy)]
enum RouteScope {
    Manual,
    LinkedMetadata,
    LinkedWrite,
    LinkedProxyWrite,
}

// Keep the linked registration stable from the final eligibility check
// through the request. Never hold a SQLite transaction over the network.
struct ServerWriteRoute {
    base: String,
    linked: bool,
    _registration: Option<std::fs::File>,
}

pub struct PlexClient {
    storage: Option<std::sync::Arc<crate::storage::Storage>>,
    #[cfg(test)]
    linked_member: Option<Box<LinkedMember>>,
    http: Client,
    write_http: Client,
    external_http: Client,
    client_id: String,
    connections: ConnectionCache,
    account_base: String,
}

impl PlexClient {
    pub fn new(client_id: String) -> Self {
        let (http, write_http) = super::http_policy::provider_clients(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(12))
                .user_agent(format!(
                    "{}/{} ({})",
                    PLEX_PRODUCT, PLEX_VERSION, PLEX_PLATFORM
                ))
        });
        // Public lyric resources may use CDNs. Keep their redirects independent
        // from the credentialed provider client and never send a URL referrer.
        let external_http = Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(12))
            .referer(false)
            .build()
            .expect("external resource HTTP client");
        Self {
            storage: None,
            #[cfg(test)]
            linked_member: None,
            http,
            write_http,
            external_http,
            client_id,
            connections: ConnectionCache::default(),
            account_base: "https://plex.tv".into(),
        }
    }

    pub(crate) fn with_storage(mut self, storage: std::sync::Arc<crate::storage::Storage>) -> Self {
        self.storage = Some(storage);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_linked_member(
        mut self,
        lookup: impl Fn(&ServerConnection) -> Result<Option<String>> + Send + Sync + 'static,
    ) -> Self {
        self.linked_member = Some(Box::new(lookup));
        self
    }

    #[cfg(test)]
    pub(crate) fn with_account_base(base: String) -> Self {
        let mut client = Self::new("profile-tests".into());
        client.account_base = base;
        client
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_certificate(cert: &[u8], proxy: Option<&str>) -> Self {
        let mut client = Self::with_account_base("http://account.invalid".into());
        (client.http, client.write_http) = super::http_policy::provider_clients(|| {
            let mut builder = Client::builder().no_proxy();
            if let Some(proxy) = proxy {
                // Only the TLS fixture connects directly. All other hosts,
                // including synthetic LAN addresses, use the loopback proxy.
                let proxy = proxy.to_owned();
                builder = builder.proxy(reqwest::Proxy::custom(move |url| {
                    (url.host_str() != Some("127-0-0-1.fixture.plex.direct")).then(|| proxy.clone())
                }));
            }
            builder
                .timeout(Duration::from_secs(3))
                .resolve(
                    "127-0-0-1.fixture.plex.direct",
                    "127.0.0.1:0".parse().unwrap(),
                )
                .tls_certs_only([reqwest::Certificate::from_pem(cert).unwrap()])
        });
        client
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_proxy(proxy: &str) -> Self {
        // Keep both advertised numeric addresses and Plex Direct aliases
        // inside the loopback fixture, without DNS or LAN connections.
        let mut client = Self::with_account_base("http://account.invalid".into());
        (client.http, client.write_http) = super::http_policy::provider_clients(|| {
            Client::builder()
                .proxy(reqwest::Proxy::all(proxy).unwrap())
                .timeout(Duration::from_secs(3))
        });
        client
    }

    fn base_headers(&self, token: Option<&str>) -> header::HeaderMap {
        let mut h = header::HeaderMap::new();
        h.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        );
        h.insert(
            "X-Plex-Product",
            header::HeaderValue::from_static(PLEX_PRODUCT),
        );
        h.insert(
            "X-Plex-Version",
            header::HeaderValue::from_static(PLEX_VERSION),
        );
        h.insert(
            "X-Plex-Platform",
            header::HeaderValue::from_static(PLEX_PLATFORM),
        );
        h.insert("X-Plex-Device", header::HeaderValue::from_static(DEVICE));
        if let Ok(v) = header::HeaderValue::from_str(&self.client_id) {
            h.insert("X-Plex-Client-Identifier", v);
        }
        if let Some(t) = token
            && let Ok(v) = header::HeaderValue::from_str(t)
        {
            h.insert("X-Plex-Token", v);
        }
        h
    }

    pub async fn create_pin(&self) -> Result<PlexPinAuth> {
        let response = self
            .write_http
            .post("https://plex.tv/api/v2/pins?strong=true")
            .headers(self.base_headers(None))
            .send()
            .await?;
        let resp: Value = super::http_policy::confirmed_write(response)?
            .json()
            .await?;

        let pin_id = resp["id"].as_i64().ok_or_else(|| CinlumError::Protocol {
            message: "Missing pin id".into(),
        })?;
        let code = resp["code"]
            .as_str()
            .ok_or_else(|| CinlumError::Protocol {
                message: "Missing pin code".into(),
            })?
            .to_string();

        let auth_url = format!(
            "https://app.plex.tv/auth#?clientID={}&code={}&context%5Bdevice%5D%5Bproduct%5D={}",
            urlencoding(&self.client_id),
            urlencoding(&code),
            PLEX_PRODUCT
        );

        Ok(PlexPinAuth {
            pin_id,
            code,
            auth_url,
        })
    }

    pub async fn poll_pin(&self, pin_id: i64) -> Result<Option<String>> {
        let url = format!("https://plex.tv/api/v2/pins/{}", pin_id);
        let resp: Value = self
            .http
            .get(&url)
            .headers(self.base_headers(None))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        Ok(resp["authToken"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()))
    }

    async fn account_resources(&self, auth_token: &str) -> Result<Value> {
        self.http
            .get(format!(
                "{}/api/v2/resources?includeHttps=1&includeRelay=1",
                self.account_base
            ))
            .headers(self.base_headers(Some(auth_token)))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(Into::into)
    }

    pub async fn discover_servers(
        &self,
        auth_token: &str,
        profile_id: &str,
    ) -> Result<Vec<ServerConnection>> {
        let resp = self.account_resources(auth_token).await?;
        let mut servers = Vec::new();
        if let Some(arr) = resp.as_array() {
            for res in arr {
                let provides = res["provides"].as_str().unwrap_or("");
                if !provides.contains("server") {
                    continue;
                }
                let name = res["name"].as_str().unwrap_or("Plex Server").to_string();
                let machine_id = res["clientIdentifier"].as_str().unwrap_or("").to_string();
                let token = res["accessToken"]
                    .as_str()
                    .unwrap_or(auth_token)
                    .to_string();
                let is_owned = plex_flag(&res["owned"]);

                let urls = routes::advertised_routes(res);
                if !urls.is_empty() {
                    let verified_url = self.probe_discovery(&urls, &machine_id).await;
                    let is_online = verified_url.is_some();
                    // Retain unreachable advertised servers for offline display and
                    // later reconnection, without treating that address as verified.
                    let best_url = verified_url.unwrap_or_else(|| urls[0].clone());
                    let alternate_urls = urls.into_iter().filter(|u| u != &best_url).collect();
                    servers.push(ServerConnection {
                        plex_linked: false,
                        id: format!("plex-{}", machine_id),
                        name,
                        server_type: ServerType::Plex,
                        base_url: best_url,
                        alternate_urls,
                        access_token: token,
                        user_id: None,
                        machine_id,
                        is_owned,
                        is_online,
                        profile_id: profile_id.to_string(),
                    });
                }
            }
        }
        Ok(servers)
    }

    async fn home_members(&self, token: &str) -> Result<Value> {
        Ok(self
            .http
            .get(format!("{}/api/v2/home/users", self.account_base))
            .headers(self.base_headers(Some(token)))
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?)
    }

    pub async fn get_home_users(&self, auth_token: &str) -> Result<Vec<UserProfile>> {
        let resp = self.home_members(auth_token).await?;
        let mut users = Vec::new();
        if let Some(arr) = home_rows(&resp) {
            for u in arr {
                let uuid = u["uuid"].as_str().unwrap_or("").to_string();
                if uuid.is_empty() {
                    continue;
                }
                let name = u["title"]
                    .as_str()
                    .or_else(|| u["username"].as_str())
                    .unwrap_or("User")
                    .to_string();
                let avatar_url = u["thumb"].as_str().map(|s| s.to_string());
                let protected = plex_flag(&u["protected"]);
                users.push(UserProfile {
                    id: uuid.clone(),
                    name,
                    avatar_url,
                    plex_home_uuid: Some(uuid),
                    is_pin_protected: protected,
                    is_active: false,
                });
            }
        }
        Ok(users)
    }

    pub async fn account_identity(&self, token: &str) -> Result<UserProfile> {
        let response: Value = self
            .http
            .get(format!("{}/api/v2/user", self.account_base))
            .headers(self.base_headers(Some(token)))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let user = response.get("user").unwrap_or(&response);
        let uuid = user["uuid"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| CinlumError::Auth {
                message: "Plex did not return the signed-in account identity.".into(),
            })?;
        Ok(UserProfile {
            id: uuid.into(),
            name: user["title"]
                .as_str()
                .or(user["username"].as_str())
                .unwrap_or("Plex")
                .into(),
            avatar_url: user["thumb"].as_str().map(str::to_string),
            plex_home_uuid: Some(uuid.into()),
            is_pin_protected: plex_flag(&user["protected"]),
            is_active: false,
        })
    }

    async fn home_user_record(&self, token: &str, uuid: &str) -> Result<Value> {
        let response = self.home_members(token).await?;
        home_rows(&response)
            .into_iter()
            .flatten()
            .find(|user| user["uuid"].as_str() == Some(uuid))
            .cloned()
            .ok_or_else(|| CinlumError::Auth {
                message: "This profile is no longer a member of your Plex Home.".into(),
            })
    }

    pub async fn switch_home_user(
        &self,
        account_token: &str,
        uuid: &str,
        pin: Option<&str>,
    ) -> Result<String> {
        let user = self.home_user_record(account_token, uuid).await?;
        if plex_flag(&user["protected"]) && pin.is_none_or(|pin| pin.is_empty()) {
            return Err(CinlumError::Auth {
                message: "Enter this profile’s Plex PIN.".into(),
            });
        }
        let id = home_user_id(&user)?;
        let response = self
            .write_http
            .post(format!(
                "{}/api/home/users/{}/switch",
                self.account_base,
                urlencoding(&id)
            ))
            .headers(self.base_headers(Some(account_token)))
            .form(&[("pin", pin.unwrap_or(""))])
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(CinlumError::Auth {
                message: "Plex could not unlock this profile. Check its PIN and try again.".into(),
            });
        }
        let body = response.text().await?;
        let json = serde_json::from_str::<Value>(&body).ok();
        let token = json
            .as_ref()
            .and_then(|value| {
                value
                    .get("user")
                    .unwrap_or(value)
                    .get("authenticationToken")
                    .or_else(|| value.get("authToken"))
            })
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| extract_attr(&body, "authenticationToken"))
            .or_else(|| extract_attr(&body, "authToken"));
        token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| CinlumError::Protocol {
                message: "Plex did not return a profile session.".into(),
            })
    }

    pub async fn set_managed_pin_by_id(&self, token: &str, user_id: &str, pin: &str) -> Result<()> {
        let response = self
            .write_http
            .post(format!(
                "{}/api/v2/home/users/restricted/{}",
                self.account_base,
                urlencoding(user_id)
            ))
            .headers(self.base_headers(Some(token)))
            .form(&[("pin", pin)])
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(CinlumError::Auth {message:"The profile was created, but Plex could not set its PIN. Set the PIN from Profiles before using it.".into()});
        }
        Ok(())
    }

    pub async fn set_home_pin(
        &self,
        account_token: &str,
        uuid: &str,
        pin: Option<&str>,
        current_pin: Option<&str>,
        owner: bool,
    ) -> Result<()> {
        let user = self.home_user_record(account_token, uuid).await?;
        let id = home_user_id(&user)?;
        let request = if owner {
            self.write_http
                .put(format!(
                    "{}/api/home/users/{}",
                    self.account_base,
                    urlencoding(&id)
                ))
                .form(&[
                    ("pin", pin.unwrap_or("")),
                    ("currentPin", current_pin.unwrap_or("")),
                ])
        } else {
            if !user["restricted"].as_bool().unwrap_or(false)
                || user["admin"].as_bool().unwrap_or(false)
            {
                return Err(CinlumError::Auth {
                    message:
                        "Only managed Plex Home profiles can have their PIN reset by the owner."
                            .into(),
                });
            }
            self.write_http
                .post(format!(
                    "{}/api/v2/home/users/restricted/{}",
                    self.account_base,
                    urlencoding(&id)
                ))
                .form(&[
                    ("pin", pin.unwrap_or("")),
                    ("removePin", if pin.is_none() { "1" } else { "0" }),
                ])
        };
        let response = request
            .headers(self.base_headers(Some(account_token)))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(CinlumError::Auth {message:"Plex could not update this PIN. Check the current PIN and your account permissions.".into()});
        }
        Ok(())
    }

    pub(crate) fn route_member(&self, server: &ServerConnection) -> Result<Option<String>> {
        #[cfg(test)]
        if let Some(lookup) = &self.linked_member {
            return lookup(server);
        }
        match &self.storage {
            Some(storage) => storage.plex_route_member(server),
            None if server.plex_linked => Err(CinlumError::InvalidInput {
                message: "Linked Plex requests require access to the saved registration.".into(),
            }),
            None => Ok(None),
        }
    }

    pub async fn resolve_working_url(&self, server: &ServerConnection) -> Option<String> {
        self.metadata_route(server).await.map(|route| route.base)
    }

    fn route_key(server: &ServerConnection, scope: RouteScope) -> String {
        // Keep manual routes and linked metadata separate from HTTPS writes,
        // even if the same server ID and credentials are reused.
        let mut key = plex_connection_key(server);
        match scope {
            RouteScope::Manual => {}
            RouteScope::LinkedMetadata => key.insert_str(0, "linked:"),
            RouteScope::LinkedProxyWrite => key.insert_str(0, "trusted-write:"),
            RouteScope::LinkedWrite => key.insert_str(0, "direct-write:"),
        }
        key
    }

    async fn cached_route(&self, server: &ServerConnection, scope: RouteScope) -> Option<String> {
        let slot = self.connections.get(Self::route_key(server, scope));
        let mut connection = slot.lock().await;
        if let Some((checked, url)) = connection.as_ref()
            && checked.elapsed() < freshness(url)
        {
            return url.clone();
        }
        let urls = match scope {
            RouteScope::Manual => routes::metadata_routes(server, false),
            RouteScope::LinkedMetadata => routes::metadata_routes(server, true),
            RouteScope::LinkedWrite => routes::linked_write_routes(server),
            RouteScope::LinkedProxyWrite => {
                let mut urls = routes::linked_write_routes(server);
                urls.push(server.base_url.clone());
                urls
            }
        };
        let result = self.probe_urls(&urls, &server.machine_id).await;
        *connection = Some((Instant::now(), result.clone()));
        result
    }

    async fn verified_base(&self, server: &ServerConnection) -> Result<routes::PlaybackRoute> {
        self.metadata_route(server)
            .await
            .ok_or_else(|| CinlumError::Network {
                message: format!("Could not verify a route to {}.", server.name),
            })
    }

    fn proxy_trusted(&self, server: &ServerConnection) -> Result<bool> {
        let (Some(storage), Some(key)) = (&self.storage, server.plex_write_proxy_key()) else {
            return Ok(false);
        };
        Ok(!storage
            .get_settings(&server.profile_id)?
            .disabled_plex_timeline_proxies
            .contains(&key))
    }

    async fn server_write_base(&self, server: &ServerConnection) -> Result<ServerWriteRoute> {
        let member = self.route_member(server)?;
        let linked = member.is_some();
        let unavailable = || CinlumError::Network {
            message: if linked {
                format!(
                    "Could not verify Plex Direct HTTPS or a trusted HTTPS proxy for {}.",
                    server.name
                )
            } else {
                format!("Could not verify a route to {}.", server.name)
            },
        };
        let scope = if linked && self.proxy_trusted(server)? {
            RouteScope::LinkedProxyWrite
        } else if linked {
            RouteScope::LinkedWrite
        } else {
            RouteScope::Manual
        };
        let base = self
            .cached_route(server, scope)
            .await
            .ok_or_else(unavailable)?;
        // Discovery can replace the address list without changing either
        // credential. Check the selected endpoint after the anonymous probe,
        // including cache hits. Reordering the same routes is harmless.
        let registration = if linked && let Some(storage) = &self.storage {
            let lock = storage
                .plex_link_lock(&server.profile_id, false)
                .map_err(|_| unavailable())?;
            let current = storage
                .get_server_for_profile(&server.id, &server.profile_id)
                .map_err(|_| unavailable())?;
            let direct = routes::linked_write_routes(&current)
                .iter()
                .any(|url| routes::same_route(url, &base));
            if !direct
                && !(matches!(scope, RouteScope::LinkedProxyWrite)
                    && routes::same_route(&current.base_url, &base)
                    && self.proxy_trusted(&current)?)
            {
                return Err(unavailable());
            }
            lock
        } else {
            None
        };
        if !self.route_link_current(server, member.as_deref()) {
            return Err(unavailable());
        }
        Ok(ServerWriteRoute {
            base,
            linked,
            _registration: registration,
        })
    }

    async fn get_json(&self, server: &ServerConnection, path: &str) -> Result<Value> {
        self.get_json_with_route(server, path)
            .await
            .map(|(json, _)| json)
    }

    // Bind relative resources to this response, even if a later request
    // selects a different route for the same server.
    async fn get_json_with_server(
        &self,
        server: &ServerConnection,
        path: &str,
    ) -> Result<(Value, ServerConnection)> {
        let (json, base_url) = self.get_json_with_route(server, path).await?;
        let mut resolved = server.clone();
        if resolved.base_url != base_url {
            // Keep the original alias for any subsequent request on this copy.
            resolved.alternate_urls.retain(|url| url != &base_url);
            resolved
                .alternate_urls
                .push(std::mem::replace(&mut resolved.base_url, base_url));
        }
        Ok((json, resolved))
    }

    async fn get_json_with_route(
        &self,
        server: &ServerConnection,
        path: &str,
    ) -> Result<(Value, String)> {
        let route = self.verified_base(server).await?;
        let response = self.request_json_at(server, &route.base, path).await?;
        // Release the profile lock once the server has received the request.
        let base = route.base.clone();
        drop(route);
        Ok((response.json().await?, base))
    }

    async fn request_json_at(
        &self,
        server: &ServerConnection,
        base: &str,
        path: &str,
    ) -> Result<reqwest::Response> {
        if !path.starts_with('/') {
            return Err(CinlumError::Protocol {
                message: "Expected a Plex server path.".into(),
            });
        }
        let url = format!("{}{}", base.trim_end_matches('/'), path);
        let mut request = self
            .http
            .get(&url)
            .headers(self.base_headers(Some(&server.access_token)));
        // Plex computes episode counts for each show in a section. A full grid
        // page can exceed the normal 12s even on a healthy local connection.
        if path.starts_with("/library/sections/") && path.contains("X-Plex-Container-Start=") {
            request = request.timeout(Duration::from_secs(60));
        }
        let response = request.send().await?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(CinlumError::Auth {
                message: format!(
                    "Access denied by '{}'. Sign in again or use the server owner account.",
                    server.name
                ),
            });
        }
        Ok(response.error_for_status()?)
    }

    pub fn resource_url(server: &ServerConnection, path: Option<&str>) -> Option<String> {
        let path = path.filter(|p| !p.is_empty())?;
        if path.starts_with("http://") || path.starts_with("https://") {
            return Some(path.into());
        }
        let mut url = url::Url::parse(&format!(
            "{}/{}",
            server.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        ))
        .ok()?;
        url.query_pairs_mut()
            .append_pair("X-Plex-Token", &server.access_token);
        Some(url.into())
    }

    pub fn image_url(server: &ServerConnection, path: Option<&str>) -> Option<String> {
        let (width, height) = if path.is_some_and(|p| p.contains("/art")) {
            (1600, 900)
        } else {
            (420, 630)
        };
        Self::image_url_sized(server, path, width, height)
    }

    /// Recover missing server artwork by the item's exact Plex catalog identity.
    /// Never search by title, replace library metadata or send the account token
    /// to the media server or a third-party image host.
    pub async fn fallback_artwork(
        &self,
        server: &ServerConnection,
        item_id: &str,
        role: &str,
        token: &str,
    ) -> Result<Option<String>> {
        self.fallback_artwork_from(
            server,
            item_id,
            role,
            token,
            "https://metadata.provider.plex.tv",
        )
        .await
    }

    async fn fallback_artwork_from(
        &self,
        server: &ServerConnection,
        item_id: &str,
        role: &str,
        token: &str,
        catalog_base: &str,
    ) -> Result<Option<String>> {
        let local = self
            .get_json(
                server,
                &format!("/library/metadata/{}", urlencoding(item_id)),
            )
            .await?;
        let Some(guid) = local["MediaContainer"]["Metadata"]
            .as_array()
            .and_then(|v| v.first())
            .filter(|row| {
                row.get("ratingKey")
                    .is_none_or(|key| key.as_str() == Some(item_id))
            })
            .and_then(|v| v["guid"].as_str())
            .and_then(|guid| guid.strip_prefix("plex://"))
        else {
            return Ok(None);
        };
        let Some((kind, id)) = guid.split_once('/') else {
            return Ok(None);
        };
        if !matches!(kind, "movie" | "show" | "season" | "episode")
            || id.is_empty()
            || id.contains('/')
        {
            return Ok(None);
        }
        let value: Value = self
            .http
            .get(format!(
                "{}/library/metadata/{}",
                catalog_base.trim_end_matches('/'),
                urlencoding(id)
            ))
            .headers(self.base_headers(Some(token)))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let Some(item) = value["MediaContainer"]["Metadata"]
            .as_array()
            .and_then(|v| v.first())
        else {
            return Ok(None);
        };
        // A catalog response must describe the requested identity, including when
        // it supplies a different localized title.
        if item["ratingKey"].as_str() != Some(id) {
            return Ok(None);
        }
        let path = item[role]
            .as_str()
            .filter(|value| !value.is_empty())
            .or_else(|| item["thumb"].as_str().filter(|value| !value.is_empty()));
        Ok(super::explore::plex_catalog_image(path, token)
            .map(|image| display_sized_catalog_artwork(&image, role, item["type"].as_str())))
    }

    fn image_url_sized(
        server: &ServerConnection,
        path: Option<&str>,
        width: u32,
        height: u32,
    ) -> Option<String> {
        let p = path?;
        if p.is_empty() {
            return None;
        }
        if p.starts_with("http://") || p.starts_with("https://") {
            return Some(p.to_string());
        }
        let base = server.base_url.trim_end_matches('/');
        // Request display-sized artwork; full-resolution posters can otherwise
        // dominate the home screen's loading time and memory use.
        Some(format!(
            "{}/photo/:/transcode?width={}&height={}&minSize=1&upscale=0&url={}&X-Plex-Token={}",
            base,
            width,
            height,
            urlencoding(p),
            urlencoding(&server.access_token)
        ))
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
        let (json, resolved) = self
            .get_json_with_server(server, "/library/sections")
            .await?;
        let mut sections = Vec::new();
        if let Some(dirs) = json["MediaContainer"]["Directory"].as_array() {
            for d in dirs {
                let id = d["key"].as_str().unwrap_or("").to_string();
                let title = d["title"].as_str().unwrap_or("Library").to_string();
                let kind_str = d["type"].as_str().unwrap_or("");
                let scanner = d["scanner"].as_str().unwrap_or("");
                let kind = match kind_str {
                    "movie" if scanner.contains("Personal") => LibraryKind::HomeVideos,
                    "movie" => LibraryKind::Movies,
                    "show" => LibraryKind::Shows,
                    "artist" => LibraryKind::Music,
                    "photo" => LibraryKind::Photos,
                    _ => LibraryKind::Mixed,
                };
                sections.push(LibrarySection {
                    id,
                    server_id: server.id.clone(),
                    server_name: server.name.clone(),
                    server_type: ServerType::Plex,
                    title,
                    kind,
                    item_count: d["count"].as_i64().map(|v| v as i32),
                    art_url: Self::image_url(&resolved, d["art"].as_str()),
                });
            }
        }
        let container = &json["MediaContainer"];
        if !container.is_object()
            || match container.get("Directory") {
                Some(rows) => !rows.is_array(),
                None => container["size"] != 0 && container["totalSize"] != 0,
            }
        {
            return Err(CinlumError::Protocol {
                message: "Plex returned an invalid library section list.".into(),
            });
        }
        let complete = ["size", "totalSize"].iter().all(|key| {
            container
                .get(*key)
                .is_none_or(|value| value.as_u64() == Some(sections.len() as u64))
        });
        if !complete && sections.is_empty() {
            return Err(CinlumError::Protocol {
                message: "Library discovery omitted the advertised sections.".into(),
            });
        }
        Ok((sections, complete))
    }

    pub async fn get_hubs(&self, server: &ServerConnection) -> Result<Vec<Hub>> {
        // The mobile featured row uses these synopses without fetching each item's details.
        let (json, resolved) = self.get_json_with_server(server, "/hubs?count=24").await?;
        let mut hubs = Vec::new();
        for h in plex_container_rows(json, "Hub")? {
            let hub_key = h["hubKey"].as_str().unwrap_or("").to_string();
            let id = h["hubIdentifier"].as_str().unwrap_or(&hub_key).to_string();
            let title = h["title"].as_str().unwrap_or("Hub").to_string();
            let rows = match h.get("Metadata") {
                Some(Value::Array(rows)) => rows.as_slice(),
                None if h["size"] == 0 || h["totalSize"] == 0 => &[],
                _ => {
                    return Err(CinlumError::Protocol {
                        message: "Invalid Plex home hub metadata.".into(),
                    });
                }
            };
            // The page size describes this response. A capped hub may have
            // more items in the full list, but must still supply this page.
            let count = rows.len() as u64;
            if h.get("size")
                .is_some_and(|size| size.as_u64() != Some(count))
                || h.get("totalSize").is_some_and(|total| {
                    total
                        .as_u64()
                        .is_none_or(|n| n < count || (count == 0 && n > 0))
                })
                || (rows.is_empty() && plex_flag(&h["more"]))
            {
                return Err(CinlumError::Protocol {
                    message: "Invalid Plex home hub item count.".into(),
                });
            }
            let items: Vec<_> = rows.iter().map(|v| parse_plex_item(&resolved, v)).collect();
            if !items.is_empty() {
                hubs.push(Hub {
                    id: format!("{}:{}", server.id, id),
                    title,
                    hub_key,
                    server_id: Some(server.id.clone()),
                    items,
                });
            }
        }
        Ok(hubs)
    }

    pub async fn get_library_recently_added(
        &self,
        server: &ServerConnection,
        library: &LibrarySection,
    ) -> Result<Hub> {
        let path = format!(
            "/library/sections/{}/recentlyAdded?X-Plex-Container-Start=0&X-Plex-Container-Size=24",
            urlencoding(&library.id)
        );
        let (json, resolved) = self.get_json_with_server(server, &path).await?;
        // Unlike folder browsing, this feed must explicitly report its
        // metadata or confirm an empty list before replacing a cached row.
        let container = &json["MediaContainer"];
        if (container.get("Metadata").is_none() && container["size"].as_u64() != Some(0))
            || container["Directory"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        {
            return Err(CinlumError::Protocol {
                message: "Invalid Plex Recently Added container.".into(),
            });
        }
        let items = plex_library_page(&resolved, &json, 0)?.items;
        Ok(Hub {
            id: format!("recent_library:{}:{}", server.id, library.id),
            title: format!("Recently Added · {} — {}", server.name, library.title),
            hub_key: format!("recent_library:{}:{}", server.id, library.id),
            server_id: Some(server.id.clone()),
            items,
        })
    }

    pub async fn get_library_page(
        &self,
        server: &ServerConnection,
        query: &LibraryQuery,
    ) -> Result<LibraryPage> {
        if query.favorites_only {
            return Err(CinlumError::InvalidInput {
                message: "Plex does not support a favorites-only library filter.".into(),
            });
        }
        let dir = if query.sort_descending { "desc" } else { "asc" };
        let sort_field = match query.sort_by.as_str() {
            "year" => "year",
            "rating" => "audienceRating",
            "added" | "addedAt" => "addedAt",
            "duration" => "duration",
            _ => "titleSort",
        };
        let mut params = vec![
            format!("X-Plex-Container-Start={}", query.offset),
            format!("X-Plex-Container-Size={}", query.limit),
            "includeGuids=1".to_string(),
            format!("sort={sort_field}:{dir}"),
        ];
        if query.unwatched_only {
            params.push("unwatched=1".into());
        }
        let endpoint = if query.folder_mode {
            if let Some(key) = &query.folder_id {
                params.push(format!("parent={}", urlencoding(&plex_folder_parent(key)?)));
            }
            "folder".to_string()
        } else {
            if let Some(g) = &query.genre {
                params.push(format!("genre={}", urlencoding(g)));
            }
            if let Some(y) = query.year {
                params.push(format!("year={y}"));
            }
            query
                .letter
                .as_ref()
                .map(|letter| format!("firstCharacter/{}", urlencoding(letter)))
                .unwrap_or_else(|| "all".into())
        };
        let path = format!(
            "/library/sections/{}/{endpoint}?{}",
            urlencoding(&query.library_id),
            params.join("&")
        );
        let (json, resolved) = self.get_json_with_server(server, &path).await?;
        plex_library_page(&resolved, &json, query.offset)
    }

    pub async fn get_collections(
        &self,
        server: &ServerConnection,
        library_id: &str,
    ) -> Result<Vec<MediaItem>> {
        let path = format!("/library/sections/{}/collections", library_id);
        self.required_items(server, &path, MediaType::Collection, None)
            .await
    }

    async fn required_items(
        &self,
        server: &ServerConnection,
        path: &str,
        parent: MediaType,
        child_count: Option<i32>,
    ) -> Result<Vec<MediaItem>> {
        use crate::services::library::{MissingTotal, PlaylistPage, collect_declared_items};
        let all_episodes = match parent {
            MediaType::Show => path
                .strip_suffix("/children")
                .map(|show| format!("{show}/allLeaves")),
            _ => None,
        };
        let all_episodes = all_episodes.as_deref();
        let unpaged_ids = &tokio::sync::Mutex::new(None::<Vec<String>>);
        collect_declared_items(
            MissingTotal::ContinueUntilEmpty,
            |offset, limit| async move {
                let path = if offset == 0 && limit == 0 {
                    path.to_owned()
                } else {
                    format!("{path}?X-Plex-Container-Start={offset}&X-Plex-Container-Size={limit}")
                };
                let (json, resolved) = self.get_json_with_server(server, &path).await?;
                let mut page = plex_item_page(&resolved, &json, offset, all_episodes)?;
                // Some Plex TV endpoints ignore range requests and repeat the
                // entire list. Only recognize an exact first-page replay when
                // neither response advertises paging or a larger parent count.
                if matches!(parent, MediaType::Show | MediaType::Season) {
                    let unpaged = page.total_count.is_none()
                        && json["MediaContainer"].get("offset").is_none();
                    if offset == 0 && limit == 0 {
                        if unpaged
                            && child_count.is_some_and(|count| count as usize == page.items.len())
                        {
                            page.total_count = child_count;
                        }
                        *unpaged_ids.lock().await = (unpaged && child_count.is_none())
                            .then(|| page.items.iter().map(|item| item.id.clone()).collect());
                    } else if let Some(ids) = unpaged_ids.lock().await.take()
                        && unpaged
                        && offset as usize == ids.len()
                        && ids.iter().eq(page.items.iter().map(|item| &item.id))
                    {
                        page.items.clear();
                    }
                }
                let playlist = (parent == MediaType::Playlist).then(|| {
                    let container = &json["MediaContainer"];
                    PlaylistPage::new(
                        container.get("offset").is_some(),
                        ["Directory", "Metadata"]
                            .into_iter()
                            .flat_map(|key| container[key].as_array().into_iter().flatten())
                            .map(|row| &row["playlistItemID"]),
                    )
                });
                Ok((page, playlist))
            },
        )
        .await
    }

    pub async fn get_playlists(&self, server: &ServerConnection) -> Result<Vec<MediaItem>> {
        let (json, resolved) = self.get_json_with_server(server, "/playlists").await?;
        Ok(json["MediaContainer"]["Metadata"]
            .as_array()
            .map(|arr| arr.iter().map(|v| parse_plex_item(&resolved, v)).collect())
            .unwrap_or_default())
    }

    pub async fn get_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.resolved_detail(server, item_id)
            .await
            .map(|(detail, _)| detail)
    }

    pub(crate) async fn resolved_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<(MediaDetail, ServerConnection)> {
        self.get_detail_with_options(server, item_id, 2, true)
            .await
            .map(|(detail, server, _)| (detail, server))
    }

    /// First paint must not wait for Plex to build related hubs and extras.
    pub async fn get_overview(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.get_detail_with_options(server, item_id, 0, false)
            .await
            .map(|(detail, _, _)| detail)
    }

    /// Season navigation needs the complete child list, but not related hubs or extras.
    pub(crate) async fn series_overview(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        let read = || async {
            self.get_detail_with_options(server, item_id, 0, true)
                .await
                .map(|(detail, _, _)| detail)
        };
        let member = self.route_member(server)?;
        let load = async {
            match tokio::time::timeout(Duration::from_secs(5), read()).await {
                Err(_) | Ok(Err(CinlumError::Network { .. })) => {}
                Ok(result) => return result,
            }
            // A failed probe is cached for a second and a dead connection can
            // still have a positive entry. Recheck only this registration's
            // metadata route, once, through the usual identity and link checks.
            let failed_at = Instant::now();
            if !self.route_link_current(server, member.as_deref()) {
                return Err(CinlumError::Network {
                    message: "Plex connection changed. Refresh the server and try again.".into(),
                });
            }
            let scope = if member.is_some() {
                RouteScope::LinkedMetadata
            } else {
                RouteScope::Manual
            };
            {
                let slot = self.connections.get(Self::route_key(server, scope));
                let mut cached = slot.lock().await;
                if cached.as_ref().is_some_and(|(at, _)| *at <= failed_at) {
                    *cached = None;
                }
            }
            read().await
        };
        tokio::time::timeout(Duration::from_secs(12), load)
            .await
            .map_err(|_| CinlumError::Network {
                message: "The server did not respond in time. Please try again.".into(),
            })?
    }

    pub async fn get_playback_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<MediaDetail> {
        self.resolved_playback_detail(server, item_id)
            .await
            .map(|(detail, _, _)| detail)
    }

    pub(crate) async fn resolved_playback_detail(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<(MediaDetail, ServerConnection, PlaybackResources)> {
        // Some servers time out or return invalid JSON while expanding
        // markers. The basic metadata still includes the playable parts.
        match self.get_detail_with_options(server, item_id, 1, true).await {
            Err(CinlumError::Network { .. }) => {
                self.get_detail_with_options(server, item_id, 0, true).await
            }
            result => result,
        }
    }

    async fn get_detail_with_options(
        &self,
        source: &ServerConnection,
        item_id: &str,
        expanded: u8,
        require_children: bool,
    ) -> Result<(MediaDetail, ServerConnection, PlaybackResources)> {
        let flags = if expanded == 2 {
            "includeChapters=1&includeMarkers=1&includeExtras=1&includeRelated=1&includeGuids=1"
        } else if expanded == 1 {
            "includeChapters=1&includeMarkers=1&includeGuids=1"
        } else {
            "includeGuids=1"
        };
        let path = format!("/library/metadata/{item_id}?{flags}");
        let (json, resolved) = self.get_json_with_server(source, &path).await?;
        let server = &resolved;
        let meta = json["MediaContainer"]["Metadata"]
            .as_array()
            .and_then(|a| a.first())
            .ok_or_else(|| CinlumError::NotFound {
                message: format!("Plex item {} not found", item_id),
            })?;

        let wrong_item = || CinlumError::Protocol {
            message: "Plex did not return the requested item.".into(),
        };
        if item_id.trim().is_empty() || meta["ratingKey"].as_str() != Some(item_id) {
            return Err(wrong_item());
        }
        let mut item = parse_plex_item(server, meta);
        // Folder navigation can derive a different ID from the key.
        if item.id != item_id {
            return Err(wrong_item());
        }
        item.library_title = item.library_title.or_else(|| {
            json["MediaContainer"]["librarySectionTitle"]
                .as_str()
                .map(str::to_string)
        });
        let mut resources = PlaybackResources::default();
        let versions = parse_plex_versions_with_keys(server, meta, &mut resources);
        let chapters = meta["Chapter"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(i, c)| Chapter {
                        id: c["id"]
                            .as_i64()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| i.to_string()),
                        title: c["tag"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("Chapter {}", i + 1)),
                        start_ms: c["startTimeOffset"].as_i64().unwrap_or(0),
                        end_ms: c["endTimeOffset"].as_i64().unwrap_or(0),
                        thumb_url: {
                            let key = c["thumb"].as_str();
                            resources.chapters.push(key.map(str::to_owned));
                            Self::image_url(server, key)
                        },
                    })
                    .collect()
            })
            .unwrap_or_default();

        let markers = meta["Marker"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        let kind = match m["type"].as_str().unwrap_or("") {
                            "intro" => MarkerKind::Intro,
                            "credits" => MarkerKind::Credits,
                            "commercial" => MarkerKind::Commercial,
                            "recap" | "previously" => MarkerKind::Recap,
                            _ => return None,
                        };
                        Some(MediaMarker {
                            kind,
                            start_ms: m["startTimeOffset"].as_i64().unwrap_or(0),
                            end_ms: m["endTimeOffset"].as_i64().unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let cast = meta["Role"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|p| PersonCredit {
                        id: p["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                        name: p["tag"].as_str().unwrap_or("").to_string(),
                        role: p["role"].as_str().map(|s| s.to_string()),
                        kind: "Actor".into(),
                        thumb_url: Self::image_url_sized(server, p["thumb"].as_str(), 256, 256),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let directors = meta["Director"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|p| PersonCredit {
                        id: p["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                        name: p["tag"].as_str().unwrap_or("").to_string(),
                        role: None,
                        kind: "Director".into(),
                        thumb_url: Self::image_url_sized(server, p["thumb"].as_str(), 256, 256),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let extras = meta["Extras"]["Metadata"]
            .as_array()
            .map(|arr| arr.iter().map(|v| parse_plex_item(server, v)).collect())
            .unwrap_or_default();

        let related = meta["Related"]["Hub"]
            .as_array()
            .and_then(|hubs| hubs.first())
            .and_then(|h| h["Metadata"].as_array())
            .map(|arr| arr.iter().map(|v| parse_plex_item(server, v)).collect())
            .unwrap_or_default();

        let child_path = match item.media_type {
            MediaType::Show | MediaType::Season | MediaType::Artist | MediaType::Album => {
                Some(format!("/library/metadata/{item_id}/children"))
            }
            MediaType::Collection => Some(format!("/library/collections/{item_id}/children")),
            MediaType::Playlist => Some(format!("/playlists/{item_id}/items")),
            _ => None,
        };
        let children = if let Some(path) = child_path {
            let child_count = match item.media_type {
                MediaType::Show => item.child_count,
                MediaType::Season => item.leaf_count,
                _ => None,
            };
            let result = self
                .required_items(source, &path, item.media_type, child_count)
                .await;
            if require_children || item.media_type == MediaType::Season {
                result?
            } else {
                // A lightweight overview can still paint the parent while full detail retries.
                result.unwrap_or_default()
            }
        } else {
            Vec::new()
        };

        Ok((
            MediaDetail {
                item,
                versions,
                chapters,
                markers,
                cast,
                directors,
                extras,
                related,
                children,
                tracker_scores: Vec::new(),
            },
            resolved,
            resources,
        ))
    }

    pub async fn person_items(
        &self,
        server: &ServerConnection,
        person: &PersonCredit,
    ) -> Result<(Vec<MediaItem>, bool)> {
        if person.id.is_empty() || !person.id.chars().all(|c| c.is_ascii_digit()) {
            return Err(CinlumError::Protocol {
                message: "No library identity found for this person".into(),
            });
        }
        let filter = if person.kind.eq_ignore_ascii_case("director") {
            "director"
        } else {
            "actor"
        };
        let path = format!(
            "/library/all?{}={}&includeGuids=1&X-Plex-Container-Size=500",
            filter,
            urlencoding(&person.id)
        );
        let (json, resolved) = self.get_json_with_server(server, &path).await?;
        let page = plex_library_page(&resolved, &json, 0)?;
        let container = &json["MediaContainer"];
        let incomplete = page
            .total_count
            .map_or(page.items.len() >= 500, |n| n as usize != page.items.len())
            || (page.items.is_empty()
                && container.get("Metadata").is_none()
                && container["size"] != 0
                && container["totalSize"] != 0)
            || page
                .items
                .iter()
                .any(|m| m.id.trim().is_empty() || m.media_type == MediaType::Unknown);
        Ok((
            page.items
                .into_iter()
                .filter(|m| {
                    !m.id.trim().is_empty()
                        && matches!(m.media_type, MediaType::Movie | MediaType::Show)
                })
                .collect(),
            incomplete,
        ))
    }

    pub async fn search(&self, server: &ServerConnection, query: &str) -> Result<SearchResults> {
        Ok(self.search_with_completion(server, query).await?.0)
    }

    pub(crate) async fn search_with_completion(
        &self,
        server: &ServerConnection,
        query: &str,
    ) -> Result<(SearchResults, bool)> {
        let path = format!(
            "/hubs/search?query={}&limit=80&includeGuids=1",
            urlencoding(query)
        );
        let (json, resolved) = self.get_json_with_server(server, &path).await?;
        let mut results = SearchResults {
            failed_servers: vec![],
            movies: vec![],
            shows: vec![],
            episodes: vec![],
            music: vec![],
            people: vec![],
        };
        let total = json["MediaContainer"].get("totalSize").cloned();
        let hubs = plex_container_rows(json, "Hub")?;
        let mut complete = total.is_none_or(|n| n.as_u64() == Some(hubs.len() as u64));
        for h in hubs {
            let kind = h["type"].as_str().unwrap_or("");
            if kind.trim().is_empty() {
                complete = false;
            }
            if kind == "actor" || kind == "director" {
                let dirs = h["Directory"].as_array();
                let count = dirs.map_or(0, Vec::len);
                if (dirs.is_none() && (h.get("Directory").is_some() || h["size"] != 0))
                    || plex_flag(&h["more"])
                    || count >= 80
                    || ["size", "totalSize"].iter().any(|key| {
                        h.get(*key)
                            .is_some_and(|v| v.as_u64() != Some(count as u64))
                    })
                {
                    complete = false;
                }
                if let Some(dirs) = dirs {
                    for d in dirs {
                        if d["tag"].as_str().is_none_or(|s| s.trim().is_empty())
                            || d["id"].as_i64().is_none()
                        {
                            complete = false;
                        }
                        results.people.push(PersonCredit {
                            id: d["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                            name: d["tag"].as_str().unwrap_or("").to_string(),
                            role: None,
                            kind: kind.to_string(),
                            thumb_url: Self::image_url_sized(
                                &resolved,
                                d["thumb"].as_str(),
                                256,
                                256,
                            ),
                        });
                    }
                }
                continue;
            }
            let metas = h["Metadata"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            // Only media hubs use Metadata for their advertised size.
            // Other hub kinds can use Directory instead.
            let media_hub = matches!(
                kind,
                "movie" | "show" | "episode" | "artist" | "album" | "track"
            );
            if metas.len() >= 80
                || plex_flag(&h["more"])
                || h.get("Metadata").is_some_and(|rows| !rows.is_array())
                || (media_hub
                    && h.get("size")
                        .is_some_and(|size| size.as_u64() != Some(metas.len() as u64)))
                || h.get("totalSize")
                    .is_some_and(|total| total.as_u64().is_none_or(|n| n > metas.len() as u64))
            {
                complete = false;
            }
            for m in metas {
                let item = parse_plex_item(&resolved, m);
                if item.id.trim().is_empty() || item.media_type == MediaType::Unknown {
                    complete = false;
                    continue;
                }
                if media_hub
                    && (m["type"] != kind
                        || m["title"]
                            .as_str()
                            .is_none_or(|title| title.trim().is_empty()))
                {
                    complete = false;
                }
                match item.media_type {
                    MediaType::Movie => results.movies.push(item),
                    MediaType::Show => results.shows.push(item),
                    MediaType::Episode => results.episodes.push(item),
                    MediaType::Artist | MediaType::Album | MediaType::Track => {
                        results.music.push(item)
                    }
                    _ => {}
                }
            }
        }
        Ok((results, complete))
    }

    pub fn build_playback_session(
        &self,
        server: &ServerConnection,
        detail: &MediaDetail,
        version_id: Option<&str>,
        quality: TranscodeQuality,
    ) -> Result<PlaybackSessionInfo> {
        let media_index = match version_id {
            Some(id) => detail
                .versions
                .iter()
                .position(|v| v.id == id)
                .ok_or_else(|| CinlumError::NotFound {
                    message: "This edition is no longer available.".into(),
                })?,
            None => 0,
        };
        let version = detail
            .versions
            .get(media_index)
            .ok_or_else(|| CinlumError::NotFound {
                message: "No playable media version found".into(),
            })?;

        let base = server.base_url.trim_end_matches('/');
        let token = urlencoding(&server.access_token);
        let media_index = version
            .provider_index
            .map_or(media_index, |index| index as usize);
        let session_id = uuid::Uuid::new_v4();
        let bitrate = quality.max_bitrate_kbps().unwrap_or(20000);
        let res = quality.resolution().unwrap_or("1920x1080");
        let hls_url = if quality == TranscodeQuality::Original {
            format!(
                "{}/video/:/transcode/universal/start.m3u8?path=%2Flibrary%2Fmetadata%2F{}&mediaIndex={media_index}&partIndex=0&protocol=hls&directPlay=0&directStream=1&directStreamAudio=1&fastSeek=1&hasMDE=1&session={}&X-Plex-Session-Identifier={}&X-Plex-Product=Cinlum&X-Plex-Platform={PLEX_PLATFORM}&X-Plex-Client-Identifier={}&X-Plex-Token={}",
                base,
                detail.item.id,
                session_id,
                session_id,
                urlencoding(&self.client_id),
                token
            )
        } else {
            format!(
                "{}/video/:/transcode/universal/start.m3u8?path=%2Flibrary%2Fmetadata%2F{}&mediaIndex={media_index}&partIndex=0&protocol=hls&directPlay=0&directStream=1&fastSeek=1&hasMDE=1&maxVideoBitrate={}&videoResolution={}&session={}&X-Plex-Session-Identifier={}&X-Plex-Product=Cinlum&X-Plex-Platform={PLEX_PLATFORM}&X-Plex-Client-Identifier={}&X-Plex-Token={}",
                base,
                detail.item.id,
                bitrate,
                res,
                session_id,
                session_id,
                urlencoding(&self.client_id),
                token
            )
        };

        let (stream_url, is_direct_play) = if quality == TranscodeQuality::Original {
            (version_part_url(base, version, &server.access_token)?, true)
        } else {
            (hls_url.clone(), false)
        };

        let audio_streams = version
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Audio)
            .cloned()
            .collect();
        let subtitle_streams = version
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Subtitle)
            .cloned()
            .collect();

        let scrub_bif_url = Some(format!(
            "{}/library/parts/{}/indexes/sd?X-Plex-Token={}",
            base, version.part_id, token
        ));

        Ok(PlaybackSessionInfo {
            stream_url,
            hls_stream_url: Some(hls_url),
            container: version.container.clone(),
            is_direct_play,
            is_offline: false,
            headers: vec![KeyValue {
                key: "X-Plex-Token".into(),
                value: server.access_token.clone(),
            }],
            version_id: version.id.clone(),
            audio_streams,
            subtitle_streams,
            chapters: detail.chapters.clone(),
            markers: detail.markers.clone(),
            resume_position_ms: detail.item.view_offset_ms,
            next_item: None,
            scrub_bif_url,
            progress_owner: Some(server.into()),
        })
    }

    // Use the owning profile even when an old player's final report arrives
    // after a switch. Account discovery and downloads don't need this name.
    fn playback_name(&self, server: &ServerConnection) -> String {
        self.storage
            .as_ref()
            .and_then(|store| store.list_profiles().ok())
            .and_then(|profiles| profiles.into_iter().find(|p| p.id == server.profile_id))
            .map(|p| {
                p.name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(128)
                    .collect::<String>()
                    .trim()
                    .to_owned()
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| DEVICE.to_owned())
    }

    pub(crate) fn identify_playback(
        &self,
        server: &ServerConnection,
        session: &mut PlaybackSessionInfo,
    ) {
        let name = urlencoding(&self.playback_name(server));
        // Players may open the URL without forwarding custom HTTP headers.
        if session.is_direct_play {
            session.stream_url.push_str(&format!("&X-Plex-Product=Cinlum&X-Plex-Platform={PLEX_PLATFORM}&X-Plex-Client-Identifier={}", urlencoding(&self.client_id)));
        }
        for url in std::iter::once(&mut session.stream_url).chain(session.hls_stream_url.iter_mut())
        {
            url.push_str(&format!(
                "&X-Plex-Device={DEVICE}&X-Plex-Device-Name={name}"
            ));
        }
    }

    pub async fn report_progress(
        &self,
        server: &ServerConnection,
        item_id: &str,
        position_ms: i64,
        duration_ms: i64,
        state: &str,
    ) -> Result<()> {
        self.report_timeline(server, item_id, position_ms, duration_ms, state, None)
            .await
    }

    fn require_success(response: reqwest::Response) -> Result<()> {
        super::http_policy::confirmed_write(response).map(|_| ())
    }

    pub(crate) async fn report_timeline(
        &self,
        server: &ServerConnection,
        item_id: &str,
        position_ms: i64,
        duration_ms: i64,
        state: &str,
        updated: Option<i64>,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let item = urlencoding(item_id);
        let state = urlencoding(state);
        let mut url = format!(
            "{base}/:/timeline?ratingKey={item}&key=%2Flibrary%2Fmetadata%2F{item}&state={state}&time={position_ms}&duration={duration_ms}"
        );
        if let Some(timestamp) = updated {
            url.push_str(&format!("&offline=1&updated={timestamp}"));
        }
        let mut headers = self.base_headers(Some(&server.access_token));
        if updated.is_none()
            && let Ok(name) = header::HeaderValue::from_str(&self.playback_name(server))
        {
            headers.insert("X-Plex-Device-Name", name);
        }
        let response = self.write_http.get(url).headers(headers).send().await?;
        Self::require_success(response)
    }

    pub async fn set_watched(
        &self,
        server: &ServerConnection,
        item_id: &str,
        watched: bool,
    ) -> Result<()> {
        self.set_watched_after_route(server, item_id, watched, || Ok(()))
            .await
    }

    pub(crate) async fn set_watched_after_route(
        &self,
        server: &ServerConnection,
        item_id: &str,
        watched: bool,
        before_send: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let endpoint = if watched { "scrobble" } else { "unscrobble" };
        let url = format!(
            "{}/:/{}?identifier=com.plexapp.plugins.library&key={}",
            base, endpoint, item_id
        );
        before_send()?;
        let response = self
            .write_http
            .get(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        // A reverse proxy may serve /identity but refuse the history path.
        // An unmarked refusal cannot release an older checkpoint.
        let status = response.status();
        if route.linked && (status.is_client_error() || status.is_redirection()) {
            let from_plex = response
                .headers()
                .get("x-plex-machine-identifier")
                .is_some_and(|id| id.as_bytes() == server.machine_id.as_bytes());
            if status.is_redirection() || !from_plex {
                return Err(CinlumError::Network {
                    message: format!(
                        "Plex did not confirm the watched change ({status}). It remains queued for sync."
                    ),
                });
            }
        }
        super::http_policy::confirmed_watch_write(response)
    }

    pub async fn search_subtitles(
        &self,
        server: &ServerConnection,
        item_id: &str,
        language: &str,
        query: Option<&str>,
    ) -> Result<Vec<SubtitleSearchResult>> {
        let mut path = format!(
            "/library/metadata/{}/subtitles?language={}",
            item_id,
            urlencoding(language)
        );
        if let Some(q) = query
            && !q.is_empty()
        {
            path.push_str(&format!("&title={}", urlencoding(q)));
        }
        let json = self.get_json(server, &path).await?;
        let mut results = Vec::new();
        if let Some(arr) = json["MediaContainer"]["Stream"].as_array() {
            for s in arr {
                results.push(SubtitleSearchResult {
                    id: s["key"].as_str().unwrap_or("").to_string(),
                    title: s["title"].as_str().unwrap_or("Subtitle").to_string(),
                    language: s["language"].as_str().unwrap_or(language).to_string(),
                    codec: s["codec"].as_str().unwrap_or("srt").to_string(),
                    score: s["score"].as_i64().unwrap_or(0) as i32,
                    hearing_impaired: s["hearingImpaired"].as_bool().unwrap_or(false),
                    download_key: s["key"].as_str().unwrap_or("").to_string(),
                });
            }
        }
        Ok(results)
    }

    pub async fn download_subtitle(
        &self,
        server: &ServerConnection,
        item_id: &str,
        download_key: &str,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let url = format!(
            "{}/library/metadata/{}/subtitles?key={}",
            base,
            item_id,
            urlencoding(download_key)
        );
        let response = self
            .write_http
            .put(&url)
            .body("")
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn edit_metadata(
        &self,
        server: &ServerConnection,
        item_id: &str,
        payload: &MetadataEditFields,
    ) -> Result<()> {
        let mut qs = vec![format!("id={}", urlencoding(item_id))];
        if let Some(title) = &payload.title {
            qs.push(format!("title.value={}", urlencoding(title)));
            qs.push("title.locked=1".into());
        }
        if let Some(st) = &payload.sort_title {
            qs.push(format!("titleSort.value={}", urlencoding(st)));
        }
        if let Some(sum) = &payload.summary {
            qs.push(format!("summary.value={}", urlencoding(sum)));
        }
        if let Some(tag) = &payload.tagline {
            qs.push(format!("tagline.value={}", urlencoding(tag)));
        }
        if let Some(y) = payload.year {
            qs.push(format!("year.value={}", y));
        }
        if let Some(cr) = &payload.content_rating {
            qs.push(format!("contentRating.value={}", urlencoding(cr)));
        }
        // Legacy clients submit the entire list. Sparse edits omit untouched genres.
        if let Some(proposed) = &payload.genres {
            let path = format!("/library/metadata/{}", urlencoding(item_id));
            // A linked write endpoint may support PUT without serving metadata.
            let current = self.get_json(server, &path).await?;
            let metadata = current["MediaContainer"]["Metadata"]
                .as_array()
                .and_then(|items| items.first())
                .ok_or_else(|| CinlumError::NotFound {
                    message: "The Plex item is no longer available.".into(),
                })?;
            let genres = metadata["Genre"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|g| g["tag"].as_str());
            if !genres.eq(proposed.iter().map(String::as_str)) {
                return Err(CinlumError::InvalidInput {
                message: "Changing genres is not supported. Reload the Plex item before editing other fields.".into(),
            });
            }
        }
        if qs.len() == 1 {
            return Ok(());
        }
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let url = format!(
            "{}/library/metadata/{}?{}",
            base,
            urlencoding(item_id),
            qs.join("&")
        );
        let response = self
            .write_http
            .put(&url)
            .body("")
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn get_instant_mix(
        &self,
        server: &ServerConnection,
        item_id: &str,
    ) -> Result<Vec<MediaItem>> {
        let path = format!("/library/metadata/{}/station", item_id);
        let (json, resolved) = self.get_json_with_server(server, &path).await?;
        Ok(json["MediaContainer"]["Metadata"]
            .as_array()
            .map(|arr| arr.iter().map(|v| parse_plex_item(&resolved, v)).collect())
            .unwrap_or_default())
    }

    fn lyric_stream(versions: &[MediaVersion]) -> Option<(&MediaStream, &str)> {
        versions.first()?.streams.iter().find_map(|stream| {
            let url = stream.external_url.as_deref()?.trim();
            (stream.kind == StreamKind::Lyrics
                && !url.is_empty()
                && (stream.codec.eq_ignore_ascii_case("lrc")
                    || stream.codec.eq_ignore_ascii_case("txt")))
            .then_some((stream, url))
        })
    }

    pub async fn get_lyrics(
        &self,
        server: &ServerConnection,
        detail: &MediaDetail,
    ) -> Result<Vec<LyricsLine>> {
        if let Some((stream, url)) = Self::lyric_stream(&detail.versions) {
            let response = if super::http_policy::same_http_origin(&server.base_url, url) {
                let route = self.verified_base(server).await?;
                if !routes::same_route(&route.base, &server.base_url) {
                    return Err(CinlumError::Network {
                        message: "Plex route changed. Reload this track.".into(),
                    });
                }
                self.http
                    .get(url)
                    .headers(self.base_headers(Some(&server.access_token)))
                    .send()
                    .await?
            } else {
                self.external_http.get(url).send().await?
            }
            .error_for_status()?;
            let bytes = read_lyric_body(response, MAX_LYRIC_BYTES).await?;
            return Ok(crate::services::lyrics::parse_for_codec(
                &String::from_utf8_lossy(&bytes),
                &stream.codec,
            ));
        }
        Ok(Vec::new())
    }

    pub async fn get_live_tv_channels(
        &self,
        server: &ServerConnection,
    ) -> Result<Vec<LiveTvChannel>> {
        self.load_live_tv_lineup(server, false)
            .await
            .map(|lineup| lineup.channels)
    }

    pub(crate) async fn live_tv_lineup(&self, server: &ServerConnection) -> Result<LiveTvLineup> {
        self.load_live_tv_lineup(server, true).await
    }

    async fn load_live_tv_lineup(
        &self,
        server: &ServerConnection,
        retain_failed_tuners: bool,
    ) -> Result<LiveTvLineup> {
        let dvrs = plex_inventory_rows(self.get_json(server, "/livetv/dvrs").await?, "Dvr")?;
        let mut channels = Vec::new();
        let mut failure = None;
        let mut refreshed = false;
        let mut failed_tuners = Vec::new();
        let mut failed_keys = Vec::new();
        let mut failed_ids = Vec::new();
        let mut lineups = std::collections::HashMap::new();
        let mut tuners = std::collections::HashSet::new();
        for dvr in &dvrs {
            let lineup = dvr["lineup"].as_str().expect("validated DVR lineup").trim();
            let dvr_key = dvr["key"]
                .as_u64()
                .or_else(|| dvr["key"].as_str()?.parse().ok());
            // A missing or nonnumeric key cannot distinguish two tuners
            // on the same lineup. Emit that guide only once in this case.
            if !tuners.insert((lineup, dvr_key)) {
                continue;
            }
            // The request is scoped to the lineup, not the tuner. All DVRs
            // sharing it must see the same refresh result, including errors.
            if let std::collections::hash_map::Entry::Vacant(slot) = lineups.entry(lineup) {
                let path = format!("/livetv/epg/channels?lineup={}", urlencoding(lineup));
                slot.insert(
                    match self.get_json_with_server(server, &path).await.and_then(
                        |(json, resolved)| Ok((plex_inventory_rows(json, "Channel")?, resolved)),
                    ) {
                        Ok(rows) => Some(rows),
                        Err(error) => {
                            failure = Some(error);
                            failed_ids.push(lineup.to_owned());
                            None
                        }
                    },
                );
            }
            let Some((rows, resolved)) = &lineups[lineup] else {
                failed_tuners.push(LiveTvTuner {
                    server_id: server.id.clone(),
                    lineup_id: lineup.to_owned(),
                    dvr_key,
                });
                failed_keys.extend(dvr_key);
                continue;
            };
            refreshed = true;
            for ch in rows {
                channels.push(LiveTvChannel {
                    id: plex_channel_id(ch).expect("validated guide row").to_owned(),
                    server_id: server.id.clone(),
                    server_name: server.name.clone(),
                    number: ch["vcn"].as_str().unwrap_or("").to_string(),
                    call_sign: ch["callSign"].as_str().unwrap_or("").to_string(),
                    name: ch["title"].as_str().unwrap_or("Channel").to_string(),
                    thumb_url: Self::image_url(resolved, ch["thumb"].as_str()),
                    is_favorite: ch["favorite"].as_bool().unwrap_or(false),
                    current_program: None,
                    dvr_key,
                    lineup_id: Some(lineup.to_owned()),
                });
            }
        }
        let mut failed_server_ids = Vec::new();
        let mut failed_dvr_keys = std::collections::HashMap::new();
        let mut failed_lineup_ids = std::collections::HashMap::new();
        if let Some(error) = failure {
            // The DVR list is authoritative even when every guide failed.
            // Channel-only callers cannot use the per-tuner failure details.
            if !refreshed && !retain_failed_tuners {
                return Err(error);
            }
            failed_server_ids.push(server.id.clone());
            failed_dvr_keys.insert(server.id.clone(), failed_keys);
            failed_lineup_ids.insert(server.id.clone(), failed_ids);
        }
        Ok(LiveTvLineup {
            channels,
            failed_server_ids,
            failed_dvr_keys,
            failed_lineup_ids,
            failed_tuners,
        })
    }

    pub async fn get_dvr_recordings(&self, server: &ServerConnection) -> Result<Vec<DvrRecording>> {
        let json = self
            .get_json(server, "/media/subscriptions/scheduled")
            .await?;
        let mut recs = Vec::new();
        if let Some(arr) = json["MediaContainer"]["MediaGrabOperation"].as_array() {
            for op in arr {
                recs.push(DvrRecording {
                    id: op["key"].as_str().unwrap_or("").to_string(),
                    server_id: server.id.clone(),
                    title: op["Metadata"]["title"]
                        .as_str()
                        .unwrap_or("Scheduled Recording")
                        .to_string(),
                    channel_name: op["Metadata"]["Media"][0]["channelCallSign"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    start_epoch: op["Metadata"]["Media"][0]["beginsAt"].as_i64().unwrap_or(0),
                    end_epoch: op["Metadata"]["Media"][0]["endsAt"].as_i64().unwrap_or(0),
                    status: op["status"].as_str().unwrap_or("scheduled").to_string(),
                    is_series_rule: false,
                });
            }
        }
        Ok(recs)
    }

    // ---- Plex Server Admin APIs ----

    pub(crate) async fn active_sessions(
        &self,
        server: &ServerConnection,
        libraries: &[LibrarySection],
    ) -> Result<Vec<AdminActiveSession>> {
        let (json, resolved) = self
            .get_json_with_server(server, "/status/sessions")
            .await?;
        Ok(self.session_rows(plex_inventory_rows(json, "Metadata")?, &resolved, libraries))
    }

    fn session_rows(
        &self,
        sessions: Vec<Value>,
        session_server: &ServerConnection,
        libraries: &[LibrarySection],
    ) -> Vec<AdminActiveSession> {
        sessions
            .into_iter()
            .map(|m| {
                let player = &m["Player"];
                let user = &m["User"];
                let session = &m["Session"];
                let transcode = m["TranscodeSession"].as_object();
                let media_part = m["Media"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|md| md["Part"].as_array())
                    .and_then(|p| p.first());
                let decision = media_part
                    .and_then(|p| p["decision"].as_str())
                    .unwrap_or("directplay");
                let video_decision = transcode
                    .and_then(|t| t.get("videoDecision"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(decision)
                    .to_string();
                let audio_decision = transcode
                    .and_then(|t| t.get("audioDecision"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(decision)
                    .to_string();
                let is_transcoding = transcode.is_some()
                    || video_decision.to_lowercase().contains("transcode")
                    || audio_decision.to_lowercase().contains("transcode");

                let subtitle = if m["type"].as_str() == Some("episode") {
                    let gp = m["grandparentTitle"].as_str().unwrap_or("");
                    let s = m["parentIndex"].as_i64().unwrap_or(0);
                    let e = m["index"].as_i64().unwrap_or(0);
                    Some(format!("{} • S{:02}E{:02}", gp, s, e))
                } else {
                    m["year"].as_i64().map(|y| y.to_string())
                };

                AdminActiveSession {
                    current_client: player["machineIdentifier"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .map(|id| id == self.client_id),
                    library_title: session_library(&m, libraries),
                    session_id: session["id"].as_str().unwrap_or("").to_string(),
                    item_id: m["ratingKey"].as_str().unwrap_or("").to_string(),
                    title: m["title"].as_str().unwrap_or("Untitled").to_string(),
                    subtitle,
                    user_name: user["title"].as_str().unwrap_or("Unknown").to_string(),
                    user_thumb: Self::image_url_sized(
                        session_server,
                        user["thumb"].as_str(),
                        256,
                        256,
                    ),
                    player_name: player["title"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| player["product"].as_str())
                        .unwrap_or("Player")
                        .to_string(),
                    player_platform: player["platform"].as_str().unwrap_or("").to_string(),
                    player_state: player["state"].as_str().unwrap_or("playing").to_string(),
                    view_offset_ms: m["viewOffset"].as_i64().unwrap_or(0),
                    duration_ms: m["duration"].as_i64().unwrap_or(0),
                    is_transcoding,
                    video_decision,
                    audio_decision,
                    bandwidth_kbps: session["bandwidth"].as_i64().unwrap_or(0),
                    location: session["location"].as_str().unwrap_or("lan").to_string(),
                    thumb_url: Self::image_url(
                        session_server,
                        m["grandparentThumb"]
                            .as_str()
                            .or_else(|| m["thumb"].as_str()),
                    ),
                }
            })
            .collect()
    }

    pub async fn get_admin_dashboard(
        &self,
        server: &ServerConnection,
        account_token: &str,
    ) -> Result<AdminDashboardSnapshot> {
        let shared_servers_url = format!(
            "{}/api/servers/{}/shared_servers",
            self.account_base, server.machine_id
        );
        let catalog_url = format!("{}/api/servers/{}", self.account_base, server.machine_id);
        let (sessions_res, acts_res, hist_res, accts_res, libs_res, home_res, shared_res,catalog_res) = tokio::join!(
            self.get_json_with_server(server, "/status/sessions"),
            self.get_json(server, "/activities"),
            self.get_json_with_server(
                server,
                "/status/sessions/history/all?sort=viewedAt:desc&X-Plex-Container-Start=0&X-Plex-Container-Size=40"
            ),
            self.get_json(server, "/accounts"),
            self.get_libraries(server),
            self.home_members(account_token),
            self.get_plex_tv_text(&shared_servers_url, account_token),
            self.get_plex_tv_text(&catalog_url, account_token),
        );

        // A failed server request must never look like an empty, healthy dashboard.
        let (sessions, session_server) = sessions_res?;
        let sessions = plex_inventory_rows(sessions, "Metadata")?;
        let mut account_map = std::collections::HashMap::<i64, String>::new();
        if let Ok(accts) = accts_res
            && let Some(arr) = accts["MediaContainer"]["Account"].as_array()
        {
            for a in arr {
                if let (Some(id), Some(name)) = (a["id"].as_i64(), a["name"].as_str()) {
                    account_map.insert(id, name.to_string());
                }
            }
        }

        let libraries = libs_res.unwrap_or_default();
        let active_sessions = self.session_rows(sessions, &session_server, &libraries);

        let rows = acts_res.and_then(|json| plex_container_rows(json, "Activity"));
        let activities_loaded = rows.is_ok();
        let activities = rows
            .unwrap_or_default()
            .into_iter()
            .map(|a| AdminActivity {
                uuid: a["uuid"].as_str().unwrap_or("").to_string(),
                title: a["title"].as_str().unwrap_or("Activity").to_string(),
                subtitle: a["subtitle"].as_str().unwrap_or("").to_string(),
                progress: a["progress"].as_f64().unwrap_or(0.0),
            })
            .collect();

        let history = hist_res.and_then(|(json, history_server)| {
            let (rows, total) = history_page(json)?;
            let recent_history = rows
                .iter()
                .map(|h| {
                    let acct_id = h["accountID"].as_i64().unwrap_or(0);
                    let user_name = account_map
                        .get(&acct_id)
                        .cloned()
                        .unwrap_or_else(|| format!("User #{}", acct_id));
                    let subtitle = h["grandparentTitle"].as_str().map(|s| s.to_string());
                    AdminHistoryEntry {
                        history_id: h["historyKey"].as_str().unwrap_or("").to_string(),
                        item_id: h["ratingKey"].as_str().unwrap_or("").to_string(),
                        title: h["title"].as_str().unwrap_or("Untitled").to_string(),
                        subtitle,
                        media_type: h["type"].as_str().unwrap_or("movie").to_string(),
                        user_name,
                        viewed_at_epoch: h["viewedAt"].as_i64().unwrap_or(0),
                        thumb_url: Self::image_url(
                            &history_server,
                            h["grandparentThumb"]
                                .as_str()
                                .or_else(|| h["thumb"].as_str()),
                        ),
                    }
                })
                .collect();
            Ok((recent_history, total))
        });
        let history_loaded = history.is_ok();
        let (recent_history, total_history_count) = history.unwrap_or((Vec::new(), -1));

        // An unavailable or malformed response cannot establish that the
        // user has no share. Keep lookup status separate from row counts.
        let shares = shared_res.ok().and_then(|xml| shared_servers(&xml));
        let shared_servers_loaded = shares.is_some();
        let shared_map = shares.unwrap_or_default();
        let catalog = catalog_res.ok().and_then(|xml| shareable_catalog(&xml));

        let mut users = Vec::new();
        let mut seen_user_ids = std::collections::HashSet::<String>::new();

        if let Ok(home_json) = home_res
            && let Some(arr) = home_rows(&home_json)
        {
            for u in arr {
                let uid = home_user_id(u).unwrap_or_default();
                seen_user_ids.insert(uid.clone());
                let is_admin = u["admin"].as_bool().unwrap_or(false);
                let is_restricted = u["restricted"].as_bool().unwrap_or(false);
                let shared = shared_map.get(&uid);
                users.push(AdminManagedUser {
                    user_id: uid,
                    uuid: u["uuid"].as_str().unwrap_or("").to_string(),
                    name: u["title"]
                        .as_str()
                        .or_else(|| u["username"].as_str())
                        .unwrap_or("User")
                        .to_string(),
                    username: u["username"].as_str().unwrap_or("").to_string(),
                    thumb_url: u["thumb"].as_str().map(|s| s.to_string()),
                    is_admin,
                    is_managed: is_restricted,
                    is_restricted,
                    is_pin_protected: plex_flag(&u["protected"]),
                    shared_server_id: shared.map(|s| s.id.clone()),
                    all_libraries: is_admin || shared.map(|s| s.all_libraries).unwrap_or(false),
                    allow_sync: is_admin || shared.map(|s| s.allow_sync).unwrap_or(false),
                    allow_channels: is_admin || shared.map(|s| s.allow_channels).unwrap_or(false),
                    allow_tuners: is_admin || shared.map(|s| s.allow_tuners).unwrap_or(false),
                    allow_camera_upload: shared.map(|s| s.allow_camera_upload).unwrap_or(false),
                    allow_subtitle_admin: is_admin
                        || shared.map(|s| s.allow_subtitle_admin).unwrap_or(false),
                    filter_movies: shared.map(|s| s.filter_movies.clone()).unwrap_or_default(),
                    filter_television: shared
                        .map(|s| s.filter_television.clone())
                        .unwrap_or_default(),
                    filter_music: shared.map(|s| s.filter_music.clone()).unwrap_or_default(),
                    sections: shared.map(|s| s.sections.clone()).unwrap_or_default(),
                });
            }
        }

        // Also include external shared friends who aren't in Plex Home
        for (uid, s) in &shared_map {
            if seen_user_ids.contains(uid) {
                continue;
            }
            users.push(AdminManagedUser {
                user_id: uid.clone(),
                uuid: String::new(),
                name: if s.username.is_empty() {
                    format!("Shared User #{}", uid)
                } else {
                    s.username.clone()
                },
                username: s.username.clone(),
                thumb_url: None,
                is_admin: false,
                is_managed: false,
                is_restricted: false,
                is_pin_protected: false,
                shared_server_id: Some(s.id.clone()),
                all_libraries: s.all_libraries,
                allow_sync: s.allow_sync,
                allow_channels: s.allow_channels,
                allow_tuners: s.allow_tuners,
                allow_camera_upload: s.allow_camera_upload,
                allow_subtitle_admin: s.allow_subtitle_admin,
                filter_movies: s.filter_movies.clone(),
                filter_television: s.filter_television.clone(),
                filter_music: s.filter_music.clone(),
                sections: s.sections.clone(),
            });
        }

        Ok(AdminDashboardSnapshot {
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            active_sessions,
            activities,
            activities_loaded,
            recent_history,
            libraries,
            shared_servers_loaded,
            shareable_sections_loaded: catalog.is_some(),
            shareable_sections: catalog.unwrap_or_default(),
            users,
            total_history_count,
            history_loaded,
        })
    }

    async fn get_plex_tv_text(&self, url: &str, token: &str) -> Result<String> {
        let response = self
            .http
            .get(url)
            .headers(self.base_headers(Some(token)))
            .header(header::ACCEPT, "application/xml")
            .send()
            .await?
            .error_for_status()?;
        if !response.status().is_success() {
            return Err(CinlumError::Protocol {
                message: "Failed to fetch Plex sharing information.".into(),
            });
        }
        Ok(response.text().await?)
    }

    pub async fn terminate_session(
        &self,
        server: &ServerConnection,
        session_id: &str,
        reason: &str,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let url = format!(
            "{}/status/sessions/terminate?sessionId={}&reason={}",
            base,
            urlencoding(session_id),
            urlencoding(reason)
        );
        let response = self
            .write_http
            .get(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn update_shared_server_access(
        &self,
        server: &ServerConnection,
        update: &AdminUserAccessUpdate,
    ) -> Result<()> {
        let url = format!(
            "{}/api/v2/shared_servers/{}",
            self.account_base, update.shared_server_id
        );
        let body = update.share_body(&server.machine_id);
        let response = self
            .write_http
            .post(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .json(&body)
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn create_managed_user(
        &self,
        server: &ServerConnection,
        name: &str,
        library_section_ids: &[i64],
        pin: Option<&str>,
    ) -> Result<String> {
        validate_share_sections(library_section_ids)?;
        let url = format!(
            "{}/api/v2/home/users?title={}",
            self.account_base,
            urlencoding(name)
        );
        let uncertain = || {
            CinlumError::ManagedUserCreationUncertain {
            message: "Plex may have created this profile. Check Profiles before trying again. If it appears, finish setting up its PIN and library access there.".into(),
        }
        };
        let response = self
            .write_http
            .post(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await
            .map_err(|error| {
                if error.is_builder() || error.is_connect() {
                    CinlumError::from(error)
                } else {
                    uncertain()
                }
            })?;
        // A client rejection is definitive. A timeout, proxy/server failure,
        // or unreadable success can arrive after Plex committed the create.
        let status = response.status();
        if status.is_client_error() && status != reqwest::StatusCode::REQUEST_TIMEOUT {
            response.error_for_status_ref()?;
        }
        if !status.is_success() {
            return Err(uncertain());
        }
        let resp: Value = response.json().await.map_err(|_| uncertain())?;
        let new_user_id = resp["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(uncertain)?;
        if let Some(pin) = pin {
            self.set_managed_pin_by_id(&server.access_token, &new_user_id.to_string(), pin)
                .await
                .map_err(|_| CinlumError::ManagedUserCreated {
                    user_id: new_user_id.to_string(),
                    recovery: "Set the PIN on this profile before granting library access.".into(),
                })?;
        }
        self.create_user_share(server, new_user_id, library_section_ids)
            .await
            .map_err(|_| CinlumError::ManagedUserCreated {
                user_id: new_user_id.to_string(),
                recovery: "Open Manage Libraries on this profile to retry sharing.".into(),
            })?;
        Ok(new_user_id.to_string())
    }

    pub async fn create_user_share(
        &self,
        server: &ServerConnection,
        new_user_id: i64,
        library_section_ids: &[i64],
    ) -> Result<()> {
        self.create_user_share_with_access(
            server,
            new_user_id,
            &AdminUserAccessUpdate::initial_share(library_section_ids.to_vec()),
        )
        .await
    }

    pub(crate) async fn create_user_share_with_access(
        &self,
        server: &ServerConnection,
        new_user_id: i64,
        update: &AdminUserAccessUpdate,
    ) -> Result<()> {
        validate_share_sections(&update.library_section_ids)?;
        let mut share_body = update.share_body(&server.machine_id);
        share_body["invitedId"] = new_user_id.into();
        let response = self
            .write_http
            .post(format!("{}/api/v2/shared_servers", self.account_base))
            .headers(self.base_headers(Some(&server.access_token)))
            .json(&share_body)
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn delete_managed_user(
        &self,
        server: &ServerConnection,
        user_id: &str,
    ) -> Result<()> {
        if !user_id.bytes().all(|byte| byte.is_ascii_digit())
            || !user_id.parse::<i64>().is_ok_and(|id| id > 0)
        {
            return Err(CinlumError::InvalidInput {
                message: "Select a Plex Home user.".into(),
            });
        }
        let url = format!("{}/api/v2/home/users/{}", self.account_base, user_id);
        let response = self
            .write_http
            .delete(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn scan_library(
        &self,
        server: &ServerConnection,
        library_id: &str,
        force_metadata: bool,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let url = if force_metadata {
            format!("{}/library/sections/{}/refresh?force=1", base, library_id)
        } else {
            format!("{}/library/sections/{}/refresh", base, library_id)
        };
        let response = self
            .write_http
            .get(&url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn empty_trash(&self, server: &ServerConnection, library_id: &str) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let url = format!("{}/library/sections/{}/emptyTrash", base, library_id);
        let response = self
            .write_http
            .put(&url)
            .body("")
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }

    pub async fn run_server_maintenance(
        &self,
        server: &ServerConnection,
        action: &str,
    ) -> Result<()> {
        let route = self.server_write_base(server).await?;
        let base = route.base.trim_end_matches('/');
        let path = match action {
            "optimize" => "/butler/OptimizeDatabase",
            "clean_bundles" => "/butler/CleanOldBundles",
            _ => {
                return Err(CinlumError::InvalidInput {
                    message: format!("Unknown maintenance action '{}'", action),
                });
            }
        };
        let response = self
            .write_http
            .post(format!("{}{}", base, path))
            .body("")
            .header(header::CONTENT_LENGTH, "0")
            .timeout(Duration::from_secs(12))
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        Self::require_success(response)
    }
}

#[derive(Debug, Clone)]
pub struct ParsedSharedServer {
    pub id: String,
    pub user_id: String,
    pub username: String,
    pub all_libraries: bool,
    pub allow_sync: bool,
    pub allow_channels: bool,
    pub allow_tuners: bool,
    pub allow_camera_upload: bool,
    pub allow_subtitle_admin: bool,
    pub filter_movies: String,
    pub filter_television: String,
    pub filter_music: String,
    pub sections: Vec<AdminSectionAccess>,
}

fn extract_attr(xml: &str, name: &str) -> Option<String> {
    let marker = format!("{name}=\"");
    xml.split_once(&marker)?
        .1
        .split_once('"')
        .map(|(value, _)| value.to_string())
}

impl AdminUserAccessUpdate {
    pub(crate) fn initial_share(library_section_ids: Vec<i64>) -> Self {
        Self {
            library_section_ids,
            shared_server_id: String::new(),
            allow_sync: true,
            allow_channels: false,
            allow_tuners: false,
            allow_camera_upload: false,
            allow_subtitle_admin: false,
            filter_movies: String::new(),
            filter_television: String::new(),
            filter_music: String::new(),
        }
    }

    fn share_body(&self, machine_id: &str) -> Value {
        serde_json::json!({
            "machineIdentifier": machine_id,
            "librarySectionIds": self.library_section_ids,
            "settings": {
                "allowSync": self.allow_sync,
                "allowChannels": self.allow_channels,
                "allowTuners": self.allow_tuners,
                "allowCameraUpload": self.allow_camera_upload,
                "allowSubtitleAdmin": self.allow_subtitle_admin,
                "filterMovies": self.filter_movies,
                "filterTelevision": self.filter_television,
                "filterMusic": self.filter_music,
            }
        })
    }
}

#[test]
fn first_share_serializes_the_selected_permissions_and_content_filters() {
    let mut access = AdminUserAccessUpdate::initial_share(vec![2, 6]);
    access.allow_sync = false;
    access.allow_tuners = true;
    access.filter_movies = "contentRating=G".into();
    access.filter_television = "contentRating=TV-G".into();
    access.filter_music = "label=kids".into();
    let payload = access.share_body("machine");
    assert_eq!(payload["librarySectionIds"], serde_json::json!([2, 6]));
    let permissions = &payload["settings"];
    assert_eq!(permissions["allowSync"], false);
    assert_eq!(permissions["allowTuners"], true);
    assert_eq!(permissions["filterMovies"], "contentRating=G");
    assert_eq!(permissions["filterTelevision"], "contentRating=TV-G");
    assert_eq!(permissions["filterMusic"], "label=kids");
}

fn validate_share_sections(ids: &[i64]) -> Result<()> {
    if ids.is_empty() || ids.iter().any(|id| *id <= 0) {
        return Err(CinlumError::InvalidInput {
            message: "Select at least one library to share.".into(),
        });
    }
    Ok(())
}

fn parse_sections(root: roxmltree::Node<'_, '_>) -> Option<Vec<AdminSectionAccess>> {
    root.descendants()
        .filter(|node| node.has_tag_name("Section"))
        .map(|section| {
            let section_id = section
                .attribute("id")?
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)?;
            Some(AdminSectionAccess {
                section_id,
                section_key: section.attribute("key").unwrap_or_default().into(),
                title: section.attribute("title").unwrap_or_default().into(),
                kind: section.attribute("type").unwrap_or_default().into(),
                is_shared: section.attribute("shared") == Some("1"),
            })
        })
        .collect()
}

fn shareable_catalog(xml: &str) -> Option<Vec<AdminSectionAccess>> {
    let document = roxmltree::Document::parse(xml).ok()?;
    let root = document.root_element();
    if !matches!(
        root.tag_name().name(),
        "MediaContainer" | "Server" | "Section"
    ) {
        return None;
    }
    parse_sections(root)
}

type SharedServers = std::collections::HashMap<String, ParsedSharedServer>;

fn shared_servers(xml: &str) -> Option<SharedServers> {
    let document = roxmltree::Document::parse(xml).ok()?;
    let root = document.root_element();
    if !matches!(root.tag_name().name(), "MediaContainer" | "SharedServer") {
        return None;
    }
    let mut map = SharedServers::new();
    for share in root
        .descendants()
        .filter(|node| node.has_tag_name("SharedServer"))
    {
        let attr = |name: &str| share.attribute(name).unwrap_or_default().to_owned();
        let user_id = share.attribute("userID").filter(|id| !id.is_empty())?;
        // A duplicate user would collapse two records into a single
        // access decision and make the inventory ambiguous.
        if map.contains_key(user_id) {
            return None;
        }
        map.insert(
            user_id.into(),
            ParsedSharedServer {
                id: attr("id"),
                user_id: user_id.into(),
                username: attr("username"),
                all_libraries: share.attribute("allLibraries") == Some("1"),
                allow_sync: share.attribute("allowSync") == Some("1"),
                allow_channels: share.attribute("allowChannels") == Some("1"),
                allow_tuners: share.attribute("allowTuners") == Some("1"),
                allow_camera_upload: share.attribute("allowCameraUpload") == Some("1"),
                allow_subtitle_admin: share.attribute("allowSubtitleAdmin") == Some("1"),
                filter_movies: attr("filterMovies"),
                filter_television: attr("filterTelevision"),
                filter_music: attr("filterMusic"),
                sections: parse_sections(share)?,
            },
        );
    }
    if root.has_tag_name("MediaContainer")
        && let Some(size) = root.attribute("size")
        && size.parse::<usize>().ok()? != map.len()
    {
        return None;
    }
    Some(map)
}

pub fn parse_shared_servers_xml(xml: &str) -> SharedServers {
    shared_servers(xml).unwrap_or_default()
}

#[test]
fn cloud_section_identifiers_are_independent_of_existing_shares() {
    let xml = r#"<Section id="42" key="3" title="Film/TV" type="movie" shared="1"/>"#;
    let sections = shareable_catalog(xml).unwrap();
    assert_eq!(sections[0].section_id, 42);
    assert_eq!(sections[0].section_key, "3");
    let shares =
        parse_shared_servers_xml(&format!(r#"<SharedServer userID="7">{xml}</SharedServer>"#));
    assert_eq!(shares["7"].sections[0].title, "Film/TV");
    assert!(validate_share_sections(&[]).is_err());
}

#[test]
fn shared_server_inventory_requires_the_declared_number_of_records() {
    for invalid in [
        r#"<MediaContainer size="1"/>"#,
        r#"<MediaContainer size="invalid"/>"#,
        r#"<MediaContainer size="0"><SharedServer userID="7"/></MediaContainer>"#,
        r#"<MediaContainer size="2"><SharedServer userID="7"/></MediaContainer>"#,
        r#"<MediaContainer size="1"><SharedServer userID="7"/><SharedServer userID="7"/></MediaContainer>"#,
    ] {
        assert!(shared_servers(invalid).is_none());
    }
    assert!(
        shared_servers(r#"<MediaContainer size="0"/>"#)
            .unwrap()
            .is_empty()
    );
    let shares = shared_servers(
        r#"<MediaContainer size="2">
        <SharedServer userID="7"><Section id="5"/></SharedServer>
        <SharedServer userID="8"/>
    </MediaContainer>"#,
    )
    .unwrap();
    assert_eq!(shares.len(), 2);
    assert_eq!(shares["7"].sections[0].section_id, 5);
}

#[test]
fn dashboard_distinguishes_empty_lookups_and_decodes_share_attributes_once() {
    let empty = r#"<MediaContainer size="0"/>"#;
    assert!(shared_servers(empty).unwrap().is_empty());
    assert!(shareable_catalog(empty).unwrap().is_empty());
    for invalid in ["", "<MediaContainer>", "<html/>"] {
        assert!(shared_servers(invalid).is_none());
        assert!(shareable_catalog(invalid).is_none());
    }
    assert!(shareable_catalog("<Server><Section id='bad'/></Server>").is_none());
    assert!(shared_servers("<MediaContainer><SharedServer/></MediaContainer>").is_none());
    let xml = r#"<MediaContainer>
        <SharedServer userID="7" id="22" username="A &amp; B"
            filterMovies="contentRating=G&amp;label=kids"
            filterMusic="literal=&amp;amp;" filterTelevision="title=&#x41;"/>
        <SharedServer userID="8" id="23"><Section id="5" title="A &amp; B"/></SharedServer>
    </MediaContainer>"#;
    let shares = shared_servers(xml).unwrap();
    assert_eq!(shares["8"].sections[0].title, "A & B");
    let share = &shares["7"];
    assert_eq!(share.username, "A & B");
    let mut access = AdminUserAccessUpdate::initial_share(vec![5]);
    access.filter_movies.clone_from(&share.filter_movies);
    access.filter_music.clone_from(&share.filter_music);
    access
        .filter_television
        .clone_from(&share.filter_television);
    let payload = access.share_body("machine");
    assert_eq!(
        payload["settings"]["filterMovies"],
        "contentRating=G&label=kids"
    );
    assert_eq!(payload["settings"]["filterMusic"], "literal=&amp;");
    assert_eq!(payload["settings"]["filterTelevision"], "title=A");
}

pub(crate) fn parse_plex_item(server: &ServerConnection, v: &Value) -> MediaItem {
    let media_type = match v["type"].as_str().unwrap_or("") {
        "movie" => MediaType::Movie,
        "show" => MediaType::Show,
        "season" => MediaType::Season,
        "episode" => MediaType::Episode,
        "artist" => MediaType::Artist,
        "album" => MediaType::Album,
        "track" => MediaType::Track,
        "collection" => MediaType::Collection,
        "playlist" => MediaType::Playlist,
        "photo" => MediaType::Photo,
        "clip" => MediaType::Clip,
        _ if v["key"].as_str().is_some_and(|key| {
            key.contains("/folder") || key.starts_with("folder?") || key.starts_with("folder/")
        }) =>
        {
            MediaType::Folder
        }
        _ => MediaType::Unknown,
    };

    let mut external_ids = ExternalIds {
        tmdb: None,
        tvdb: None,
        imdb: None,
        plex_guid: v["guid"].as_str().map(|s| s.to_string()),
    };
    if let Some(guids) = v["Guid"].as_array() {
        for g in guids {
            if let Some(id_str) = g["id"].as_str() {
                if let Some(val) = id_str.strip_prefix("tmdb://") {
                    external_ids.tmdb = Some(ExternalIds::canonical_tmdb(val));
                } else if let Some(val) = id_str.strip_prefix("tvdb://") {
                    external_ids.tvdb = Some(val.to_string());
                } else if let Some(val) = id_str.strip_prefix("imdb://") {
                    external_ids.imdb = Some(val.to_string());
                }
            }
        }
    }

    let artwork = |role: &str| {
        v["Image"].as_array()?.iter().find_map(|image| {
            let path = image["url"].as_str()?;
            (image["type"] == role && path.starts_with("/library/metadata/")).then_some(path)
        })
    };
    let first_media = v["Media"].as_array().and_then(|a| a.first());
    let badges = MediaBadges {
        resolution: first_media
            .and_then(|m| m["videoResolution"].as_str())
            .map(|s| s.to_uppercase()),
        is_hdr: first_media
            .and_then(|m| m["Part"].as_array())
            .and_then(|p| p.first())
            .and_then(|p| p["Stream"].as_array())
            .map(|streams| {
                streams.iter().any(|s| {
                    s["colorTrc"]
                        .as_str()
                        .map(|c| c == "smpte2084" || c == "arib-std-b67")
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false),
        is_dolby_vision: first_media
            .and_then(|m| m["Part"].as_array())
            .and_then(|p| p.first())
            .and_then(|p| p["Stream"].as_array())
            .map(|streams| {
                streams
                    .iter()
                    .any(|s| s["DOVIPresent"].as_bool().unwrap_or(false))
            })
            .unwrap_or(false),
        audio_codec: first_media
            .and_then(|m| m["audioCodec"].as_str())
            .map(|s| s.to_uppercase()),
        audio_channels: first_media
            .and_then(|m| m["audioChannels"].as_i64())
            .map(|ch| match ch {
                8 => "7.1".into(),
                6 => "5.1".into(),
                2 => "2.0".into(),
                n => format!("{}.0", n),
            }),
        is_atmos: first_media
            .and_then(|m| m["audioProfile"].as_str())
            .map(|s| s.to_lowercase().contains("atmos"))
            .unwrap_or(false),
    };

    let genres = v["Genre"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g["tag"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let view_count = v["viewCount"].as_i64().unwrap_or(0);
    let leaf_count = v["leafCount"].as_i64().map(|n| n as i32);
    let viewed_leaf_count = v["viewedLeafCount"].as_i64().map(|n| n as i32);
    let is_watched = if let (Some(l), Some(vl)) = (leaf_count, viewed_leaf_count) {
        l > 0 && vl >= l
    } else {
        view_count > 0
    };

    MediaItem {
        library_title: v["librarySectionTitle"].as_str().map(str::to_string),
        id: if media_type == MediaType::Folder {
            v["key"].as_str()
        } else {
            v["ratingKey"]
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .or_else(|| v["key"].as_str())
        }
        .unwrap_or("")
        .to_string(),
        server_id: server.id.clone(),
        server_name: server.name.clone(),
        server_type: ServerType::Plex,
        media_type,
        title: v["title"].as_str().unwrap_or("Untitled").to_string(),
        sort_title: v["titleSort"].as_str().map(str::to_string),
        subtitle: v["parentTitle"].as_str().map(|s| s.to_string()),
        summary: v["summary"].as_str().map(|s| s.to_string()),
        tagline: v["tagline"].as_str().map(|s| s.to_string()),
        year: v["year"].as_i64().map(|n| n as i32),
        content_rating: v["contentRating"].as_str().map(|s| s.to_string()),
        rating: v["rating"].as_f64(),
        audience_rating: v["audienceRating"].as_f64(),
        duration_ms: v["duration"].as_i64().unwrap_or(0),
        view_offset_ms: v["viewOffset"].as_i64().unwrap_or(0),
        is_watched,
        is_favorite: false,
        thumb_url: PlexClient::image_url_sized(
            server,
            v["thumb"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| v["parentThumb"].as_str())
                .or_else(|| v["grandparentThumb"].as_str()),
            if media_type == MediaType::Episode {
                640
            } else {
                420
            },
            if media_type == MediaType::Episode {
                360
            } else {
                630
            },
        ),
        art_url: PlexClient::image_url(
            server,
            v["art"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| v["parentArt"].as_str())
                .or_else(|| v["grandparentArt"].as_str()),
        ),
        square_art_url: PlexClient::image_url_sized(
            server,
            artwork("backgroundSquare"),
            1280,
            1280,
        ),
        clear_logo_url: PlexClient::image_url_sized(server, artwork("clearLogo"), 800, 320),
        parent_id: v["parentRatingKey"].as_str().map(|s| s.to_string()),
        parent_title: v["parentTitle"].as_str().map(|s| s.to_string()),
        grandparent_id: v["grandparentRatingKey"].as_str().map(|s| s.to_string()),
        grandparent_title: v["grandparentTitle"].as_str().map(|s| s.to_string()),
        index_number: v["index"].as_i64().map(|n| n as i32),
        parent_index_number: v["parentIndex"].as_i64().map(|n| n as i32),
        child_count: v["childCount"].as_i64().map(|n| n as i32),
        leaf_count,
        viewed_leaf_count,
        studio: v["studio"].as_str().map(|s| s.to_string()),
        genres,
        badges,
        external_ids,
        added_at: v["addedAt"].as_i64(),
        alternate_copies: Vec::new(),
    }
}

fn plex_identity_matches(identity: &Value, machine_id: &str) -> bool {
    !machine_id.trim().is_empty()
        && identity["MediaContainer"]["machineIdentifier"].as_str() == Some(machine_id)
}

fn plex_connection_key(server: &ServerConnection) -> String {
    // A cached route is evidence only for this expected machine and candidate set.
    serde_json::to_string(&(
        &server.profile_id,
        &server.id,
        &server.machine_id,
        &server.base_url,
        &server.alternate_urls,
        &server.access_token,
    ))
    .expect("Plex connection key contains only strings")
}

// Allow timestamps and line endings beyond the 4 MiB expanded text limit.
const MAX_LYRIC_BYTES: usize = 8 * 1024 * 1024;

async fn read_lyric_body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let length = response.content_length();
    let mut bytes = Vec::new();
    while bytes.len() < limit {
        let Some(chunk) = response.chunk().await? else {
            return Ok(bytes);
        };
        let remaining = limit - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
    }
    // Never wait for another chunk at the cap. Only a known exact length
    // establishes that an unterminated final line is complete here.
    if length != Some(limit as u64) {
        bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
    }
    Ok(bytes)
}

fn plex_channel_id(row: &Value) -> Option<&str> {
    ["key", "identifier", "vcn"]
        .into_iter()
        .find_map(|field| row[field].as_str().filter(|id| !id.trim().is_empty()))
}

fn history_page(json: Value) -> Result<(Vec<Value>, i64)> {
    let total = json["MediaContainer"]["totalSize"].as_i64();
    let rows = plex_container_rows(json, "Metadata")?;
    let count = rows.len() as i64;
    if total.is_some_and(|n| n < count || (count == 0 && n > 0)) {
        return Err(CinlumError::Protocol {
            message: "Incomplete Plex history page.".into(),
        });
    }
    // The FFI field is signed and nonoptional. A page length cannot
    // establish the total number of plays.
    Ok((rows, total.unwrap_or(-1)))
}

#[test]
fn dashboard_activities_require_a_valid_list_or_explicit_zero() {
    use serde_json::json;
    let parse = |value| plex_container_rows(value, "Activity");
    assert!(parse(json!({})).is_err());
    assert!(parse(json!({"MediaContainer":{"size":1,"Activity":[]}})).is_err());
    assert!(
        parse(json!({"MediaContainer":{"size":0}}))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        parse(json!({"MediaContainer":{"Activity":[{"uuid":"scan"}]}}))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn dashboard_history_distinguishes_empty_from_unavailable() {
    use serde_json::json;
    assert!(history_page(json!({})).is_err());
    assert!(history_page(json!({"MediaContainer":{"size":0,"totalSize":3}})).is_err());
    assert_eq!(
        history_page(json!({"MediaContainer":{"size":0}})).unwrap(),
        (vec![], -1)
    );
    assert_eq!(
        history_page(json!({"MediaContainer":{"size":0,"totalSize":0}})).unwrap(),
        (vec![], 0)
    );
    let row = json!({"title":"Test"});
    let page = history_page(json!({"MediaContainer":{"size":1,"Metadata":[row]}})).unwrap();
    assert_eq!(page, (vec![row], -1));
    assert_eq!(
        history_page(json!({"MediaContainer":{"Metadata":[{"title":"Test"}],"totalSize":42}}))
            .unwrap()
            .1,
        42
    );
}

fn session_library(row: &Value, libraries: &[LibrarySection]) -> Option<String> {
    if let Some(title) = row["librarySectionTitle"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(title.to_owned());
    }
    let id = match &row["librarySectionID"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.trim().is_empty() => s.trim().to_owned(),
        _ => return None,
    };
    libraries
        .iter()
        .find(|l| l.id == id)
        .map(|l| l.title.clone())
}

// Full inventories are authoritative for removals. A paged history response,
// in contrast, may legitimately advertise a larger total than this page.
fn plex_inventory_rows(json: Value, field: &str) -> Result<Vec<Value>> {
    let total = json["MediaContainer"].get("totalSize").cloned();
    let rows = plex_container_rows(json, field)?;
    if total.is_some_and(|n| n.as_u64() != Some(rows.len() as u64)) {
        return Err(CinlumError::Protocol {
            message: format!("Incomplete Plex {field} inventory."),
        });
    }
    Ok(rows)
}

fn plex_container_rows(mut json: Value, field: &str) -> Result<Vec<Value>> {
    let invalid = || CinlumError::Protocol {
        message: format!("Invalid Plex {field} container."),
    };
    let container = json
        .get_mut("MediaContainer")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?;
    let size = container
        .get("size")
        .map(|v| v.as_u64().ok_or_else(invalid))
        .transpose()?;
    match container.remove(field) {
        Some(Value::Array(rows))
            if size.is_none_or(|n| n == rows.len() as u64)
                && rows.iter().all(|row| match field {
                    // Cache retention needs the lineup as well as the DVR key.
                    // An incomplete inventory cannot confirm removed tuners.
                    "Dvr" => row["lineup"]
                        .as_str()
                        .is_some_and(|id| !id.trim().is_empty()),
                    "Channel" => plex_channel_id(row).is_some(),
                    _ => row.is_object(),
                }) =>
        {
            Ok(rows)
        }
        None if size == Some(0) => Ok(Vec::new()),
        _ => Err(invalid()),
    }
}

// Folder rows carry a navigation key, whereas older callers may already
// supply the parent token. Rebuild the query so paging and filters stay local.
fn plex_folder_parent(key: &str) -> Result<String> {
    let invalid = || CinlumError::InvalidInput {
        message: "Invalid Plex folder key.".into(),
    };
    let (path, query) = key.split_once('?').unwrap_or((key, ""));
    if path.ends_with("/folder") || path == "folder" && !query.is_empty() {
        return url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, value)| name == "parent" && !value.trim().is_empty())
            .map(|(_, value)| value.into_owned())
            .ok_or_else(invalid);
    }
    let token = path
        .strip_prefix("folder/")
        .or_else(|| path.rsplit_once("/folder/").map(|(_, token)| token))
        .unwrap_or(key);
    if token.trim().is_empty() || token.starts_with('/') {
        return Err(invalid());
    }
    Ok(token.to_owned())
}

fn plex_library_page(
    server: &ServerConnection,
    json: &Value,
    requested_offset: i32,
) -> Result<LibraryPage> {
    plex_item_page(server, json, requested_offset, None)
}

fn plex_item_page(
    server: &ServerConnection,
    json: &Value,
    requested_offset: i32,
    all_episodes: Option<&str>,
) -> Result<LibraryPage> {
    let invalid = || CinlumError::Protocol {
        message: "Invalid Plex library container.".into(),
    };
    let container = json
        .get("MediaContainer")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let count = |key| {
        container
            .get(key)
            .map(|v| v.as_u64().ok_or_else(invalid))
            .transpose()
    };
    let total = count("totalSize")?;
    let size = count("size")?;
    // Empty containers can omit both arrays. A folder page may include
    // directories alongside media, and size describes the entire page.
    let rows = |key| match container.get(key) {
        Some(value) => value.as_array().map(Vec::as_slice).ok_or_else(invalid),
        None => Ok(&[][..]),
    };
    let directories = rows("Directory")?;
    let metadata = rows("Metadata")?;
    // Plex includes the show's "All episodes" directory in size, but not
    // in childCount, totalSize or range offsets. It can recur on every page.
    let raw_count = (directories.len() + metadata.len()) as u64;
    let directories = directories
        .iter()
        .filter(|row| all_episodes.is_none_or(|key| row["key"].as_str() != Some(key)));
    let returned = (directories.clone().count() + metadata.len()) as u64;
    let offset = u64::try_from(requested_offset).map_err(|_| invalid())?;
    if (!container.contains_key("Directory")
        && !container.contains_key("Metadata")
        && size.is_none()
        && total.is_none())
        || count("offset")?.is_some_and(|start| start != offset)
        || size.is_some_and(|size| size != raw_count)
        || total.is_some_and(|total| total.saturating_sub(offset) < returned)
        || (returned == 0 && total.unwrap_or(0) > offset)
    {
        return Err(invalid());
    }
    let items = directories
        .chain(metadata)
        .map(|row| {
            let item = parse_plex_item(server, row);
            if item.id.trim().is_empty() {
                return Err(invalid());
            }
            Ok(item)
        })
        .collect::<Result<_>>()?;
    Ok(LibraryPage {
        items,
        total_count: total.map(|n| n.min(i32::MAX as u64) as i32),
    })
}

fn version_part_url(base: &str, version: &MediaVersion, token: &str) -> Result<String> {
    match version.part_key.as_deref().filter(|key| !key.is_empty()) {
        Some(key) => plex_part_url(base, key, token),
        None => plex_part_url(
            base,
            &format!("/library/parts/{}/file", version.part_id),
            token,
        ),
    }
}

fn plex_part_url(base: &str, part_key: &str, token: &str) -> Result<String> {
    let invalid = || CinlumError::Protocol {
        message: "Plex returned an invalid media part path or server address.".into(),
    };
    let provider = url::Url::parse(base).map_err(|_| invalid())?;
    if !matches!(provider.scheme(), "http" | "https")
        || provider.host_str().is_none()
        || provider.query().is_some()
        || provider.fragment().is_some()
        || !part_key.starts_with('/')
        || part_key.starts_with("//")
        || part_key.contains('\\')
        || part_key.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    // Plex Part keys are rooted paths within the configured server. Retain a
    // reverse-proxy prefix instead of Url::join discarding it for a rooted path.
    let mut media = url::Url::parse(&format!(
        "{}{}",
        provider.as_str().trim_end_matches('/'),
        part_key
    ))
    .map_err(|_| invalid())?;
    let prefix = format!("{}/", provider.path().trim_end_matches('/'));
    if !super::http_policy::same_http_origin(provider.as_str(), media.as_str())
        || !media.path().starts_with(&prefix)
        || media.fragment().is_some()
    {
        return Err(invalid());
    }
    // Preserve provider query parameters while owning the credential and
    // download parameters. Attach credentials only after origin/path validation.
    let query: Vec<_> = media
        .query_pairs()
        .filter(|(key, _)| {
            !key.eq_ignore_ascii_case("X-Plex-Token") && !key.eq_ignore_ascii_case("download")
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    media.set_query(None);
    media
        .query_pairs_mut()
        .extend_pairs(query)
        .append_pair("download", "0")
        .append_pair("X-Plex-Token", token);
    Ok(media.into())
}

fn home_rows(response: &Value) -> Option<&Vec<Value>> {
    response["users"].as_array().or_else(|| response.as_array())
}

fn home_user_id(user: &Value) -> Result<String> {
    user["id"]
        .as_i64()
        .map(|id| id.to_string())
        .or_else(|| user["id"].as_str().map(str::to_string))
        .ok_or_else(|| CinlumError::Protocol {
            message: "Plex profile has no user ID.".into(),
        })
}

fn plex_flag(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| value.as_i64() == Some(1) || value.as_str() == Some("1"))
}

#[cfg(test)]
fn parse_plex_versions(server: &ServerConnection, meta: &Value) -> Vec<MediaVersion> {
    parse_plex_versions_with_keys(server, meta, &mut PlaybackResources::default())
}

fn parse_plex_versions_with_keys(
    server: &ServerConnection,
    meta: &Value,
    resources: &mut PlaybackResources,
) -> Vec<MediaVersion> {
    let mut versions = Vec::new();
    if let Some(medias) = meta["Media"].as_array() {
        for (provider_index, m) in medias.iter().enumerate() {
            let part = match m["Part"].as_array().and_then(|p| p.first()) {
                Some(p) => p,
                None => continue,
            };
            let mut keys = Vec::new();
            let streams = part["Stream"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| {
                            let kind = match s["streamType"].as_i64().unwrap_or(0) {
                                1 => StreamKind::Video,
                                2 => StreamKind::Audio,
                                3 => StreamKind::Subtitle,
                                4 => StreamKind::Lyrics,
                                _ => return None,
                            };
                            let key = s["key"].as_str();
                            keys.push(key.map(str::to_owned));
                            Some(MediaStream {
                                id: s["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                                index: s["index"].as_i64().unwrap_or(0) as i32,
                                kind,
                                codec: s["codec"].as_str().unwrap_or("").to_string(),
                                display_title: s["extendedDisplayTitle"]
                                    .as_str()
                                    .or_else(|| s["displayTitle"].as_str())
                                    .unwrap_or("Track")
                                    .to_string(),
                                language: s["language"].as_str().map(|v| v.to_string()),
                                language_code: s["languageCode"].as_str().map(|v| v.to_string()),
                                is_default: plex_flag(&s["default"]),
                                is_forced: plex_flag(&s["forced"]),
                                is_selected: plex_flag(&s["selected"]),
                                is_external: key.is_some(),
                                external_url: PlexClient::resource_url(server, key),
                                bitrate: s["bitrate"].as_i64(),
                                channels: s["channels"].as_i64().map(|n| n as i32),
                                width: s["width"].as_i64().map(|n| n as i32),
                                height: s["height"].as_i64().map(|n| n as i32),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            resources.tracks.push(keys);
            let res = m["videoResolution"].as_str().map(|s| s.to_uppercase());
            let vcodec = m["videoCodec"].as_str().map(|s| s.to_uppercase());
            let title = format!(
                "{} {}",
                res.as_deref().unwrap_or("Original"),
                vcodec.as_deref().unwrap_or("")
            )
            .trim()
            .to_string();

            versions.push(MediaVersion {
                provider_index: u32::try_from(provider_index).ok(),
                id: m["id"].as_i64().map(|n| n.to_string()).unwrap_or_default(),
                part_id: part["id"]
                    .as_i64()
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                part_key: part["key"].as_str().map(|s| s.to_string()),
                title,
                file_path: part["file"].as_str().map(|s| s.to_string()),
                container: m["container"].as_str().map(|s| s.to_string()),
                size_bytes: part["size"].as_i64(),
                bitrate: m["bitrate"].as_i64(),
                video_resolution: res,
                video_codec: vcodec,
                audio_codec: m["audioCodec"].as_str().map(|s| s.to_uppercase()),
                audio_channels: m["audioChannels"].as_i64().map(|n| n as i32),
                streams,
            });
        }
    }
    versions
}

/// TMDB's catalog originals can be multi-megapixel posters. Fetch the display
/// variant before download/decode instead of resizing originals on every cold
/// library screen. Other hosts and already-sized assets retain their URLs.
fn display_sized_catalog_artwork(image: &str, role: &str, media_type: Option<&str>) -> String {
    let Ok(mut url) = url::Url::parse(image) else {
        return image.into();
    };
    if url.scheme() == "https"
        && url.host_str() == Some("image.tmdb.org")
        && let Some(file) = url
            .path()
            .strip_prefix("/t/p/original/")
            .filter(|file| !file.is_empty())
    {
        let size = if role == "art" {
            "w1280"
        } else if media_type == Some("episode") {
            "w780"
        } else {
            "w500"
        };
        let path = format!("/t/p/{size}/{file}");
        url.set_path(&path);
        return url.into();
    }
    image.into()
}

pub fn urlencoding(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

#[cfg(test)]
mod connection_validation_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn concurrent_route_checks_prefer_local_and_keep_relay_fallback() {
        use tokio::net::TcpListener;
        let client = PlexClient::new("fixture".into());
        for (local_machine, preferred) in [("expected", 0), ("different", 1)] {
            let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let urls = [&local, &relay].map(|s| format!("http://{}", s.local_addr().unwrap()));
            let fixture = async {
                serve_test_identity(&relay, "expected").await;
                tokio::time::sleep(Duration::from_millis(25)).await;
                serve_test_identity(&local, local_machine).await;
            };
            let (selected, ()) = tokio::join!(client.probe_urls(&urls, "expected"), fixture);
            assert_eq!(selected.as_ref(), Some(&urls[preferred]));
        }
    }

    #[test]
    fn identity_requires_the_expected_nonblank_machine() {
        let identity = json!({"MediaContainer":{"machineIdentifier":"expected-machine"}});
        assert!(plex_identity_matches(&identity, "expected-machine"));
        for expected in ["different-machine", "", " "] {
            assert!(!plex_identity_matches(&identity, expected));
        }
        for response in [
            json!(null),
            json!({"MediaContainer":{}}),
            json!({"MediaContainer":{"machineIdentifier":42}}),
            json!({"MediaContainer":{"machineIdentifier":""}}),
        ] {
            assert!(!plex_identity_matches(&response, "expected-machine"));
        }
    }

    #[test]
    fn route_cache_is_bound_to_machine_identity_and_advertised_candidates() {
        let server: ServerConnection = serde_json::from_value(json!({
            "id":"test","name":"test","server_type":"Plex",
            "base_url":"http://media.internal:32400/plex","alternate_urls":[],
            "access_token":"fixture-session","machine_id":"expected-machine",
            "is_owned":true,"is_online":true,"profile_id":"default"
        }))
        .unwrap();
        let original = plex_connection_key(&server);
        let mut changed = server.clone();
        changed.profile_id = "other-profile".into();
        assert_ne!(original, plex_connection_key(&changed));
        let mut changed = server.clone();
        changed.machine_id = "replacement-machine".into();
        assert_ne!(original, plex_connection_key(&changed));
        let mut changed = server.clone();
        changed
            .alternate_urls
            .push("https://media.example/plex".into());
        assert_ne!(original, plex_connection_key(&changed));
        let mut changed = server.clone();
        changed.access_token = "refreshed-fixture-session".into();
        assert_ne!(original, plex_connection_key(&changed));
        assert_eq!(original, plex_connection_key(&server));
    }

    #[test]
    fn part_urls_preserve_http_hosts_ports_and_reverse_proxy_prefixes() {
        for (base, expected_path) in [
            ("http://media.internal:32400", "/library/parts/7/file.mkv"),
            (
                "https://media.example:443/plex/",
                "/plex/library/parts/7/file.mkv",
            ),
            (
                "http://media.vpn/one/two",
                "/one/two/library/parts/7/file.mkv",
            ),
            ("http://[::1]:32400/plex", "/plex/library/parts/7/file.mkv"),
        ] {
            let media = url::Url::parse(
                &plex_part_url(base, "/library/parts/7/file.mkv", "fixture-session").unwrap(),
            )
            .unwrap();
            assert!(super::super::http_policy::same_http_origin(
                base,
                media.as_str()
            ));
            assert_eq!(media.path(), expected_path);
        }
    }

    #[test]
    fn part_query_preserves_values_and_sets_one_encoded_credential() {
        let media = url::Url::parse(
            &plex_part_url(
                "https://media.example/plex",
                "/library/parts/7/file.mkv?variant=one%20two&download=1&X-Plex-Token=obsolete",
                "fixture+session&value",
            )
            .unwrap(),
        )
        .unwrap();
        let query: Vec<_> = media
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(
            query,
            vec![
                ("variant".into(), "one two".into()),
                ("download".into(), "0".into()),
                ("X-Plex-Token".into(), "fixture+session&value".into()),
            ]
        );
    }

    #[test]
    fn malformed_part_paths_and_base_addresses_are_rejected_without_requests() {
        for part in [
            "library/parts/7/file.mkv",
            "https://media.example/library/parts/7/file.mkv",
            "//media.example/library/parts/7/file.mkv",
            "/library\\parts/7/file.mkv",
            "/library/parts/7/file.mkv#fragment",
            "/library/parts/7/\nfile.mkv",
            "/../outside/file.mkv",
        ] {
            assert!(plex_part_url("https://media.example/plex", part, "fixture-session").is_err());
        }
        for base in [
            "relative",
            "file:///plex",
            "https://media.example/plex?query=1",
            "https://media.example/plex#fragment",
        ] {
            assert!(plex_part_url(base, "/library/parts/7/file.mkv", "fixture-session").is_err());
        }
    }
}

#[cfg(test)]
pub(crate) async fn read_fixture_headers(
    socket: &mut (impl tokio::io::AsyncRead + Unpin),
) -> String {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut buffer = [0; 8192];
        let mut n = 0;
        while !buffer[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            assert!(n < buffer.len(), "fixture headers exceed 8192 bytes");
            let size = socket.read(&mut buffer[n..]).await.unwrap();
            assert_ne!(size, 0, "incomplete fixture headers");
            n += size;
        }
        String::from_utf8_lossy(&buffer[..n]).into_owned()
    })
    .await
    .expect("timed out waiting for fixture headers")
}

#[cfg(test)]
pub(crate) async fn serve_test_identity(listener: &tokio::net::TcpListener, id: &str) {
    use tokio::io::AsyncWriteExt;
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .expect("expected a Plex identity probe")
        .unwrap();
    let request = read_fixture_headers(&mut socket).await;
    assert!(request.starts_with("GET /identity "));
    let body = serde_json::json!({"MediaContainer":{"machineIdentifier":id}}).to_string();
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

#[cfg(test)]
mod detail_loading_tests {
    use super::*;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    fn fixture_server(base_url: String) -> ServerConnection {
        ServerConnection {
            plex_linked: false,
            id: "s".into(),
            name: "Test".into(),
            server_type: ServerType::Plex,
            base_url,
            alternate_urls: vec![],
            access_token: "fixture".into(),
            user_id: None,
            machine_id: "m".into(),
            is_owned: true,
            is_online: true,
            profile_id: "p".into(),
        }
    }

    #[test]
    fn mobile_artwork_preserves_the_original_banner_and_optional_server_images() {
        let server = fixture_server("https://media.example/plex".into());
        let mut metadata = serde_json::json!({
            "ratingKey":"7", "type":"show", "art":"/library/metadata/7/art/4",
            "Image":[
                {"type":"backgroundSquare", "url":""},
                {"type":"backgroundSquare", "url":"/library/metadata/7/squareArt/9"},
                {"type":"clearLogo", "url":"/library/metadata/7/clearLogo/3"}
            ]
        });
        let item = parse_plex_item(&server, &metadata);
        let banner = item.art_url.clone();
        let square = item.square_art_url.unwrap();
        assert!(square.contains("width=1280&height=1280"));
        assert!(square.contains("url=%2Flibrary%2Fmetadata%2F7%2FsquareArt%2F9"));
        assert!(item.clear_logo_url.unwrap().contains("clearLogo%2F3"));
        metadata["Image"] = serde_json::json!(null);
        let fallback = parse_plex_item(&server, &metadata);
        assert!(fallback.square_art_url.is_none() && fallback.clear_logo_url.is_none());
        assert_eq!(fallback.art_url, banner);
        assert!(banner.unwrap().contains("width=1600&height=900"));
        let mut old = serde_json::to_value(&fallback).unwrap();
        old.as_object_mut().unwrap().remove("square_art_url");
        let restored: MediaItem = serde_json::from_value(old).unwrap();
        assert!(restored.square_art_url.is_none());
    }

    async fn plex_responses(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (ServerConnection, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = fixture_server(format!("http://{}", listener.local_addr().unwrap()));
        let fixture = tokio::spawn(async move {
            serve_test_identity(&listener, "m").await;
            for (prefix, status, body) in responses {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(3), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let request = read_fixture_headers(&mut socket).await;
                assert!(request.starts_with(prefix), "Expected {prefix}");
                socket.write_all(format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        (server, fixture)
    }

    #[tokio::test]
    async fn rejected_plex_matches_restore_the_previous_catalog_check() {
        use item_actions::{Action, MetadataScope, Outcome};

        let rematch = "PUT /library/metadata/42/match?";
        let unmatch = "PUT /library/metadata/42/unmatch ";
        let (server, task) = plex_responses(vec![
            (rematch, "403 Forbidden", ""),
            (rematch, "503 Service Unavailable", ""),
            (rematch, "403 Forbidden", ""),
            (unmatch, "403 Forbidden", ""),
            ("PUT /library/metadata/42/refresh ", "200 OK", ""),
            ("PUT /library/metadata/42/analyze ", "200 OK", ""),
            (unmatch, "202 Accepted", ""),
            (rematch, "200 OK", ""),
        ])
        .await;
        let client = PlexClient::new("test".into());
        let storage = crate::storage::Storage::open(":memory:").unwrap();
        let key = MetadataScope::for_server(&server).item_key("42");
        let check = || storage.plex_match_check(&key).unwrap();
        let submit = |action| client.item_action(&server, "42", action, &storage);
        let change = |id| Action::Match {
            guid: format!("plex://movie/{id}"),
            name: "Film".into(),
        };

        assert!(matches!(
            submit(change("a")).await,
            Ok(Outcome::MatchRejected(403))
        ));
        assert!(check().is_none());
        assert!(submit(change("b")).await.is_err());
        for action in [
            change("c"),
            Action::Unmatch,
            Action::Refresh,
            Action::Analyze,
        ] {
            let rejection = matches!(action, Action::Match { .. } | Action::Unmatch);
            let result = submit(action).await.unwrap();
            assert_eq!(matches!(result, Outcome::MatchRejected(403)), rejection);
            let pending = check().unwrap();
            assert!(pending.allows(Some("plex://movie/b")));
            assert!(!pending.allows(Some("plex://movie/a")));
            assert!(!pending.allows(Some("plex://movie/c")));
        }
        assert!(submit(Action::Unmatch).await.is_err());
        assert!(!check().unwrap().allows(Some("plex://movie/b")));
        assert!(matches!(submit(change("d")).await, Ok(Outcome::Updated)));
        let retry = check().unwrap();
        assert!(retry.allows(Some("plex://movie/d")));
        assert!(!retry.allows(Some("plex://movie/b")));
        assert!(!retry.allows(None));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn confirmed_retry_rejects_a_late_plex_match_even_after_restart() {
        use item_actions::{Action, MetadataScope, Outcome};

        let rematch = "PUT /library/metadata/42/match?";
        let (server, task) = plex_responses(vec![
            (rematch, "202 Accepted", ""),
            (rematch, "200 OK", ""),
            (rematch, "200 OK", ""),
            ("PUT /library/metadata/42/unmatch ", "200 OK", ""),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let open = || crate::storage::Storage::open(dir.path().join("matches.db")).unwrap();
        let key = MetadataScope::for_server(&server).item_key("42");
        let client = PlexClient::new("test".into());
        let change = |id| Action::Match {
            guid: format!("plex://movie/{id}"),
            name: "Film".into(),
        };
        let storage = open();
        assert!(matches!(
            client
                .item_action(&server, "42", change("late"), &storage)
                .await,
            Err(CinlumError::Protocol { .. })
        ));
        for id in ["retry", "latest"] {
            assert!(matches!(
                client
                    .item_action(&server, "42", change(id), &storage)
                    .await,
                Ok(Outcome::Updated)
            ));
            let check = open().plex_match_check(&key).unwrap().unwrap();
            assert!(check.allows(Some(&format!("plex://movie/{id}"))));
            assert!(!check.allows(Some("plex://movie/late")));
            assert!(!check.allows(None));
        }
        assert!(matches!(
            client
                .item_action(&server, "42", Action::Unmatch, &storage)
                .await,
            Ok(Outcome::Updated)
        ));
        drop(storage);
        let check = open().plex_match_check(&key).unwrap().unwrap();
        assert!(!check.allows(Some("plex://movie/late")));
        assert!(!check.allows(Some("plex://movie/latest")));
        task.await.unwrap();
    }

    #[test]
    fn late_plex_match_completions_cannot_retire_a_newer_request() {
        use item_actions::{CatalogCheck, MetadataScope};

        let mut server = fixture_server("http://localhost".into());
        server.machine_id.clear();
        let scope = MetadataScope::for_server(&server);
        let key = scope.item_key("42");
        server.profile_id = "other".into();
        assert_ne!(key, MetadataScope::for_server(&server).item_key("42"));

        let storage = crate::storage::Storage::open(":memory:").unwrap();
        let earlier = storage
            .begin_plex_match(&scope, "42", Some("earlier"))
            .unwrap();
        let newer = storage.begin_plex_match(&scope, "42", None).unwrap();
        storage.finish_plex_match(earlier, true).unwrap();
        assert!(matches!(
            storage.plex_match_check(&key).unwrap(),
            Some(CatalogCheck::AwaitingUnmatch)
        ));
        storage.reject_plex_match(newer).unwrap();
        assert!(matches!(
            storage.plex_match_check(&key).unwrap(),
            Some(CatalogCheck::FreshLookup)
        ));
    }

    #[tokio::test]
    async fn optimization_writes_only_to_the_still_current_background_playlist() {
        let read = "GET /playlists?type=42 ";
        let (server, task) = plex_responses(vec![
            (read, "200 OK", r#"{"MediaContainer":{"Metadata":[]}}"#),
            (read, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"7","playlistType":"video"}]}}"#),
            (read, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"8","playlistType":"backgroundProcessing"}]}}"#),
            (read, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"7","playlistType":"backgroundProcessing"}]}}"#),
            ("PUT /playlists/7/items?", "200 OK", ""),
        ]).await;
        let client = PlexClient::new("test".into());
        let storage = crate::storage::Storage::open(":memory:").unwrap();
        let job = item_actions::Action::Optimize {
            profile: "Mobile".into(),
            title: "Movie".into(),
            playlist: "7".into(),
            tag: "5".into(),
            section: "films-001".into(),
        };
        for _ in 0..3 {
            assert!(matches!(
                client
                    .item_action(&server, "42", job.clone(), &storage)
                    .await,
                Err(CinlumError::InvalidInput { .. })
            ));
        }
        assert!(matches!(
            client.item_action(&server, "42", job, &storage).await,
            Ok(item_actions::Outcome::Updated)
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn browse_search_and_guide_artwork_follow_the_serving_route() {
        let (mut server, task) = plex_responses(vec![
            ("GET /library/sections ", "200 OK", r#"{"MediaContainer":{"Directory":[{"key":"1","art":"/section"}]}}"#),
            ("GET /hubs?", "200 OK", r#"{"MediaContainer":{"Hub":[{"Metadata":[{"ratingKey":"1","thumb":"/home","art":"https://images.example/home"}]}]}}"#),
            ("GET /playlists ", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"2","thumb":"/playlist"}]}}"#),
            ("GET /hubs/search?", "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"actor","Directory":[{"id":42,"tag":"Actor","thumb":"/actor"}]},{"type":"movie","Metadata":[{"type":"movie","ratingKey":"3","title":"Movie","thumb":"/search"}]}]}}"#),
            ("GET /library/all?actor=42&", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"3","type":"movie","art":"/movie"}]}}"#),
            ("GET /library/metadata/4/station ", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"5","parentThumb":"/album"}]}}"#),
            ("GET /livetv/dvrs ", "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":2,"lineup":"A"}]}}"#),
            ("GET /livetv/epg/channels?lineup=A ", "200 OK", r#"{"MediaContainer":{"Channel":[{"key":"guide","thumb":"/guide"}]}}"#),
        ]).await;
        let route = std::mem::replace(&mut server.base_url, "http://127.0.0.1:1".into());
        server.alternate_urls = vec![route.clone()];
        let client = PlexClient::new("test".into());
        let sections = client.get_libraries(&server).await.unwrap();
        let hubs = client.get_hubs(&server).await.unwrap();
        let playlists = client.get_playlists(&server).await.unwrap();
        let results = client.search(&server, "Actor").await.unwrap();
        let (movies, _) = client
            .person_items(&server, &results.people[0])
            .await
            .unwrap();
        let mix = client.get_instant_mix(&server, "4").await.unwrap();
        let guide = client.get_live_tv_channels(&server).await.unwrap();
        for url in [
            &sections[0].art_url,
            &hubs[0].items[0].thumb_url,
            &playlists[0].thumb_url,
            &results.people[0].thumb_url,
            &results.movies[0].thumb_url,
            &movies[0].art_url,
            &mix[0].thumb_url,
            &guide[0].thumb_url,
            &guide[1].thumb_url,
        ] {
            assert!(
                url.as_ref()
                    .unwrap()
                    .starts_with(&format!("{route}/photo/"))
            );
        }
        assert_eq!(
            hubs[0].items[0].art_url.as_deref(),
            Some("https://images.example/home")
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn live_inventory_refresh_reads_only_sessions_and_distinguishes_empty_from_failure() {
        let (server, task) = plex_responses(vec![
            ("GET /status/sessions ", "200 OK", r#"{"MediaContainer":{"size":1,"Metadata":[{"ratingKey":"14","librarySectionTitle":"Films","Player":{"state":"paused","machineIdentifier":"test"}}]}}"#),
            ("GET /status/sessions ", "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            ("GET /status/sessions ", "200 OK", r#"{"MediaContainer":{"size":1}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let rows = client.active_sessions(&server, &[]).await.unwrap();
        assert_eq!(rows[0].library_title.as_deref(), Some("Films"));
        assert_eq!(rows[0].player_state, "paused");
        assert_eq!(rows[0].current_client, Some(true));
        assert!(
            client
                .active_sessions(&server, &[])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(client.active_sessions(&server, &[]).await.is_err());
        task.await.unwrap();
    }

    async fn dashboard_fixture(home: &str, shares: &str) -> (AdminDashboardSnapshot, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = format!("http://{}", listener.local_addr().unwrap());
        let mut server = fixture_server("http://127.0.0.1:1".into());
        server.alternate_urls = vec![route.clone()];
        let client = PlexClient::with_account_base(route.clone());
        let serve = async {
            serve_test_identity(&listener, "m").await;
            for _ in 0..8 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                let path = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('?')
                    .next()
                    .unwrap();
                let body = match path {
                    "/status/sessions" => {
                        r#"{"MediaContainer":{"Metadata":[{"librarySectionID":1,"Player":{"machineIdentifier":"another-player"},"grandparentThumb":"/series","User":{"thumb":"/user"}},{"librarySectionID":"1"},{"librarySectionTitle":"Kids","librarySectionID":1},{}]}}"#
                    }
                    "/status/sessions/history/all" => {
                        r#"{"MediaContainer":{"Metadata":[{"thumb":"/movie"},{"thumb":"https://images.example/history"}]}}"#
                    }
                    "/library/sections" => {
                        r#"{"MediaContainer":{"Directory":[{"key":"1","title":"Series","art":"/library"}]}}"#
                    }
                    "/activities" | "/accounts" => r#"{"MediaContainer":{"size":0}}"#,
                    "/api/v2/home/users" => home,
                    "/api/servers/m/shared_servers" => shares,
                    "/api/servers/m" => "<MediaContainer/>",
                    _ => panic!("Unexpected dashboard request"),
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let request = async {
            client.verified_base(&server).await.unwrap();
            client
                .get_admin_dashboard(&server, "fixture")
                .await
                .unwrap()
        };
        let (dashboard, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(request, serve)
        })
        .await
        .unwrap();
        (dashboard, route)
    }

    #[tokio::test]
    async fn managed_user_deletion_requires_a_positive_decimal_id() {
        let (server, task) =
            plex_responses(vec![("DELETE /api/v2/home/users/7 ", "204 No Content", "")]).await;
        let client = PlexClient::with_account_base(server.base_url.clone());
        client.verified_base(&server).await.unwrap();
        for id in ["", "0", "-1", "+1", "7/8", "7?x", "9223372036854775808"] {
            assert!(matches!(
                client.delete_managed_user(&server, id).await,
                Err(CinlumError::InvalidInput { .. })
            ));
        }
        client.delete_managed_user(&server, "7").await.unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn dashboard_joins_home_members_to_shares_across_plex_response_formats() {
        let shares = r#"<SharedServer userID="7" id="22" allowSync="1"/>"#;
        for home in [
            r#"{"users":[{"id":7,"uuid":"child","restricted":true}]}"#,
            r#"{"users":[{"id":"7","uuid":"child","restricted":true}]}"#,
            r#"[{"id":7,"uuid":"child","restricted":true}]"#,
            r#"[{"id":"7","uuid":"child","restricted":true}]"#,
        ] {
            let (dashboard, _) = dashboard_fixture(home, shares).await;
            assert_eq!(dashboard.users.len(), 1, "{home}");
            let user = &dashboard.users[0];
            assert_eq!(user.user_id, "7");
            assert_eq!(user.uuid, "child");
            assert!(user.is_managed && user.allow_sync);
            assert_eq!(user.shared_server_id.as_deref(), Some("22"));
        }
    }

    #[tokio::test]
    async fn dashboard_artwork_follows_the_serving_route_and_keeps_uncounted_history() {
        let (dashboard, route) = dashboard_fixture(r#"{"users":[]}"#, "<MediaContainer/>").await;
        assert!(dashboard.history_loaded);
        assert_eq!(dashboard.active_sessions[0].current_client, Some(false));
        assert_eq!(dashboard.active_sessions[1].current_client, None);
        assert_eq!(
            dashboard
                .active_sessions
                .iter()
                .map(|s| s.library_title.as_deref())
                .collect::<Vec<_>>(),
            [Some("Series"), Some("Series"), Some("Kids"), None]
        );
        assert_eq!(dashboard.total_history_count, -1);
        for url in [
            &dashboard.active_sessions[0].thumb_url,
            &dashboard.active_sessions[0].user_thumb,
            &dashboard.recent_history[0].thumb_url,
            &dashboard.libraries[0].art_url,
        ] {
            assert!(
                url.as_ref()
                    .unwrap()
                    .starts_with(&format!("{route}/photo/"))
            );
        }
        assert_eq!(
            dashboard.recent_history[1].thumb_url.as_deref(),
            Some("https://images.example/history")
        );
    }

    #[tokio::test]
    async fn recently_added_validates_metadata_and_uses_the_serving_route_for_artwork() {
        let path = "GET /library/sections/1/recentlyAdded?";
        let (mut server, task) = plex_responses(vec![
            ("GET /library/sections ", "200 OK", r#"{"MediaContainer":{"Directory":[{"key":"1","type":"movie"}]}}"#),
            (path, "200 OK", "{}"),
            (path, "200 OK", r#"{"MediaContainer":{}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0,"Metadata":null}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0,"Metadata":{}}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":1,"Metadata":[]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":2,"Metadata":[{"ratingKey":"1","thumb":"/thumb"},{"ratingKey":"2","thumb":"/poster"}]}}"#),
        ]).await;
        let route = std::mem::replace(&mut server.base_url, "http://127.0.0.1:1".into());
        server.alternate_urls = vec![route.clone()];
        let client = PlexClient::new("test".into());
        let libraries = client.get_libraries(&server).await.unwrap();
        let load = || client.get_library_recently_added(&server, &libraries[0]);
        for _ in 0..6 {
            assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        }
        assert!(load().await.unwrap().items.is_empty());
        assert!(load().await.unwrap().items.is_empty());
        let hub = load().await.unwrap();
        assert_eq!(hub.items.len(), 2);
        for item in hub.items {
            assert!(
                item.thumb_url
                    .unwrap()
                    .starts_with(&format!("{route}/photo/"))
            );
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn lyric_stream_returns_at_the_exact_cap_without_waiting_for_eof() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/lyrics", listener.local_addr().unwrap());
        let client = Client::new();
        let chunked = "Transfer-Encoding: chunked";
        for (header, body, limit, expected) in [
            (
                chunked,
                "4\r\nOne\n\r\n3\r\nTwo\r\n0\r\n\r\n",
                8,
                "One\nTwo",
            ),
            ("Content-Length: 7", "One\nTwo", 7, "One\nTwo"),
            (chunked, "4\r\nOne\n\r\n3\r\nTwo\r\n", 7, "One\n"),
            (chunked, "4\r\nOne\n\r\n5\r\nTwo!!\r\n", 7, "One\n"),
            (chunked, "4\r\nOne\n\r\n", 4, "One\n"),
        ] {
            let request = async {
                let response = client.get(&url).send().await.unwrap();
                read_lyric_body(response, limit).await.unwrap()
            };
            let serve = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                read_fixture_headers(&mut socket).await;
                socket
                    .write_all(
                        format!("HTTP/1.1 200 OK\r\n{header}\r\nConnection: close\r\n\r\n{body}")
                            .as_bytes(),
                    )
                    .await
                    .unwrap();
                // Keep the connection open even when the response has no final chunk.
                socket
            };
            let (bytes, _socket) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(request, serve)
            })
            .await
            .unwrap();
            assert_eq!(bytes, expected.as_bytes());
        }
    }

    #[tokio::test]
    async fn eight_mib_chunk_without_a_terminator_does_not_stall_lyrics() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/lyrics", listener.local_addr().unwrap());
        let request = async {
            let response = Client::new().get(url).send().await.unwrap();
            read_lyric_body(response, MAX_LYRIC_BYTES).await.unwrap()
        };
        let serve = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_fixture_headers(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n800000\r\n")
                .await
                .unwrap();
            socket.write_all(b"One\n").await.unwrap();
            socket
                .write_all(&vec![b'x'; MAX_LYRIC_BYTES - 4])
                .await
                .unwrap();
            socket.write_all(b"\r\n").await.unwrap();
            socket
        };
        let (bytes, _socket) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(request, serve)
        })
        .await
        .unwrap();
        assert_eq!(bytes, b"One\n");
    }

    #[tokio::test]
    async fn relative_lyrics_follow_the_route_that_served_track_metadata() {
        let (mut original, task) = plex_responses(vec![(
            "GET /library/metadata/track?", "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"track","type":"track",
                "Media":[{"id":1,"Part":[{"id":7,"Stream":[{"streamType":4,"codec":"lrc","key":"/lyrics"}]}]}]}]}}"#
        )]).await;
        let route = std::mem::replace(&mut original.base_url, "http://127.0.0.1:1".into());
        original.alternate_urls = vec![route.clone()];
        let client = PlexClient::new("test".into());
        let (detail, resolved) = client.resolved_detail(&original, "track").await.unwrap();
        assert_eq!(resolved.base_url, route);
        let (_, url) = PlexClient::lyric_stream(&detail.versions).unwrap();
        assert!(url.starts_with(&format!("{}/lyrics?", resolved.base_url)));
        // A replacement mount on the same origin cannot serve the old URL.
        let mut changed = resolved.clone();
        changed.alternate_urls = vec![format!("{route}/replacement")];
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", proxy.local_addr().unwrap()));
        let provider = async {
            for _ in 0..2 {
                let (mut socket, _) = proxy.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                let id = if request.starts_with(&format!("GET {route}/replacement/identity ")) {
                    "m"
                } else {
                    assert!(request.starts_with(&format!("GET {route}/identity ")));
                    "retired"
                };
                let body =
                    serde_json::json!({"MediaContainer":{"machineIdentifier":id}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(client.get_lyrics(&changed, &detail), provider)
        })
        .await
        .unwrap();
        assert!(
            matches!(result, Err(CinlumError::Network { message }) if message.contains("Reload this track"))
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn playback_and_season_lookups_require_the_requested_rating_key() {
        let path = "GET /library/metadata/A?";
        let (server, fixture) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"B","type":"season"}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{"key":"A","type":"movie"}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"A","type":"movie","title":"Updated"}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.get_overview(&server, "A").await,
            Err(CinlumError::Protocol { .. })
        ));
        assert!(matches!(
            client.get_playback_detail(&server, "A").await,
            Err(CinlumError::Protocol { .. })
        ));
        let detail = client.get_playback_detail(&server, "A").await.unwrap();
        assert_eq!(detail.item.title, "Updated");
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn playback_resources_follow_the_route_that_served_episode_metadata() {
        let (mut original, task) = plex_responses(vec![(
            "GET /library/metadata/episode?", "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"episode","type":"episode",
                "Chapter":[{"thumb":"/chapter"}],
                "Media":[{"id":1,"Part":[{"id":7,"key":"/part","Stream":[{"streamType":3,"key":"/sub"}]}]}]}]}}"#
        )]).await;
        let route = std::mem::replace(&mut original.base_url, "http://127.0.0.1:1".into());
        original.alternate_urls = vec![route.clone()];
        let store = std::sync::Arc::new(crate::storage::Storage::open(":memory:").unwrap());
        let profile = store
            .create_profile("Zoë & Jo".into(), None, None, None)
            .unwrap();
        original.profile_id = profile.id;
        store.upsert_server(&original).unwrap();
        let client = PlexClient::new("test".into()).with_storage(store);
        let (detail, resolved, _) = client
            .resolved_playback_detail(&original, "episode")
            .await
            .unwrap();
        let mut session = client
            .build_playback_session(&resolved, &detail, None, TranscodeQuality::Original)
            .unwrap();
        client.identify_playback(&resolved, &mut session);
        for raw in [
            &session.stream_url,
            session.hls_stream_url.as_ref().unwrap(),
        ] {
            let url = url::Url::parse(raw).unwrap();
            let query = url
                .query_pairs()
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(query["X-Plex-Device-Name"], "Zoë & Jo");
            assert_eq!(query["X-Plex-Client-Identifier"], "test");
            assert_eq!(query["X-Plex-Platform"], PLEX_PLATFORM);
        }
        for url in [
            &session.stream_url,
            session.hls_stream_url.as_ref().unwrap(),
            session.scrub_bif_url.as_ref().unwrap(),
            session.chapters[0].thumb_url.as_ref().unwrap(),
            session.subtitle_streams[0].external_url.as_ref().unwrap(),
        ] {
            assert!(url.starts_with(&format!("{route}/")));
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn managed_create_distinguishes_uncertain_results_from_rejection() {
        let path = "POST /api/v2/home/users?";
        let (server, fixture) = plex_responses(vec![
            (path, "201 Created", "{"),
            (path, "200 OK", "{}"),
            (path, "200 OK", r#"{"id":0}"#),
            (path, "204 No Content", ""),
            (path, "502 Bad Gateway", ""),
            (path, "400 Bad Request", "{}"),
        ])
        .await;
        let client = PlexClient::with_account_base(server.base_url.clone());
        // The account test helper expects one initial server identity read.
        client.verified_base(&server).await.unwrap();
        for _ in 0..5 {
            assert!(matches!(
                client
                    .create_managed_user(&server, "Test", &[1], Some("1234"))
                    .await,
                Err(CinlumError::ManagedUserCreationUncertain { .. })
            ));
        }
        assert!(matches!(
            client
                .create_managed_user(&server, "Test", &[1], None)
                .await,
            Err(CinlumError::Network { .. })
        ));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn subtitle_and_admin_writes_require_final_success() {
        let (server, fixture) = plex_responses(vec![
            ("PUT /library/metadata/1/subtitles?", "304 Not Modified", ""),
            ("PUT /library/metadata/1/subtitles?", "204 No Content", ""),
            ("POST /api/v2/shared_servers/7 ", "304 Not Modified", ""),
            ("POST /api/v2/shared_servers/7 ", "204 No Content", ""),
            ("POST /api/v2/home/users?", "200 OK", r#"{"id":42}"#),
            ("POST /api/v2/shared_servers ", "304 Not Modified", ""),
            ("POST /api/v2/shared_servers ", "204 No Content", ""),
            ("POST /butler/OptimizeDatabase ", "304 Not Modified", ""),
        ])
        .await;
        let client = PlexClient::with_account_base(server.base_url.clone());
        assert!(matches!(
            client.download_subtitle(&server, "1", "key").await,
            Err(CinlumError::Protocol { .. })
        ));
        client.download_subtitle(&server, "1", "key").await.unwrap();
        let mut access = AdminUserAccessUpdate::initial_share(vec![1]);
        access.shared_server_id = "7".into();
        assert!(
            client
                .update_shared_server_access(&server, &access)
                .await
                .is_err()
        );
        client
            .update_shared_server_access(&server, &access)
            .await
            .unwrap();
        assert!(
            matches!(client.create_managed_user(&server, "Test", &[1], None).await,
            Err(CinlumError::ManagedUserCreated {user_id, ..}) if user_id == "42")
        );
        client.create_user_share(&server, 42, &[1]).await.unwrap();
        assert!(
            client
                .run_server_maintenance(&server, "optimize")
                .await
                .is_err()
        );
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn watch_mutations_require_final_success() {
        let (server, fixture) = plex_responses(vec![
            ("GET /:/scrobble?", "302 Found", ""),
            ("GET /:/unscrobble?", "204 No Content", ""),
            ("GET /:/timeline?", "302 Found", ""),
            ("GET /:/timeline?", "200 OK", ""),
        ])
        .await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.set_watched(&server, "1", true).await,
            Err(CinlumError::Protocol { .. })
        ));
        client.set_watched(&server, "1", false).await.unwrap();
        assert!(matches!(
            client.report_progress(&server, "1", 1, 2, "playing").await,
            Err(CinlumError::Protocol { .. })
        ));
        client
            .report_progress(&server, "1", 1, 2, "stopped")
            .await
            .unwrap();
        fixture.await.unwrap();
    }

    fn fixture_channel(server: &ServerConnection) -> LiveTvChannel {
        LiveTvChannel {
            id: "guide".into(),
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            number: "7".into(),
            call_sign: "TEST".into(),
            name: "News".into(),
            thumb_url: None,
            is_favorite: false,
            current_program: None,
            dvr_key: Some(3),
            lineup_id: Some("A".into()),
        }
    }

    #[tokio::test]
    async fn tune_rechecks_http_permission_before_post_and_playlist_handoff() {
        use serde_json::json;
        use std::cell::Cell;
        for case in [
            "missing",
            "https_before_post",
            "https_after_post",
            "allowed",
        ] {
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let numeric = "http://10.20.30.40:32400";
            let alias = "https://10-20-30-40.certificate.plex.direct:32400";
            let mut server = fixture_server(numeric.into());
            server.alternate_urls.push(alias.into());
            let client =
                PlexClient::with_fixture_proxy(&format!("http://{}", proxy.local_addr().unwrap()))
                    .with_linked_member(|_| Ok(Some("member".into())));
            let mapped = Cell::new(false);
            let posted = Cell::new(false);
            let provider = async {
                loop {
                    let (mut socket, _) = proxy.accept().await.unwrap();
                    let request = read_fixture_headers(&mut socket).await;
                    let body = if request.starts_with("GET http://account.invalid/api/v2/resources?") {
                        if case == "missing" && mapped.get() {
                            json!([])
                        } else {
                            let required = (case == "https_before_post" && mapped.get())
                                || (case == "https_after_post" && posted.get());
                            json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                                "httpsRequired":required,"connections":[{"uri":numeric},{"uri":alias}]}])
                        }
                    } else if request.starts_with(&format!("GET {numeric}/identity ")) {
                        json!({"MediaContainer":{"machineIdentifier":"m"}})
                    } else if request.starts_with(&format!("GET {numeric}/livetv/dvrs/3 ")) {
                        mapped.set(true);
                        json!({"MediaContainer":{"ChannelMapping":[{"channelKey":"guide","enabled":true,"deviceIdentifier":"2.1"}]}})
                    } else {
                        assert!(request.starts_with(&format!("POST {numeric}/livetv/dvrs/3/channels/2.1/tune?")));
                        assert!(!posted.replace(true));
                        json!({"MediaContainer":{"Metadata":[{"tuneStatus":"tuned","Media":[{"Part":[{"key":"/livetv/sessions/new/index.m3u8"}]}]}]}})
                    }.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let channel = fixture_channel(&server);
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = client.tune_channel(server, channel) => result,
                _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("tune stalled: {case}"),
            };
            assert!(mapped.get());
            assert_eq!(
                posted.get(),
                matches!(case, "https_after_post" | "allowed"),
                "{case}"
            );
            if case == "allowed" {
                assert!(result.unwrap().session.stream_url.starts_with(numeric));
            } else {
                assert!(matches!(result, Err(CinlumError::Network { .. })), "{case}");
            }
        }
    }

    #[tokio::test]
    async fn first_tune_waits_for_the_mapped_channel_and_rejects_unready_playlists() {
        let mapping = (
            "GET /livetv/dvrs/3 ",
            "200 OK",
            r#"{"MediaContainer":{"ChannelMapping":[{"channelKey":"guide","enabled":true,"deviceIdentifier":"2.1"}]}}"#,
        );
        let tune = "POST /livetv/dvrs/3/channels/2.1/tune?waitUntilTuned=1 ";
        let (server, task) = plex_responses(vec![
            mapping,
            (tune, "200 OK", r#"{"MediaContainer":{"Metadata":[{"tuneStatus":"tuned","Media":[{"Part":[{"key":"/livetv/sessions/new/index.m3u8"}]}]}]}}"#),
            mapping,
            (tune, "200 OK", r#"{"MediaContainer":{"Metadata":[{"tuneStatus":"tuning","Media":[{"Part":[{"key":"/livetv/sessions/old/index.m3u8"}]}]}]}}"#),
            mapping,
            (tune, "200 OK", r#"{"MediaContainer":{"tuneStatus":"failed","Metadata":[{"Media":[{"Part":[{"key":"/livetv/sessions/old/index.m3u8"}]}]}]}}"#),
        ]).await;
        let channel = fixture_channel(&server);
        let client = PlexClient::new("test".into());
        let play = || client.tune_channel(server.clone(), channel.clone());
        let first = play().await.unwrap();
        assert!(
            first
                .session
                .stream_url
                .contains("/livetv/sessions/new/index.m3u8")
        );
        for _ in 0..2 {
            assert!(matches!(play().await, Err(CinlumError::Protocol { .. })));
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn tune_uses_enabled_device_mapping_even_with_a_display_number() {
        let mapping = (
            "GET /livetv/dvrs/3 ",
            "200 OK",
            r#"{"MediaContainer":{"ChannelMapping":[
            {"channelKey":"guide","enabled":false,"deviceIdentifier":"7"},
            {"channelKey":"guide","enabled":true,"deviceIdentifier":"2.1"}]}}"#,
        );
        let tune = (
            "POST /livetv/dvrs/3/channels/2.1/tune?waitUntilTuned=1 ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"Media":[{"Part":[{"key":"/livetv/sessions/first.m3u8?x=1#fragment"},{"key":"/livetv/sessions/test/index.m3u8"}]}]}]}}"#,
        );
        let (server, task) = plex_responses(vec![
            (
                "GET /livetv/dvrs ",
                "200 OK",
                r#"{"MediaContainer":{"Dvr":[{"key":3,"lineup":"A"}]}}"#,
            ),
            (
                "GET /livetv/epg/channels?lineup=A ",
                "200 OK",
                r#"{"MediaContainer":{"Channel":[{"key":"guide","vcn":"7"}]}}"#,
            ),
            mapping,
            tune,
            mapping,
            tune,
            mapping,
            ("POST /livetv/dvrs/3/channels/2.1/tune?waitUntilTuned=1 ", "200 OK",
             r#"{"MediaContainer":{"Metadata":[{"Media":[{"Part":[{"key":"/livetv/sessions/only.m3u8?x=1#fragment"}]}]}]}}"#),
            (
                "GET /livetv/dvrs/3 ",
                "200 OK",
                r#"{"MediaContainer":{"ChannelMapping":[]}}"#,
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        let mut channel = client
            .get_live_tv_channels(&server)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(channel.number, "7");
        for number in ["7", "2.1"] {
            channel.number = number.into();
            let playback = client
                .tune_channel(server.clone(), channel.clone())
                .await
                .unwrap();
            assert!(
                playback
                    .session
                    .stream_url
                    .contains("/livetv/sessions/test/index.m3u8")
            );
            assert_eq!(playback.detail.unwrap().item.id, "guide");
        }
        assert!(matches!(
            client.tune_channel(server.clone(), channel.clone()).await,
            Err(CinlumError::Protocol { .. })
        ));
        assert!(matches!(
            client.tune_channel(server, channel).await,
            Err(CinlumError::NotFound { .. })
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn keyless_dvr_failure_retains_only_its_own_channels() {
        let dvrs = r#"{"MediaContainer":{"Dvr":[{"lineup":"A"},{"key":"unknown","lineup":"B"},{"key":3,"lineup":"C"}]}}"#;
        let old = r#"{"MediaContainer":{"Channel":[{"key":"same"}]}}"#;
        let (server, fixture) = plex_responses(vec![
            ("GET /livetv/dvrs ", "200 OK", dvrs),
            ("GET /livetv/epg/channels?lineup=A ", "200 OK", old),
            ("GET /livetv/epg/channels?lineup=B ", "200 OK", old),
            ("GET /livetv/epg/channels?lineup=C ", "200 OK", old),
            ("GET /livetv/dvrs ", "200 OK", dvrs),
            (
                "GET /livetv/epg/channels?lineup=A ",
                "200 OK",
                r#"{"MediaContainer":{"Channel":[]}}"#,
            ),
            ("GET /livetv/epg/channels?lineup=B ", "503 Unavailable", ""),
            (
                "GET /livetv/epg/channels?lineup=C ",
                "200 OK",
                r#"{"MediaContainer":{"Channel":[{"key":"new"}]}}"#,
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        let cached = client.live_tv_lineup(&server).await.unwrap();
        let mut next = client.live_tv_lineup(&server).await.unwrap();
        next.retain_failed_channels(cached.channels);
        assert_eq!(next.channels.len(), 2);
        assert_eq!(next.channels[0].id, "new");
        assert_eq!(next.channels[1].lineup_id.as_deref(), Some("B"));
        assert_eq!(next.channels[1].dvr_key, None);
        assert!(matches!(
            client.tune_channel(server, next.channels.remove(1)).await,
            Err(CinlumError::NotFound { message }) if message.contains("numeric DVR") && !message.contains("Refresh")
        ));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn shared_dvr_lineup_has_one_refresh_result_for_all_tuners() {
        let dvrs = r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":2,"lineup":"A"},{"lineup":"A"},{"key":"unknown","lineup":"A"},{"key":3,"lineup":"B"}]}}"#;
        let old = r#"{"MediaContainer":{"Channel":[{"key":"same"}]}}"#;
        let empty = r#"{"MediaContainer":{"Channel":[]}}"#;
        let list = ("GET /livetv/dvrs ", "200 OK", dvrs);
        let a = "GET /livetv/epg/channels?lineup=A ";
        let b = "GET /livetv/epg/channels?lineup=B ";
        let (server, fixture) = plex_responses(vec![
            list,
            (a, "200 OK", old),
            (b, "200 OK", empty),
            list,
            (a, "503 Unavailable", ""),
            (b, "200 OK", empty),
            list,
            (a, "200 OK", empty),
            (b, "503 Unavailable", ""),
        ])
        .await;
        let client = PlexClient::new("test".into());
        let mut cached = client.live_tv_lineup(&server).await.unwrap().channels;
        let failed = client.live_tv_lineup(&server).await.unwrap();
        assert_eq!(failed.failed_dvr_keys[&server.id], [1, 2]);
        for _ in 0..2 {
            let mut next = failed.clone();
            next.retain_failed_channels(cached);
            cached = next.channels;
            assert_eq!(
                cached.iter().map(|row| row.dvr_key).collect::<Vec<_>>(),
                [Some(1), Some(2), None]
            );
        }
        let mut cleared = client.live_tv_lineup(&server).await.unwrap();
        cleared.retain_failed_channels(cached);
        assert!(cleared.channels.is_empty());
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn invalid_dvr_guide_preserves_only_current_failed_tuners() {
        let list = "GET /livetv/dvrs ";
        let a = "GET /livetv/epg/channels?lineup=A ";
        let b = "GET /livetv/epg/channels?lineup=B ";
        let old = r#"{"MediaContainer":{"Channel":[{"key":"old"}]}}"#;
        let (server, fixture) = plex_responses(vec![
            (list, "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":2,"lineup":"A"},{"lineup":"A"},{"key":3,"lineup":"B"}]}}"#),
            (a, "200 OK", old),
            (b, "200 OK", old),
            (list, "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":3,"lineup":"B"}]}}"#),
            (a, "200 OK", "{}"),
            (b, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (list, "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"}]}}"#),
            (a, "200 OK", r#"{"MediaContainer":{"Channel":{}}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let cached = client.live_tv_lineup(&server).await.unwrap();
        let mut next = client.live_tv_lineup(&server).await.unwrap();
        assert_eq!(next.failed_lineup_ids[&server.id], ["A"]);
        assert_eq!(next.failed_tuners.len(), 1);
        next.retain_failed_channels(cached.channels);
        assert_eq!(next.channels.len(), 1);
        assert_eq!(next.channels[0].dvr_key, Some(1));
        assert!(matches!(
            client.get_live_tv_channels(&server).await,
            Err(CinlumError::Protocol { .. })
        ));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn sole_failed_guide_retains_only_listed_tuners_but_invalid_inventory_retains_all() {
        let list = "GET /livetv/dvrs ";
        let guide = "GET /livetv/epg/channels?lineup=A ";
        let one = r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"}]}}"#;
        let (mut server, fixture) = plex_responses(vec![
            (
                list,
                "200 OK",
                r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":2,"lineup":"A"}]}}"#,
            ),
            (
                guide,
                "200 OK",
                r#"{"MediaContainer":{"Channel":[{"vcn":"2.1"}]}}"#,
            ),
            (list, "200 OK", one),
            (guide, "503 Unavailable", ""),
            (list, "200 OK", one),
            (guide, "200 OK", r#"{"MediaContainer":{"Channel":[{}]}}"#),
            (list, "200 OK", "{}"),
            (list, "200 OK", r#"{"MediaContainer":{"Dvr":[{}]}}"#),
            (
                list,
                "200 OK",
                r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":2}]}}"#,
            ),
            (
                list,
                "200 OK",
                r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"lineup":"  "}]}}"#,
            ),
            (list, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (list, "200 OK", r#"{"MediaContainer":{"Dvr":[]}}"#),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let engine = crate::engine::CinlumEngine::new(dir.path().to_string_lossy().into()).unwrap();
        server.profile_id = engine.active_profile().unwrap().id;
        engine.add_manual_server(server.clone()).unwrap();
        let cached = engine.get_live_tv_lineup().await.unwrap().channels;
        assert_eq!(cached.len(), 2);
        assert_eq!(cached[0].id, "2.1");
        for expected in [1, 1, 2, 2, 2, 2, 0, 0] {
            let mut next = engine.get_live_tv_lineup().await.unwrap();
            assert_eq!(next.failed_server_ids.contains(&server.id), expected > 0);
            next.retain_failed_channels(cached.clone());
            assert_eq!(next.channels.len(), expected);
            if expected == 1 {
                assert_eq!(next.channels[0].dvr_key, Some(1));
            }
        }
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn each_dvr_keeps_its_channels_and_partial_failures_are_reported() {
        let (server, fixture) = plex_responses(vec![
            ("GET /livetv/dvrs ", "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":3,"lineup":"B"},{"key":"4","lineup":"C"}]}}"#),
            ("GET /livetv/epg/channels?lineup=A ", "200 OK", r#"{"MediaContainer":{"Channel":[{"key":"a"}]}}"#),
            ("GET /livetv/epg/channels?lineup=B ", "503 Unavailable", ""),
            ("GET /livetv/epg/channels?lineup=C ", "200 OK", r#"{"MediaContainer":{"Channel":[{"identifier":"c"},{"key":"a"}]}}"#),
            ("GET /livetv/dvrs ", "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"},{"key":3,"lineup":"B"}]}}"#),
            ("GET /livetv/epg/channels?lineup=A ", "200 OK", r#"{"MediaContainer":{"Channel":[]}}"#),
            ("GET /livetv/epg/channels?lineup=B ", "503 Unavailable", ""),
            ("GET /livetv/dvrs ", "200 OK", r#"{"MediaContainer":{"Dvr":[{"key":1,"lineup":"A"}]}}"#),
            ("GET /livetv/epg/channels?lineup=A ", "200 OK", r#"{"MediaContainer":{"Channel":[{"key":"a"}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let mut lineup = client.live_tv_lineup(&server).await.unwrap();
        assert_eq!(lineup.failed_server_ids, std::slice::from_ref(&server.id));
        assert_eq!(
            lineup
                .channels
                .iter()
                .map(|ch| (ch.id.as_str(), ch.dvr_key))
                .collect::<Vec<_>>(),
            [("a", Some(1)), ("c", Some(4)), ("a", Some(4))]
        );
        let mut cached = lineup.channels.clone();
        let mut stale = cached[0].clone();
        stale.dvr_key = Some(3);
        stale.lineup_id = None; // Legacy cached row.
        cached.push(stale);
        for _ in 0..2 {
            let mut next = lineup.clone();
            next.retain_failed_channels(cached);
            assert_eq!(next.channels.len(), 4);
            assert_eq!(next.channels[3].dvr_key, Some(3));
            cached = next.channels;
        }
        lineup = client.live_tv_lineup(&server).await.unwrap();
        lineup.retain_failed_channels(cached);
        assert_eq!(lineup.channels.len(), 1);
        assert_eq!(lineup.channels[0].dvr_key, Some(3));
        let single = client.get_live_tv_channels(&server).await.unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].dvr_key, Some(1));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn library_discovery_requires_a_list_or_explicit_zero() {
        let path = "GET /library/sections ";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{}}"#),
            (
                path,
                "200 OK",
                r#"{"MediaContainer":{"size":0,"Directory":null}}"#,
            ),
            (path, "200 OK", r#"{"MediaContainer":{"totalSize":1}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"totalSize":0}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Directory":[]}}"#),
        ])
        .await;
        let client = PlexClient::new("test".into());
        for _ in 0..3 {
            assert!(matches!(
                client.get_libraries(&server).await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        for _ in 0..3 {
            assert!(client.get_libraries(&server).await.unwrap().is_empty());
        }
        task.await.unwrap();
    }

    #[test]
    fn full_session_and_guide_inventories_require_consistent_totals() {
        use serde_json::json;
        for field in ["Metadata", "Dvr", "Channel"] {
            for invalid in [
                json!({}),
                json!({"MediaContainer":{}}),
                json!({"MediaContainer":{"size":0,"totalSize":1}}),
                json!({"MediaContainer":{field:[{"lineup":"A","key":"1"}],"totalSize":2}}),
                json!({"MediaContainer":{field:[{"lineup":"A","key":"1"}],"totalSize":0}}),
            ] {
                assert!(matches!(
                    plex_inventory_rows(invalid, field),
                    Err(CinlumError::Protocol { .. })
                ));
            }
            for empty in [
                json!({"MediaContainer":{"size":0}}),
                json!({"MediaContainer":{field:[]}}),
            ] {
                assert!(plex_inventory_rows(empty, field).unwrap().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn search_requires_a_valid_hub_envelope() {
        let path = "GET /hubs/search?";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", "{}"),
            (path, "200 OK", r#"{"MediaContainer":{}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0,"Hub":{}}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[null]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","more":1,"Metadata":[{"ratingKey":"1","type":"movie","title":"Title"}]}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        for _ in 0..4 {
            assert!(matches!(
                client.search_with_completion(&server, "Title").await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        for _ in 0..2 {
            assert!(
                client
                    .search_with_completion(&server, "Title")
                    .await
                    .unwrap()
                    .1
            );
        }
        let (hits, complete) = client
            .search_with_completion(&server, "Title")
            .await
            .unwrap();
        assert!(!complete);
        assert_eq!(hits.movies[0].id, "1");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn home_hub_size_must_match_the_page_even_when_the_total_is_larger() {
        let path = "GET /hubs?";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"size":2,"Metadata":[{"ratingKey":"7"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"size":0,"Metadata":[{"ratingKey":"7"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"size":"one","Metadata":[{"ratingKey":"7"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"size":1,"totalSize":42,"more":1,"Metadata":[{"ratingKey":"7"}]}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        for _ in 0..3 {
            assert!(matches!(
                client.get_hubs(&server).await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        assert_eq!(client.get_hubs(&server).await.unwrap()[0].items[0].id, "7");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn home_hubs_require_a_list_or_an_explicit_zero_size() {
        let path = "GET /hubs?";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", "{}"),
            (path, "200 OK", r#"{"MediaContainer":[]}"#),
            (path, "200 OK", r#"{"MediaContainer":{}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":1}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0,"Hub":{}}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"size":1}]}}"#),
            (
                path,
                "200 OK",
                r#"{"MediaContainer":{"Hub":[{"size":0,"Metadata":{}}]}}"#,
            ),
            (
                path,
                "200 OK",
                r#"{"MediaContainer":{"Hub":[{"totalSize":2,"Metadata":[]}]}}"#,
            ),
            (
                path,
                "200 OK",
                r#"{"MediaContainer":{"Hub":[{"size":0},{"Metadata":[]}]}}"#,
            ),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            (
                path,
                "200 OK",
                r#"{"MediaContainer":{"Hub":[{"Metadata":[{"ratingKey":"7"}]}]}}"#,
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        for _ in 0..8 {
            assert!(matches!(
                client.get_hubs(&server).await,
                Err(CinlumError::Protocol { .. })
            ));
        }
        for _ in 0..3 {
            assert!(client.get_hubs(&server).await.unwrap().is_empty());
        }
        assert_eq!(client.get_hubs(&server).await.unwrap()[0].items[0].id, "7");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn incomplete_media_hubs_keep_valid_matches_without_confirming_absence() {
        let path = "GET /hubs/search?";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","size":1}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"show","size":1,"Metadata":[]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","Metadata":{}}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","size":2,"Metadata":[null,{"type":"movie","ratingKey":"1","title":"Title"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","size":2,"Metadata":[{"type":"movie","title":"No ID"},{"ratingKey":"2"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","size":0},{"type":"show","size":1,"Metadata":[{"ratingKey":"3","type":"show","title":"Title"}]}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        for expected in [0, 0, 0, 1, 0] {
            let (items, complete) = client
                .search_with_completion(&server, "Title")
                .await
                .unwrap();
            assert!(!complete);
            assert_eq!(items.movies.len(), expected);
        }
        let (items, complete) = client
            .search_with_completion(&server, "Title")
            .await
            .unwrap();
        assert!(complete);
        assert_eq!(items.shows[0].id, "3");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn omitted_hub_metadata_still_checks_advertised_matches() {
        let path = "GET /hubs/search?";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","more":1}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie","totalSize":1},{"type":"show","Metadata":[{"ratingKey":"1","type":"show","title":"Title"}]}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Hub":[{"type":"movie"}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        assert!(
            !client
                .search_with_completion(&server, "Title")
                .await
                .unwrap()
                .1
        );
        let (items, complete) = client
            .search_with_completion(&server, "Title")
            .await
            .unwrap();
        assert!(!complete);
        assert_eq!(items.shows[0].id, "1");
        assert!(
            client
                .search_with_completion(&server, "Title")
                .await
                .unwrap()
                .1
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn favorites_filter_is_rejected_before_unfiltered_query() {
        let (server, fixture) = plex_responses(vec![(
            "GET /library/sections/1/all?",
            "200 OK",
            r#"{"MediaContainer":{"totalSize":0}}"#,
        )])
        .await;
        let client = PlexClient::new("test".into());
        let mut query = LibraryQuery {
            server_id: server.id.clone(),
            library_id: "1".into(),
            sort_by: "title".into(),
            sort_descending: false,
            unwatched_only: false,
            favorites_only: true,
            genre: None,
            year: None,
            letter: None,
            folder_mode: false,
            folder_id: None,
            offset: 0,
            limit: 10,
        };
        assert!(matches!(
            client.get_library_page(&server, &query).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        query.favorites_only = false;
        assert_eq!(
            client
                .get_library_page(&server, &query)
                .await
                .unwrap()
                .total_count,
            Some(0)
        );
        fixture.await.unwrap();
    }

    #[test]
    fn library_requires_a_valid_container_but_not_a_total() {
        let server = fixture_server("http://fixture".into());
        for body in [
            "{}",
            r#"{"MediaContainer":[]}"#,
            r#"{"MediaContainer":{}}"#,
            r#"{"MediaContainer":{"offset":0}}"#,
            r#"{"MediaContainer":{"Metadata":{}}}"#,
            r#"{"MediaContainer":{"size":1}}"#,
            r#"{"MediaContainer":{"size":1,"Metadata":[]}}"#,
            r#"{"MediaContainer":{"size":0,"Directory":[{"key":"/folder/1"}]}}"#,
            r#"{"MediaContainer":{"size":2,"Metadata":[{"ratingKey":"1"}]}}"#,
            r#"{"MediaContainer":{"totalSize":0,"Metadata":[{"ratingKey":"1"}]}}"#,
            r#"{"MediaContainer":{"totalSize":1,"Metadata":[]}}"#,
            r#"{"MediaContainer":{"totalSize":"invalid"}}"#,
        ] {
            assert!(plex_library_page(&server, &serde_json::from_str(body).unwrap(), 0).is_err());
        }
        for body in [
            r#"{"MediaContainer":{"Directory":[]}}"#,
            r#"{"MediaContainer":{"size":0}}"#,
            r#"{"MediaContainer":{"size":0,"Directory":[],"Metadata":[]}}"#,
            r#"{"MediaContainer":{"Metadata":[]}}"#,
        ] {
            let page = plex_library_page(&server, &serde_json::from_str(body).unwrap(), 0).unwrap();
            assert!(page.items.is_empty());
            assert_eq!(page.total_count, None);
        }
        for key in ["Metadata", "Directory"] {
            let page = plex_library_page(
                &server,
                &serde_json::json!({"MediaContainer":{key:[{"ratingKey":"1"}]}}),
                0,
            )
            .unwrap();
            assert_eq!(page.items[0].id, "1");
            assert_eq!(page.total_count, None);
        }
    }

    #[test]
    fn sparse_library_pages_require_evidence_of_exhaustion() {
        let server = fixture_server("http://fixture".into());
        for offset in [0, 5] {
            let parse = |container| {
                plex_library_page(
                    &server,
                    &serde_json::json!({"MediaContainer":container}),
                    offset,
                )
            };
            assert!(parse(serde_json::json!({"offset":offset})).is_err());
            assert!(parse(serde_json::json!({"totalSize":offset + 1})).is_err());
            let empty = parse(serde_json::json!({"totalSize":offset})).unwrap();
            assert!(empty.items.is_empty());
            assert_eq!(empty.total_count, Some(offset));
        }
    }

    #[test]
    fn folder_parent_accepts_bare_tokens_and_server_folder_keys() {
        assert_eq!(plex_folder_parent("A+B").unwrap(), "A+B");
        assert_eq!(plex_folder_parent("/folder/1").unwrap(), "1");
        assert_eq!(
            plex_folder_parent("/library/sections/1/folder?parent=A%2BB&sort=title").unwrap(),
            "A+B"
        );
        assert!(plex_folder_parent("/library/sections/1/folder?sort=title").is_err());
    }

    #[test]
    fn library_rejects_unidentified_rows_and_keeps_folder_keys() {
        let server = fixture_server("http://fixture".into());
        for row in [
            serde_json::json!({}),
            serde_json::json!({"ratingKey":"   "}),
            serde_json::json!({"key":""}),
            serde_json::json!({"title":"Missing ID"}),
        ] {
            for field in ["Directory", "Metadata"] {
                let body = serde_json::json!({"MediaContainer":{field:[{"ratingKey":"1"},row]}});
                assert!(matches!(
                    plex_library_page(&server, &body, 0),
                    Err(CinlumError::Protocol { .. })
                ));
            }
        }
        let body = serde_json::json!({"MediaContainer":{"Directory":[
            {"key":"/folder/1"}, {"ratingKey":" ", "key":"/folder/2"}
        ]}});
        let page = plex_library_page(&server, &body, 0).unwrap();
        assert_eq!(page.items[0].id, "/folder/1");
        assert_eq!(page.items[1].id, "/folder/2");
    }

    #[test]
    fn library_rejects_wrong_offset_but_accepts_omitted_offsets() {
        let server = fixture_server("http://fixture".into());
        let mut body = serde_json::json!({"MediaContainer":{
            "size":1, "totalSize":2, "Metadata":[{"ratingKey":"1"}]
        }});
        assert!(plex_library_page(&server, &body, 1).is_ok());
        body["MediaContainer"]["offset"] = 0.into();
        assert!(plex_library_page(&server, &body, 1).is_err());
        body["MediaContainer"]["offset"] = 1.into();
        assert!(plex_library_page(&server, &body, 1).is_ok());
    }

    #[test]
    fn folder_page_counts_both_directories_and_media() {
        let server = fixture_server("http://fixture".into());
        let mut body = serde_json::json!({"MediaContainer":{
            "size":2, "totalSize":5,
            "Directory":[{"key":"/folder/1","title":"Subfolder"}],
            "Metadata":[{"ratingKey":"2","type":"movie"}]
        }});
        let page = plex_library_page(&server, &body, 0).unwrap();
        assert_eq!(page.total_count, Some(5));
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].media_type, MediaType::Folder);
        assert_eq!(page.items[1].id, "2");
        body["MediaContainer"]["Metadata"] = serde_json::json!([]);
        assert!(plex_library_page(&server, &body, 0).is_err());
        body["MediaContainer"]["size"] = 1.into();
        assert_eq!(plex_library_page(&server, &body, 0).unwrap().items.len(), 1);
        let end = serde_json::json!({"MediaContainer":{"size":0,"totalSize":5,"Metadata":[]}});
        assert!(
            plex_library_page(&server, &end, 5)
                .unwrap()
                .items
                .is_empty()
        );
    }

    #[tokio::test]
    async fn single_page_playlist_validates_plex_entry_ids() {
        let path = "GET /playlists/1/items ";
        let (server, task) = plex_responses(vec![
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"7","playlistItemID":10},{"ratingKey":"8","playlistItemID":"10"}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"totalSize":2,"Metadata":[{"ratingKey":"7","playlistItemID":10},{"ratingKey":"7","playlistItemID":10}]}}"#),
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"7","playlistItemID":10},{"ratingKey":"7","playlistItemID":11}]}}"#),
            ("GET /playlists/1/items?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"size":0}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let load =
            || client.required_items(&server, "/playlists/1/items", MediaType::Playlist, None);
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
    async fn paged_playlist_requires_evidence_for_cross_page_repeats() {
        let first = "GET /playlists/1/items ";
        let second = "GET /playlists/1/items?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ";
        let boundary = "GET /playlists/1/items?X-Plex-Container-Start=1&X-Plex-Container-Size=2 ";
        let tracks = r#"{"MediaContainer":{"totalSize":4,"Metadata":[{"ratingKey":"A"},{"ratingKey":"B"}]}}"#;
        let entries = r#"{"MediaContainer":{"totalSize":4,"Metadata":[{"ratingKey":"A","playlistItemID":10},{"ratingKey":"B","playlistItemID":11}]}}"#;
        let (server, task) = plex_responses(vec![
            (first, "200 OK", tracks),
            (second, "200 OK", tracks),
            (first, "200 OK", entries),
            (second, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"A","playlistItemID":"10"},{"ratingKey":"B","playlistItemID":12}]}}"#),
            (first, "200 OK", tracks),
            (second, "200 OK", r#"{"MediaContainer":{"offset":2,"Metadata":[{"ratingKey":"A"},{"ratingKey":"B"}]}}"#),
            (boundary, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"B"},{"ratingKey":"A"}]}}"#),
            (first, "200 OK", entries),
            (second, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"A","playlistItemID":"12"},{"ratingKey":"B","playlistItemID":13}]}}"#),
            (boundary, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"B","playlistItemID":11},{"ratingKey":"A","playlistItemID":12}]}}"#),
            (first, "200 OK", tracks),
            (second, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"C"},{"ratingKey":"D"}]}}"#),
            (boundary, "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"B"},{"ratingKey":"C"}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let load =
            || client.required_items(&server, "/playlists/1/items", MediaType::Playlist, None);
        for _ in 0..2 {
            assert!(matches!(load().await, Err(CinlumError::Protocol { .. })));
        }
        for expected in [
            ["A", "B", "A", "B"],
            ["A", "B", "A", "B"],
            ["A", "B", "C", "D"],
        ] {
            let items = load().await.unwrap();
            assert_eq!(
                items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
                expected
            );
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn paged_playlist_preserves_repeated_tracks_in_order() {
        let (server, task) = plex_responses(vec![
            ("GET /library/metadata/1?", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"playlist"}]}}"#),
            ("GET /playlists/1/items ", "200 OK", r#"{"MediaContainer":{"totalSize":3,"Metadata":[{"ratingKey":"7","playlistItemID":10},{"ratingKey":"8","playlistItemID":11}]}}"#),
            ("GET /playlists/1/items?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"offset":2,"totalSize":3,"Metadata":[{"ratingKey":"7","playlistItemID":12}]}}"#),
            ("GET /playlists/1/items?X-Plex-Container-Start=1&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"offset":1,"totalSize":3,"Metadata":[{"ratingKey":"8","playlistItemID":11},{"ratingKey":"7","playlistItemID":12}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        let detail = client.get_detail(&server, "1").await.unwrap();
        assert_eq!(
            detail
                .children
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["7", "8", "7"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn uncounted_plex_collections_continue_past_a_short_page() {
        let (server, task) = plex_responses(vec![
            ("GET /library/sections/1/collections ", "200 OK", r#"{"MediaContainer":{"size":2,"Metadata":[{"ratingKey":"1"},{"ratingKey":"2"}]}}"#),
            ("GET /library/sections/1/collections?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"offset":2,"Metadata":[{"ratingKey":"3"}]}}"#),
            ("GET /library/sections/1/collections?X-Plex-Container-Start=3&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"size":0}}"#),
            ("GET /library/sections/1/collections?X-Plex-Container-Start=1&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"offset":1,"Metadata":[{"ratingKey":"2"},{"ratingKey":"3"}]}}"#),
        ]).await;
        let items = PlexClient::new("test".into())
            .get_collections(&server, "1")
            .await
            .unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["1", "2", "3"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn series_navigation_rechecks_an_unavailable_route_and_loads_only_the_seasons() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = fixture_server(format!("http://{}", listener.local_addr().unwrap()));
        let fixture = tokio::spawn(async move {
            let (mut probe, _) = listener.accept().await.unwrap();
            let request = read_fixture_headers(&mut probe).await;
            assert!(request.starts_with("GET /identity "));
            assert!(!request.to_ascii_lowercase().contains("x-plex-token"));
            drop(probe);
            serve_test_identity(&listener, "m").await;
            for (path, body) in [
                (
                    "GET /library/metadata/1?includeGuids=1 ",
                    r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","childCount":1}]}}"#,
                ),
                (
                    "GET /library/metadata/1/children ",
                    r#"{"MediaContainer":{"size":2,"Directory":[{"key":"/library/metadata/1/allLeaves"}],"Metadata":[{"ratingKey":"2","type":"season","index":6}]}}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                assert!(read_fixture_headers(&mut socket).await.starts_with(path));
                socket.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        let client = PlexClient::new("test".into());
        let detail = client.series_overview(&server, "1").await.unwrap();
        assert_eq!(detail.children.len(), 1);
        assert_eq!(detail.children[0].index_number, Some(6));
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn series_navigation_retries_failed_children_but_never_skips_identity_or_auth() {
        let show = (
            "GET /library/metadata/1?includeGuids=1 ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","childCount":1}]}}"#,
        );
        let (server, task) = plex_responses(vec![
            show,
            ("GET /library/metadata/1/children ", "503 Unavailable", ""),
            (
                "GET /identity ",
                "200 OK",
                r#"{"MediaContainer":{"machineIdentifier":"different"}}"#,
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.series_overview(&server, "1").await,
            Err(CinlumError::Network { .. })
        ));
        task.await.unwrap();
        let (server, task) = plex_responses(vec![(show.0, "403 Forbidden", "")]).await;
        assert!(matches!(
            client.series_overview(&server, "1").await,
            Err(CinlumError::Auth { .. })
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn show_details_exclude_the_all_episodes_directory_from_season_counts() {
        let show = (
            "GET /library/metadata/1?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","childCount":2,"leafCount":24}]}}"#,
        );
        let seasons = (
            "GET /library/metadata/1/children ",
            "200 OK",
            r#"{"MediaContainer":{"size":3,"Directory":[{"key":"/library/metadata/1/allLeaves","title":"Alle Folgen","leafCount":24}],"Metadata":[{"ratingKey":"2","type":"season","index":0},{"ratingKey":"3","type":"season","index":6}]}}"#,
        );
        let (server, task) = plex_responses(vec![show, seasons]).await;
        let detail = PlexClient::new("test".into())
            .get_detail(&server, "1")
            .await
            .unwrap();
        assert_eq!(detail.children.len(), 2);
        assert_eq!(detail.children[0].index_number, Some(0));
        assert_eq!(detail.children[1].index_number, Some(6));
        task.await.unwrap();
    }

    #[test]
    fn paged_seasons_validate_raw_size_and_advance_by_real_rows() {
        let server = fixture_server("http://localhost".into());
        let mut page = serde_json::json!({"MediaContainer":{
            "size":3, "offset":6, "totalSize":8,
            "Directory":[{"key":"/library/metadata/1/allLeaves","title":"All episodes"}],
            "Metadata":[{"ratingKey":"7","type":"season"},{"ratingKey":"8","type":"season"}]
        }});
        let key = Some("/library/metadata/1/allLeaves");
        let result = plex_item_page(&server, &page, 6, key).unwrap();
        assert_eq!(result.total_count, Some(8));
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.items[0].id, "7");
        assert!(plex_library_page(&server, &page, 6).is_err());
        assert!(plex_item_page(&server, &page, 6, Some("/library/metadata/2/allLeaves")).is_err());
        page["MediaContainer"]["size"] = 2.into();
        assert!(plex_item_page(&server, &page, 6, key).is_err());
    }

    #[tokio::test]
    async fn show_details_accept_an_unpaged_season_list() {
        let show = (
            "GET /library/metadata/1?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","title":"High Potential","leafCount":31}]}}"#,
        );
        let seasons = r#"{"MediaContainer":{"size":2,"Metadata":[{"ratingKey":"2","type":"season"},{"ratingKey":"3","type":"season"}]}}"#;
        let (server, task) = plex_responses(vec![
            show,
            ("GET /library/metadata/1/children ", "200 OK", seasons),
            ("GET /library/metadata/1/children?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ", "200 OK", seasons),
        ]).await;
        let detail = PlexClient::new("test".into())
            .get_detail(&server, "1")
            .await
            .unwrap();
        assert_eq!(detail.children.len(), 2);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn show_details_reject_overlaps_and_duplicates_at_confirmed_offsets() {
        for next in [
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"3"},{"ratingKey":"4"}]}}"#,
            r#"{"MediaContainer":{"offset":2,"Metadata":[{"ratingKey":"2"},{"ratingKey":"3"}]}}"#,
        ] {
            let (server, task) = plex_responses(vec![
                ("GET /library/metadata/1?", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show"}]}}"#),
                ("GET /library/metadata/1/children ", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"2"},{"ratingKey":"3"}]}}"#),
                ("GET /library/metadata/1/children?X-Plex-Container-Start=2&X-Plex-Container-Size=2 ", "200 OK", next),
            ]).await;
            let client = PlexClient::new("test".into());
            assert!(matches!(
                client.get_detail(&server, "1").await,
                Err(CinlumError::Protocol { .. })
            ));
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn tv_details_use_the_correct_parent_count_for_unpaged_children() {
        let show = (
            "GET /library/metadata/1?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","childCount":1,"leafCount":12}]}}"#,
        );
        let seasons = (
            "GET /library/metadata/1/children ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"2","type":"season"}]}}"#,
        );
        let season = (
            "GET /library/metadata/2?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"2","type":"season","leafCount":1}]}}"#,
        );
        let episodes = (
            "GET /library/metadata/2/children ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"3","type":"episode"}]}}"#,
        );
        let (server, task) =
            plex_responses(vec![show, seasons, show, seasons, season, episodes]).await;
        let client = PlexClient::new("test".into());
        assert_eq!(
            client.get_overview(&server, "1").await.unwrap().children[0].id,
            "2"
        );
        assert_eq!(
            client.get_detail(&server, "1").await.unwrap().children[0].id,
            "2"
        );
        assert_eq!(
            client
                .get_playback_detail(&server, "2")
                .await
                .unwrap()
                .children[0]
                .id,
            "3"
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn tv_details_reject_repeated_pages_when_more_children_are_expected() {
        let show = (
            "GET /library/metadata/1?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show","childCount":2}]}}"#,
        );
        let seasons = r#"{"MediaContainer":{"Metadata":[{"ratingKey":"2","type":"season"}]}}"#;
        let (server, task) = plex_responses(vec![
            show,
            ("GET /library/metadata/1/children ", "200 OK", seasons),
            ("GET /library/metadata/1/children?X-Plex-Container-Start=1&X-Plex-Container-Size=1 ", "200 OK", seasons),
        ]).await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.get_detail(&server, "1").await,
            Err(CinlumError::Protocol { .. })
        ));
        task.await.unwrap();
    }

    #[tokio::test]
    async fn collections_and_children_honor_declared_plex_totals() {
        let collections = "GET /library/sections/1/collections ";
        let (server, task) = plex_responses(vec![
            (collections, "200 OK", r#"{"MediaContainer":{"totalSize":2,"Metadata":[{"ratingKey":"1"}]}}"#),
            ("GET /library/sections/1/collections?X-Plex-Container-Start=1&X-Plex-Container-Size=1 ", "503 Unavailable", ""),
            ("GET /library/metadata/1?", "200 OK", r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"album"}]}}"#),
            ("GET /library/metadata/1/children ", "200 OK", r#"{"MediaContainer":{"totalSize":2,"Metadata":[{"ratingKey":"2"}]}}"#),
            ("GET /library/metadata/1/children?X-Plex-Container-Start=1&X-Plex-Container-Size=1 ", "200 OK", r#"{"MediaContainer":{"offset":1,"totalSize":2,"Metadata":[{"ratingKey":"3"}]}}"#),
            ("GET /library/metadata/1/children?X-Plex-Container-Start=0&X-Plex-Container-Size=2 ", "200 OK", r#"{"MediaContainer":{"totalSize":2,"Metadata":[{"ratingKey":"2"}]}}"#),
            ("GET /library/metadata/1/children?X-Plex-Container-Start=1&X-Plex-Container-Size=1 ", "200 OK", r#"{"MediaContainer":{"offset":1,"totalSize":2,"Metadata":[{"ratingKey":"3"}]}}"#),
        ]).await;
        let client = PlexClient::new("test".into());
        assert!(client.get_collections(&server, "1").await.is_err());
        let detail = client.get_detail(&server, "1").await.unwrap();
        assert_eq!(
            detail
                .children
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3"]
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn collection_detail_retries_failed_children_and_accepts_empty_containers() {
        for (body, path) in [
            (
                r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"album"}]}}"#,
                "GET /library/metadata/1/children ",
            ),
            (
                r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"artist"}]}}"#,
                "GET /library/metadata/1/children ",
            ),
            (
                r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"collection"}]}}"#,
                "GET /library/collections/1/children ",
            ),
        ] {
            let meta = ("GET /library/metadata/1?", "200 OK", body);
            let (server, fixture) = plex_responses(vec![
                meta,
                (path, "503 Unavailable", ""),
                meta,
                (path, "503 Unavailable", ""),
                meta,
                (path, "200 OK", r#"{"MediaContainer":{"size":0}}"#),
                meta,
                (
                    path,
                    "200 OK",
                    r#"{"MediaContainer":{"totalSize":1,"Metadata":[{"ratingKey":"2"}]}}"#,
                ),
            ])
            .await;
            let client = PlexClient::new("test".into());
            assert_eq!(
                client.get_overview(&server, "1").await.unwrap().item.id,
                "1"
            );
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
            fixture.await.unwrap();
        }
    }

    #[tokio::test]
    async fn season_children_failure_is_distinct_from_an_empty_season() {
        let metadata = (
            "GET /library/metadata/1?",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"season"}]}}"#,
        );
        let (server, fixture) = plex_responses(vec![
            metadata,
            ("GET /library/metadata/1/children ", "503 Unavailable", ""),
            metadata,
            (
                "GET /library/metadata/1/children ",
                "200 OK",
                r#"{"MediaContainer":{"Metadata":[]}}"#,
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.get_overview(&server, "1").await,
            Err(CinlumError::Network { .. })
        ));
        assert!(
            client
                .get_detail(&server, "1")
                .await
                .unwrap()
                .children
                .is_empty()
        );
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn standalone_client_requires_storage_for_linked_servers() {
        let client = PlexClient::new("test".into());
        let mut server = fixture_server("http://127.0.0.1:1".into());
        assert_eq!(client.route_member(&server).unwrap(), None);
        server.plex_linked = true;
        assert!(client.route_member(&server).is_err());
        assert!(client.server_write_base(&server).await.is_err());
        assert!(client.metadata_route(&server).await.is_none());
    }

    #[tokio::test]
    async fn genre_changes_fail_before_title_write_but_unchanged_genres_allow_edits() {
        let metadata = (
            "GET /library/metadata/1 ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","Genre":[{"tag":"Comedy"}]}]}}"#,
        );
        let (server, fixture) = plex_responses(vec![
            metadata,
            metadata,
            metadata,
            (
                "PUT /library/metadata/1?id=1&title.value=Film&",
                "200 OK",
                "",
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        let mut edit = MetadataEditFields {
            title: Some("Film".into()),
            sort_title: None,
            summary: None,
            tagline: None,
            year: None,
            content_rating: None,
            genres: Some(vec!["Drama".into()]),
        };
        assert!(matches!(
            client.edit_metadata(&server, "1", &edit).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        edit.genres = Some(vec![]);
        assert!(matches!(
            client.edit_metadata(&server, "1", &edit).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        edit.genres = Some(vec!["Comedy".into()]);
        edit.title = None;
        let linked =
            PlexClient::new("test".into()).with_linked_member(|_| Ok(Some("member".into())));
        let (read_server, read_fixture) = plex_responses(vec![metadata, metadata]).await;
        linked
            .edit_metadata(&read_server, "1", &edit)
            .await
            .unwrap();
        edit.genres = Some(vec![]);
        assert!(matches!(
            linked.edit_metadata(&read_server, "1", &edit).await,
            Err(CinlumError::InvalidInput { .. })
        ));
        read_fixture.await.unwrap();
        edit.genres = Some(vec!["Comedy".into()]);
        edit.title = Some("Film".into());
        client.edit_metadata(&server, "1", &edit).await.unwrap();
        fixture.await.unwrap();
    }

    #[tokio::test]
    async fn summary_edit_never_locks_or_replaces_a_concurrently_changed_title() {
        let (server, fixture) = plex_responses(vec![
            (
                "GET /library/metadata/1 ",
                "200 OK",
                r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","title":"Old"}]}}"#,
            ),
            (
                "GET /library/metadata/1 ",
                "200 OK",
                r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","title":"Changed"}]}}"#,
            ),
            (
                "PUT /library/metadata/1?id=1&summary.value=Edited HTTP/",
                "200 OK",
                "",
            ),
        ])
        .await;
        let client = PlexClient::new("test".into());
        for title in ["Old", "Changed"] {
            let item = client
                .get_json(&server, "/library/metadata/1")
                .await
                .unwrap();
            assert_eq!(item["MediaContainer"]["Metadata"][0]["title"], title);
        }
        client
            .edit_metadata(
                &server,
                "1",
                &MetadataEditFields {
                    title: None,
                    sort_title: None,
                    summary: Some("Edited".into()),
                    tagline: None,
                    year: None,
                    content_rating: None,
                    genres: None,
                },
            )
            .await
            .unwrap();
        fixture.await.unwrap();
    }

    #[test]
    fn equal_resolution_labels_prefer_video_width_then_server_order() {
        let media = |id, label: &str, width| {
            serde_json::json!({
                "id":id, "videoResolution":label, "Part":[{"Stream":[
                    {"streamType":1, "width":width}, {"streamType":2, "width":9000}
                ]}]
            })
        };
        let versions = parse_plex_versions(
            &fixture_server("http://fixture".into()),
            &serde_json::json!({"Media":[media(1,"4k",3840), media(2,"4k",4096),
                media(3,"2160p",4096), media(4,"1080",5120)]}),
        );
        assert_eq!(
            crate::services::versions::preferred_version(&versions)
                .unwrap()
                .id,
            "2"
        );
    }

    #[tokio::test]
    async fn split_headers_are_read_until_complete() {
        let (mut writer, mut reader) = tokio::io::duplex(8);
        let (_, request) = tokio::join!(
            writer.write_all(b"GET / HTTP/1.1\r\nX-Fixture: yes\r\n\r\n"),
            read_fixture_headers(&mut reader)
        );
        assert!(request.ends_with("X-Fixture: yes\r\n\r\n"));
    }

    #[tokio::test]
    async fn unrelated_local_artwork_metadata_never_reaches_the_catalog() {
        let (server, task) = plex_responses(vec![(
            "GET /library/metadata/7 ",
            "200 OK",
            r#"{"MediaContainer":{"Metadata":[{"ratingKey":"8","guid":"plex://movie/other"}]}}"#,
        )])
        .await;
        let catalog = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", catalog.local_addr().unwrap());
        let client = PlexClient::new("test".into());
        tokio::select! {
            _ = catalog.accept() => panic!("unexpected lookup for another local item"),
            result = client.fallback_artwork_from(&server, "7", "thumb", "fixture", &base) => {
                assert!(result.unwrap().is_none());
            }
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn catalog_artwork_fallback_preserves_identity_and_credential_boundaries() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server: ServerConnection = serde_json::from_value(serde_json::json!({
            "id":"test","name":"test","server_type":"Plex","base_url":base,
            "alternate_urls":[],"access_token":"server-session","machine_id":"test","is_owned":true,
            "is_online":true,"profile_id":"default"
        }))
        .unwrap();
        let task = tokio::spawn(async move {
            serve_test_identity(&listener, "test").await;
            for call in 0..4 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                let body = if call % 2 == 0 {
                    assert!(request.starts_with("GET /library/metadata/7 "));
                    assert!(request.to_ascii_lowercase().contains("x-plex-token: server-session"));
                    assert!(!request.contains("catalog-session"));
                    serde_json::json!({"MediaContainer":{"Metadata":[{"guid":"plex://movie/catalog-id"}]}})
                } else {
                    assert!(request.starts_with("GET /library/metadata/catalog-id "));
                    assert!(request.to_ascii_lowercase().contains("x-plex-token: catalog-session"));
                    assert!(!request.contains("server-session"));
                    serde_json::json!({"MediaContainer":{"Metadata":[{
                        "ratingKey":if call==1 {"catalog-id"} else {"unrelated-id"},
                        "title":"A localized title","thumb":"https://images.example.test/poster.jpg",
                        "art":"https://images.example.test/backdrop.jpg"}]}})
                }.to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
            }
        });
        let client = PlexClient::new("test".into());
        let recovered = client
            .fallback_artwork_from(&server, "7", "art", "catalog-session", &base)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recovered, "https://images.example.test/backdrop.jpg",
            "external image URLs must not receive the account token"
        );
        assert!(
            client
                .fallback_artwork_from(&server, "7", "thumb", "catalog-session", &base)
                .await
                .unwrap()
                .is_none(),
            "never use another catalog item's artwork"
        );
        task.await.unwrap();
    }

    #[test]
    fn catalog_recovery_fetches_display_sized_posters_and_episode_stills() {
        let original = "https://image.tmdb.org/t/p/original/poster.jpg";
        assert_eq!(
            display_sized_catalog_artwork(original, "thumb", Some("movie")),
            "https://image.tmdb.org/t/p/w500/poster.jpg"
        );
        assert_eq!(
            display_sized_catalog_artwork(original, "thumb", Some("episode")),
            "https://image.tmdb.org/t/p/w780/poster.jpg"
        );
        assert_eq!(
            display_sized_catalog_artwork(original, "art", Some("movie")),
            "https://image.tmdb.org/t/p/w1280/poster.jpg"
        );
        for unchanged in [
            "https://images.example.test/t/p/original/poster.jpg",
            "https://image.tmdb.org/t/p/w342/poster.jpg",
            "https://image.tmdb.org/t/p/original/",
            "http://image.tmdb.org/t/p/original/poster.jpg",
        ] {
            assert_eq!(
                display_sized_catalog_artwork(unchanged, "thumb", Some("movie")),
                unchanged
            );
        }
    }

    #[test]
    fn numeric_plex_subtitle_flags_and_inherited_artwork_are_preserved() {
        let server: ServerConnection = serde_json::from_value(serde_json::json!({
            "id":"test","name":"test","server_type":"Plex","base_url":"http://localhost:32400",
            "alternate_urls":[],"access_token":"test","machine_id":"test","is_owned":true,
            "is_online":true,"profile_id":"default"
        }))
        .unwrap();
        let versions = parse_plex_versions(
            &server,
            &serde_json::json!({"Media":[{"id":1,"Part":[{
            "id":2,"Stream":[
                {"id":3,"streamType":3,"selected":1,"default":1,"forced":0,"codec":"srt"},
                {"id":4,"streamType":3,"selected":false,"default":false,"forced":true,"codec":"srt"}
            ]}]}]}),
        );
        assert!(versions[0].streams[0].is_selected);
        assert!(versions[0].streams[0].is_default);
        assert!(!versions[0].streams[0].is_forced);
        assert!(!versions[0].streams[1].is_selected);
        assert!(versions[0].streams[1].is_forced);
        let item = parse_plex_item(
            &server,
            &serde_json::json!({"ratingKey":"7","type":"season",
            "title":"Season 1","parentThumb":"/library/metadata/1/thumb","parentArt":"/library/metadata/1/art"}),
        );
        assert!(
            item.thumb_url
                .unwrap()
                .contains("url=%2Flibrary%2Fmetadata%2F1%2Fthumb")
        );
        assert!(
            item.art_url
                .unwrap()
                .contains("url=%2Flibrary%2Fmetadata%2F1%2Fart")
        );
    }

    #[tokio::test]
    async fn person_credits_use_plex_actor_filter_and_exclude_episode_rows() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            serve_test_identity(&listener, "test").await;
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = read_fixture_headers(&mut socket).await;
            assert!(
                request.starts_with("GET /library/all?actor=42&"),
                "Plex actor.id can return unrelated credits: {request}"
            );
            let body=serde_json::json!({"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"movie","title":"Film"},{"ratingKey":"2","type":"show","title":"Series"},{"ratingKey":"3","type":"episode","title":"Episode"}]}}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        });
        let server:ServerConnection=serde_json::from_value(serde_json::json!({"id":"test","name":"test","server_type":"Plex","base_url":base,"alternate_urls":[],"access_token":"test","machine_id":"test","is_owned":true,"is_online":true,"profile_id":"default"})).unwrap();
        let person = PersonCredit {
            id: "42".into(),
            name: "Actor".into(),
            role: None,
            kind: "Actor".into(),
            thumb_url: None,
        };
        let (credits, incomplete) = PlexClient::new("test".into())
            .person_items(&server, &person)
            .await
            .unwrap();
        task.await.unwrap();
        assert!(!incomplete);
        assert_eq!(credits.len(), 2);
        assert!(credits.iter().any(|i| i.media_type == MediaType::Movie));
        assert!(credits.iter().any(|i| i.media_type == MediaType::Show));
    }

    #[tokio::test]
    async fn playback_retry_still_requires_children_but_accepts_empty_results() {
        let show = r#"{"MediaContainer":{"Metadata":[{"ratingKey":"1","type":"show"}]}}"#;
        let expanded = ("GET /library/metadata/1?includeChapters=1", "200 OK", show);
        let basic = ("GET /library/metadata/1?includeGuids=1 ", "200 OK", show);
        let path = "GET /library/metadata/1/children ";
        let failure = (path, "503 Unavailable", "");
        let (server, task) = plex_responses(vec![
            expanded,
            failure,
            basic,
            failure,
            expanded,
            failure,
            basic,
            (path, "200 OK", r#"{"MediaContainer":{"Metadata":[]}}"#),
            basic,
            failure,
        ])
        .await;
        let client = PlexClient::new("test".into());
        assert!(matches!(
            client.get_playback_detail(&server, "1").await,
            Err(CinlumError::Network { .. })
        ));
        assert!(
            client
                .get_playback_detail(&server, "1")
                .await
                .unwrap()
                .children
                .is_empty()
        );
        assert!(
            client
                .get_overview(&server, "1")
                .await
                .unwrap()
                .children
                .is_empty()
        );
        task.await.unwrap();
    }

    #[tokio::test]
    async fn playback_recovers_when_marker_metadata_is_invalid() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = ServerConnection {
            plex_linked: false,
            id: "s".into(),
            name: "Test".into(),
            server_type: ServerType::Plex,
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            alternate_urls: vec![],
            access_token: "test".into(),
            user_id: None,
            machine_id: "m".into(),
            is_owned: false,
            is_online: true,
            profile_id: "p".into(),
        };
        let fixture = tokio::spawn(async move {
            serve_test_identity(&listener, "m").await;
            for expanded in [true, false] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("GET /library/metadata/42?"));
                assert_eq!(request.contains("includeMarkers=1"), expanded);
                assert!(request.to_lowercase().contains("x-plex-token: test"));
                let body = if expanded {
                    "{"
                } else {
                    r#"{"MediaContainer":{"Metadata":[{"ratingKey":"42","type":"movie","Media":[{"id":2,"Part":[{"id":3}]}]}]}}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let detail = PlexClient::new("test".into())
            .get_playback_detail(&server, "42")
            .await
            .unwrap();
        fixture.await.unwrap();
        assert_eq!(detail.versions[0].part_id, "3");
    }

    #[tokio::test]
    async fn overview_skips_expensive_hubs_and_preserves_cast_and_episode_metadata() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let fixture = tokio::spawn(async move {
            serve_test_identity(&listener, "m").await;
            let mut paths = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                paths.push(
                    read_fixture_headers(&mut socket)
                        .await
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .to_string(),
                );
                let body = r#"{"MediaContainer":{"Metadata":[{
                    "ratingKey":"42","type":"episode","title":"First Blood",
                    "grandparentTitle":"Dexter","grandparentRatingKey":"12",
                    "parentRatingKey":"35","parentIndex":5,"index":5,
                    "Role":[{"id":1,"tag":"Michael C. Hall","role":"Dexter Morgan","thumb":"https://images.example.test/hall.jpg"}]
                }]}}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            paths
        });
        let server = ServerConnection {
            plex_linked: false,
            id: "s".into(),
            name: "Test".into(),
            server_type: ServerType::Plex,
            base_url: url,
            alternate_urls: vec![],
            access_token: "test".into(),
            user_id: None,
            machine_id: "m".into(),
            is_owned: true,
            is_online: true,
            profile_id: "p".into(),
        };
        let client = PlexClient::new("test".into());
        let versions = parse_plex_versions(
            &server,
            &serde_json::json!({"Media":[{"id":1,"container":"mkv","Part":[{"id":7,"key":"/parts/7/file.mkv","Stream":[{"id":9,"streamType":3,"codec":"srt","key":"/library/streams/9"},{"id":10,"streamType":4,"codec":"lrc","key":"/library/streams/10"}]}]}]}),
        );
        assert_eq!(versions[0].streams[1].kind, StreamKind::Lyrics);
        let mut candidates = versions.clone();
        let streams = &mut candidates[0].streams;
        streams[0].codec = "txt".into(); // a subtitle, not lyrics
        let mut unkeyed = streams[1].clone();
        unkeyed.codec = "txt".into();
        unkeyed.external_url = None;
        streams.insert(1, unkeyed);
        assert_eq!(PlexClient::lyric_stream(&candidates).unwrap().0.id, "10");
        candidates[0].streams[1].external_url = Some("https://example.org/song.txt".into());
        assert_eq!(
            PlexClient::lyric_stream(&candidates).unwrap().0.codec,
            "txt"
        );
        let subtitle_url = versions[0].streams[0].external_url.as_ref().unwrap();
        assert!(subtitle_url.contains("/library/streams/9?"));
        assert!(!subtitle_url.contains("photo/:/transcode"));
        let overview = client.get_overview(&server, "42").await.unwrap();
        assert_eq!(overview.item.title, "First Blood");
        assert_eq!(overview.item.grandparent_title.as_deref(), Some("Dexter"));
        assert_eq!(overview.item.grandparent_id.as_deref(), Some("12"));
        assert_eq!(overview.item.parent_id.as_deref(), Some("35"));
        assert_eq!(overview.item.parent_index_number, Some(5));
        assert_eq!(overview.item.index_number, Some(5));
        assert_eq!(
            overview.cast[0].thumb_url.as_deref(),
            Some("https://images.example.test/hall.jpg")
        );
        let detail = client.get_detail(&server, "42").await.unwrap();
        assert_eq!(detail.item.grandparent_id, overview.item.grandparent_id);
        assert_eq!(detail.item.parent_id, overview.item.parent_id);
        let paths = fixture.await.unwrap();
        assert!(!paths[0].contains("includeRelated"));
        assert!(!paths[0].contains("includeExtras"));
        assert!(paths[1].contains("includeRelated=1"));
        assert!(paths[1].contains("includeChapters=1"));
        assert!(paths[1].contains("includeMarkers=1"));
    }
}
