use super::{PlexClient, plex_identity_matches, version_part_url};
use crate::models::{MediaVersion, PlaybackSessionInfo, ServerConnection};
use futures_util::{StreamExt, stream};
use reqwest::{StatusCode, header};
use serde_json::Value;
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::time::Instant;
use url::Url;

const MAX_ROUTES: usize = 8;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

fn server_url(route: &str) -> Option<Url> {
    let url = Url::parse(route.trim_end_matches('/')).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

pub(super) fn same_route(a: &str, b: &str) -> bool {
    server_url(a).is_some_and(|url| Some(url) == server_url(b))
}

fn plex_direct_address(url: &Url) -> Option<&str> {
    let (encoded, certificate) = url
        .host_str()?
        .strip_suffix(".plex.direct")?
        .split_once('.')?;
    (!encoded.is_empty() && !certificate.is_empty() && !certificate.contains('.'))
        .then_some(encoded)
}

fn plex_lan_ip(url: &Url) -> Option<Ipv4Addr> {
    let encoded = plex_direct_address(url)?;
    let ip: Ipv4Addr = encoded.replace('-', ".").parse().ok()?;
    (ip.is_private() && encoded == ip.to_string().replace('.', "-")).then_some(ip)
}

// A plex.direct hostname alone does not authorize an unencrypted connection.
// Use the account's independent LAN address and port only when they agree.
fn numeric_route(connection: &Value, uri: &str) -> Option<String> {
    let url = server_url(uri)?;
    let ip = plex_lan_ip(&url)?;
    let port = url.port_or_known_default()?;
    if connection["address"].as_str()?.parse::<Ipv4Addr>().ok()? != ip
        || connection["port"].as_u64()? != u64::from(port)
        || url.path() != "/"
        || port == 0
    {
        return None;
    }
    Some(format!("http://{ip}:{port}"))
}

// Reserve room in the first probe batch for a public route, a local HTTP
// candidate and the working base. Keep the remaining advertisements for
// storage and subsequent checks against the account's complete listing.
fn ranked_routes(mut routes: Vec<(bool, u8, String)>, base: Option<&str>) -> Vec<String> {
    routes.sort_by_key(|(http, rank, _)| (*http, *rank));
    let mut seen = std::collections::HashSet::new();
    routes.retain(|(_, _, route)| seen.insert(server_url(route)));
    let reserved = [
        routes.iter().position(|(_, rank, _)| *rank != 0),
        routes
            .iter()
            .position(|(http, rank, _)| *http && *rank == 0),
        routes
            .iter()
            .position(|(_, _, route)| base.is_some_and(|base| same_route(route, base))),
    ]
    .into_iter()
    .flatten()
    .collect::<std::collections::HashSet<_>>();
    let mut budget = MAX_ROUTES - reserved.len();
    let mut probes = Vec::new();
    let mut remaining = Vec::new();
    for (index, (_, _, url)) in routes.into_iter().enumerate() {
        if reserved.contains(&index) {
            probes.push(url);
        } else if budget > 0 {
            budget -= 1;
            probes.push(url);
        } else {
            remaining.push(url);
        }
    }
    probes.extend(remaining);
    probes
}

pub(super) fn advertised_routes(resource: &Value) -> Vec<String> {
    let mut ranked = Vec::new();
    for connection in resource["connections"].as_array().into_iter().flatten() {
        let Some(uri) = connection["uri"].as_str() else {
            continue;
        };
        let Some(url) = server_url(uri) else { continue };
        if resource["httpsRequired"].as_bool() == Some(true) && url.scheme() != "https" {
            continue;
        }
        let rank = if connection["relay"].as_bool() == Some(true) {
            2
        } else if connection["local"].as_bool() == Some(true) {
            0
        } else {
            1
        };
        ranked.push((url.scheme() == "http", rank, uri.to_string()));
    }
    // Never persist synthesized routes as account-advertised addresses.
    let mut routes = ranked_routes(ranked, None);
    prefer_https(&mut routes);
    routes
}

fn prefer_https(routes: &mut [String]) {
    // Restore transport priority across batches after reserving early
    // positions for distinct route types.
    routes.sort_by_key(|route| server_url(route).is_some_and(|url| url.scheme() == "http"));
}

// A session can outlive a change of metadata base. Keep recognition separate
// from the budget for speculative network requests.
fn saved_routes(server: &ServerConnection, linked: bool) -> Vec<String> {
    let saved = std::iter::once(&server.base_url).chain(&server.alternate_urls);
    let ambiguous = if linked {
        ambiguous_numeric_routes(server)
    } else {
        Default::default()
    };
    let ranked = saved
        .filter_map(|route| {
            let url = server_url(route)?;
            if ambiguous.contains(&url) {
                return None;
            }
            let local = plex_lan_ip(&url).is_some()
                || match url.host() {
                    Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_unique_local() || ip.is_loopback(),
                    _ => false,
                };
            Some((url.scheme() == "http", u8::from(!local), route.clone()))
        })
        .collect();
    ranked_routes(ranked, Some(&server.base_url))
}

fn connection_routes(server: &ServerConnection, linked: bool) -> Vec<String> {
    let mut routes = saved_routes(server, linked);
    prefer_https(&mut routes);
    routes
}

/// An alternate's identity alone cannot displace the saved base for metadata
/// reads. Keep HTTPS first among alternates and during discovery.
pub(super) fn metadata_routes(server: &ServerConnection, linked: bool) -> Vec<String> {
    let mut routes = saved_routes(server, linked);
    prefer_https(&mut routes);
    routes.sort_by_key(|route| !same_route(route, &server.base_url));
    routes
}

impl ServerConnection {
    /// Consent follows this profile, Plex member, machine and exact saved HTTPS base.
    pub fn plex_timeline_trust_key(&self) -> Option<String> {
        let url = server_url(&self.base_url)?;
        if !self.plex_linked
            || self.server_type != crate::models::ServerType::Plex
            || url.scheme() != "https"
            || plex_direct_address(&url).is_some()
        {
            return None;
        }
        serde_json::to_string(&(crate::models::ProgressOwner::from(self), url.as_str())).ok()
    }
}

// A custom proxy can answer /identity yet synthesize a success or a
// refusal for the write. Manual servers keep their configured transport.
pub(super) fn linked_write_routes(server: &ServerConnection) -> Vec<String> {
    let mut routes = metadata_routes(server, true);
    routes.retain(|route| {
        server_url(route).is_some_and(|url| {
            url.scheme() == "https" && url.path() == "/" && plex_direct_address(&url).is_some()
        })
    });
    routes
}

// Older development builds could save a generated route and its source
// together. Require fresh evidence for that pair on a linked account.
fn ambiguous_numeric_routes(server: &ServerConnection) -> HashSet<Url> {
    let saved = std::iter::once(&server.base_url).chain(&server.alternate_urls);
    let mut ambiguous = std::collections::HashSet::new();
    for route in saved {
        if let Some(url) = server_url(route)
            && url.path() == "/"
            && let Some(ip) = plex_lan_ip(&url)
            && let Some(port) = url.port_or_known_default()
        {
            ambiguous.insert(Url::parse(&format!("http://{ip}:{port}")).expect("IPv4 endpoint"));
        }
    }
    ambiguous
}

fn saved_numeric_routes(server: &ServerConnection) -> HashSet<Url> {
    let ambiguous = ambiguous_numeric_routes(server);
    std::iter::once(&server.base_url)
        .chain(&server.alternate_urls)
        .filter_map(|url| server_url(url))
        .filter(|url| ambiguous.contains(url))
        .collect()
}

fn permits_http(resource: &Value, server: &ServerConnection) -> bool {
    resource["httpsRequired"].as_bool() == Some(false)
        && resource["clientIdentifier"].as_str() == Some(&server.machine_id)
        && resource["provides"]
            .as_str()
            .is_some_and(|s| s.split(',').any(|role| role == "server"))
}

fn advertised_numeric_routes(resource: &Value, stored: &HashSet<Url>) -> Vec<String> {
    advertised_routes(resource)
        .into_iter()
        .filter(|route| server_url(route).is_some_and(|url| stored.contains(&url)))
        .collect()
}

fn playback_route_error() -> crate::CinlumError {
    crate::CinlumError::Network {
        message: "Plex no longer confirms the playback route. Refresh the server and try again."
            .into(),
    }
}

fn registered_urls(server: &ServerConnection) -> HashSet<Url> {
    std::iter::once(&server.base_url)
        .chain(&server.alternate_urls)
        .filter_map(|route| server_url(route))
        .collect()
}

// Keep the validated registration stable while the engine builds the
// native session. No further network requests are needed during handoff.
pub(crate) struct PlaybackRoute {
    pub(crate) base: String,
    pub(crate) keep_hls: bool,
    pub(crate) use_hls: bool,
    _registration: Option<std::fs::File>,
}

#[derive(Clone, Copy)]
struct FileProbe<'a> {
    version: &'a MediaVersion,
    deadline: Instant,
}

// Two Plex Direct names can generate the same endpoint. Keep the specific
// normalized alias that authorized the probe until the final listing check.
#[derive(Debug, PartialEq, Eq)]
struct RouteCandidate {
    base: String,
    alias: Option<Url>,
}

impl RouteCandidate {
    fn saved(base: String) -> Self {
        Self { base, alias: None }
    }

    fn matches(&self, other: &Self) -> bool {
        self.alias == other.alias && same_route(&self.base, &other.base)
    }
}

fn numeric_fallbacks(resource: &Value, server: &ServerConnection) -> Vec<RouteCandidate> {
    registered_numeric_routes(resource, server, server)
}

// Recovery can use a newly added alias, but cannot recreate an address
// explicitly removed since the original metadata read.
fn recovery_fallbacks(
    resource: &Value,
    original: &ServerConnection,
    current: &ServerConnection,
) -> Vec<RouteCandidate> {
    let saved = registered_urls(original);
    numeric_fallbacks(resource, current)
        .into_iter()
        .filter(|route| {
            route.alias.is_none()
                || server_url(&route.base).is_some_and(|url| !saved.contains(&url))
        })
        .collect()
}

// A route must have the same provenance in the captured and current
// registration. A removed explicit address cannot become a generated one.
fn registered_numeric_routes(
    resource: &Value,
    server: &ServerConnection,
    current: &ServerConnection,
) -> Vec<RouteCandidate> {
    if !permits_http(resource, server) {
        return vec![];
    }
    let saved = registered_urls(server);
    let registered = registered_urls(current);
    let mut numeric = saved_numeric_routes(server);
    numeric.extend(saved_numeric_routes(current));
    numeric.retain(|url| saved.contains(url) && registered.contains(url));
    let advertised = advertised_numeric_routes(resource, &numeric)
        .into_iter()
        .map(RouteCandidate::saved);
    let generated = resource["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["local"].as_bool() == Some(true) && c["relay"].as_bool() == Some(false))
        .filter_map(|c| {
            let uri = c["uri"].as_str()?;
            let url = server_url(uri)?;
            if !saved.contains(&url) || !registered.contains(&url) {
                return None;
            }
            let base = numeric_route(c, uri)?;
            let endpoint = server_url(&base)?;
            (!saved.contains(&endpoint) && !registered.contains(&endpoint)).then_some(
                RouteCandidate {
                    base,
                    alias: Some(url),
                },
            )
        });
    advertised.chain(generated).collect()
}

fn starts_at_zero(value: &str) -> bool {
    let Some((unit, range)) = value.split_once(' ') else {
        return false;
    };
    let Some((interval, total)) = range.split_once('/') else {
        return false;
    };
    let Some((start, end)) = interval.split_once('-') else {
        return false;
    };
    let decimal = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    unit.eq_ignore_ascii_case("bytes")
        && decimal(start) == Some(0)
        && decimal(end)
            .is_some_and(|last| total == "*" || decimal(total).is_some_and(|length| last < length))
}

/// Captured once from the original edition. Do not retain the token or
/// use a refreshed Part.key to infer where the player is connected.
#[derive(Clone)]
pub struct PlexPlaybackPart {
    route: Url,
    version_id: String,
    part: PartIdentity,
    item_id: String,
}

#[derive(Clone, PartialEq, Eq)]
enum PartIdentity {
    Id(String),
    Key([u8; 32]),
}

impl PartIdentity {
    fn from_version(version: &MediaVersion) -> Option<Self> {
        use sha2::{Digest, Sha256};
        if !version.part_id.trim().is_empty() {
            return Some(Self::Id(version.part_id.clone()));
        }
        // Capture validates the original key against the playing URL. Keep
        // only its digest because a provider query can contain credentials.
        let key = version.part_key.as_deref().filter(|key| !key.is_empty())?;
        Some(Self::Key(Sha256::digest(key.as_bytes()).into()))
    }
}

impl PlexPlaybackPart {
    pub(crate) fn capture(
        base: &str,
        item_id: &str,
        versions: &[MediaVersion],
        session: &PlaybackSessionInfo,
    ) -> Option<Self> {
        let version = versions.iter().find(|v| v.id == session.version_id)?;
        if session.is_offline {
            return None;
        }
        // A transcode URL identifies the playlist, not the underlying file.
        // Validate an ID-less key before retaining its digest in either mode.
        if session.is_direct_play {
            let prefix = version_part_url(base, version, "").ok()?;
            let token = session.stream_url.strip_prefix(&prefix)?;
            if token.contains(['&', '#']) {
                return None;
            }
        } else if version.part_id.trim().is_empty() {
            version_part_url(base, version, "").ok()?;
        }
        Some(Self {
            route: server_url(base)?,
            version_id: version.id.clone(),
            part: PartIdentity::from_version(version)?,
            item_id: item_id.to_owned(),
        })
    }

    pub(crate) fn changed(&self, versions: &[MediaVersion]) -> bool {
        let Some(version) = versions.iter().find(|v| v.id == self.version_id) else {
            return !versions.is_empty();
        };
        // A complete identity of a different kind cannot be reconciled
        // with the capture by retrying the same refresh.
        if version.part_id.trim().is_empty()
            && version_part_url(self.route.as_str(), version, "").is_err()
        {
            return false;
        }
        PartIdentity::from_version(version).is_some_and(|current| current != self.part)
    }

    pub(crate) fn matches(
        &self,
        item_id: &str,
        session: &PlaybackSessionInfo,
        versions: &[MediaVersion],
    ) -> bool {
        self.item_id == item_id
            && self.version_id == session.version_id
            // Desktop extracts streams from the first matching edition.
            && versions.iter().find(|v| v.id == self.version_id)
                .and_then(PartIdentity::from_version).as_ref() == Some(&self.part)
    }
}

impl PlexClient {
    async fn probe_identity(&self, route: &str, machine_id: &str) -> bool {
        if machine_id.trim().is_empty() {
            return false;
        }
        let Ok(response) = self
            .http
            .get(format!("{}/identity", route.trim_end_matches('/')))
            .headers(self.base_headers(None))
            .timeout(PROBE_TIMEOUT)
            .send()
            .await
        else {
            return false;
        };
        response.status().is_success()
            && response
                .json::<Value>()
                .await
                .is_ok_and(|identity| plex_identity_matches(&identity, machine_id))
    }

    // Discovery lists HTTPS first. Reserve one slot for the first permitted
    // LAN HTTP address so a long list of slow HTTPS probes cannot starve it.
    pub(super) async fn probe_discovery(&self, urls: &[String], machine: &str) -> Option<String> {
        let split =
            urls.partition_point(|url| server_url(url).is_some_and(|url| url.scheme() == "https"));
        let mut order: Vec<_> = (0..urls.len()).collect();
        if split >= MAX_ROUTES && split < urls.len() {
            order[MAX_ROUTES - 1..=split].rotate_right(1);
        }
        self.probe_ordered(urls, machine, order, Duration::from_secs(9))
            .await
    }

    pub(super) async fn probe_urls(&self, urls: &[String], machine: &str) -> Option<String> {
        self.probe_ordered(
            urls,
            machine,
            (0..urls.len()).collect(),
            Duration::from_secs(9),
        )
        .await
    }

    async fn probe_ordered(
        &self,
        urls: &[String],
        machine: &str,
        order: Vec<usize>,
        budget: Duration,
    ) -> Option<String> {
        // Record completed identities immediately while preserving preference.
        let probes = stream::iter(order)
            .map(|index| async move {
                (
                    index,
                    server_url(&urls[index]).is_some()
                        && self.probe_identity(&urls[index], machine).await,
                )
            })
            .buffer_unordered(MAX_ROUTES);
        tokio::pin!(probes);
        let deadline = Instant::now() + budget;
        let mut finished = vec![false; urls.len()];
        let mut first_pending = 0;
        let mut best = urls.len();
        while let Ok(Some((index, matches))) =
            tokio::time::timeout_at(deadline, probes.next()).await
        {
            finished[index] = true;
            if matches {
                best = best.min(index);
            }
            while first_pending < best && finished[first_pending] {
                first_pending += 1;
            }
            if first_pending == best {
                break;
            }
        }
        urls.get(best).cloned()
    }

    // Read the captured account and its current addresses under one lock.
    // Recovery releases it before probing. Final handoff retains it.
    fn playback_server(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
    ) -> crate::error::Result<(ServerConnection, Option<std::fs::File>)> {
        let lock = if member.is_some()
            && let Some(storage) = &self.storage
        {
            storage.plex_link_lock(&server.profile_id, false)?
        } else {
            None
        };
        if !self.route_link_current(server, member) {
            return Err(playback_route_error());
        }
        let current = match (&self.storage, member) {
            (Some(storage), Some(_)) => {
                storage.get_server_for_profile(&server.id, &server.profile_id)?
            }
            _ => server.clone(),
        };
        Ok((current, lock))
    }

    // Check credentials and route membership together under the same local
    // profile lock. The caller retains the lock through an HTTP file probe.
    fn playback_registration(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        route: &RouteCandidate,
        resource: Option<&Value>,
    ) -> crate::error::Result<PlaybackRoute> {
        let (current, lock) = self.playback_server(server, member)?;
        if member.is_some() {
            let mut ordinary = registered_urls(&current);
            // A companion alias in either registration requires explicit
            // numeric authorization, even if a refresh removed that alias.
            for url in ambiguous_numeric_routes(server)
                .into_iter()
                .chain(ambiguous_numeric_routes(&current))
            {
                ordinary.remove(&url);
            }
            let allowed = match resource {
                Some(listing)
                    if route.alias.is_none()
                        && server_url(&route.base).is_some_and(|url| ordinary.contains(&url)) =>
                {
                    advertised_routes(listing)
                        .iter()
                        .any(|base| same_route(base, &route.base))
                }
                Some(listing) => registered_numeric_routes(listing, server, &current)
                    .iter()
                    .any(|candidate| candidate.matches(route)),
                None => {
                    route.alias.is_none()
                        && server_url(&route.base).is_some_and(|url| ordinary.contains(&url))
                }
            };
            if !allowed {
                return Err(playback_route_error());
            }
        }
        Ok(PlaybackRoute {
            base: route.base.clone(),
            keep_hls: false,
            use_hls: false,
            _registration: lock,
        })
    }

    async fn playback_handoff(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        route: &RouteCandidate,
    ) -> crate::error::Result<PlaybackRoute> {
        let Some(member) = member else {
            return self.playback_registration(server, None, route, None);
        };
        let url = server_url(&route.base).ok_or_else(playback_route_error)?;
        let original = ambiguous_numeric_routes(server).contains(&url);
        if !original
            && let Ok(verified) = self.playback_registration(server, Some(member), route, None)
        {
            return Ok(verified);
        }
        let (current, lock) = self.playback_server(server, Some(member))?;
        drop(lock);
        if !original && !ambiguous_numeric_routes(&current).contains(&url) {
            return Err(playback_route_error());
        }
        let listing = self
            .current_resource(server, member)
            .await
            .ok_or_else(playback_route_error)?;
        if !original {
            // The refresh introduced the alias after the first metadata read.
            // Verify eligibility before making the first numeric identity probe.
            drop(self.playback_registration(server, Some(member), route, Some(&listing))?);
            if !self.probe_identity(&route.base, &server.machine_id).await {
                return Err(playback_route_error());
            }
        }
        self.playback_registration(server, Some(member), route, Some(&listing))
    }

    fn alternate_registration(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        route: &RouteCandidate,
        listing: Option<&Value>,
    ) -> crate::error::Result<PlaybackRoute> {
        let url = server_url(&route.base).ok_or_else(playback_route_error)?;
        if member.is_some() && url.scheme() == "http" {
            let listing = listing.ok_or_else(playback_route_error)?;
            return self.playback_registration(server, member, route, Some(listing));
        }
        self.playback_registration(server, member, route, None)
    }

    // A follow-up request must stay on the mount that supplied its path.
    // In particular a queued download cannot borrow the metadata request's
    // permission after waiting for a worker slot.
    pub(crate) async fn recheck_mount(
        &self,
        server: &ServerConnection,
    ) -> crate::error::Result<PlaybackRoute> {
        let member = self.route_member(server)?;
        let route = RouteCandidate::saved(server.base_url.clone());
        if let Some(member) = member.as_deref() {
            let checked = self.alternate_handoff(server, Some(member), &route).await?;
            drop(checked);
            if !self.probe_identity(&route.base, &server.machine_id).await {
                return Err(playback_route_error());
            }
        }
        self.alternate_handoff(server, member.as_deref(), &route)
            .await
    }

    async fn alternate_handoff(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        route: &RouteCandidate,
    ) -> crate::error::Result<PlaybackRoute> {
        let listing = if let Some(member) = member
            && server_url(&route.base).is_some_and(|url| url.scheme() == "http")
        {
            if !self.route_link_current(server, Some(member)) {
                return Err(playback_route_error());
            }
            self.current_resource(server, member).await
        } else {
            None
        };
        self.alternate_registration(server, member, route, listing.as_ref())
    }

    // Serving a file does not establish support for transcoding. Recheck
    // the original HTTP transcoder independently, then authorize both URLs
    // from one final listing under the same registration lock.
    async fn file_handoff(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        route: &RouteCandidate,
        metadata_base: &str,
        deadline: Instant,
    ) -> crate::error::Result<PlaybackRoute> {
        let original = RouteCandidate::saved(metadata_base.to_owned());
        let http = |base: &str| server_url(base).is_some_and(|url| url.scheme() == "http");
        let check_hls = member.is_some() && http(metadata_base);
        // An HTTP file needs its own final listing even if the old
        // transcoder stalls. Reserve at least half the remaining budget.
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        let probe_budget = if http(&route.base) {
            (remaining / 2).min(PROBE_TIMEOUT)
        } else {
            PROBE_TIMEOUT
        };
        let confirm = async {
            let eligible = !check_hls
                || (probe_budget >= Duration::from_millis(250)
                    && tokio::time::timeout(probe_budget, async {
                        self.alternate_handoff(server, member, &original)
                            .await
                            .is_ok()
                            && self.probe_identity(metadata_base, &server.machine_id).await
                    })
                    .await
                    .unwrap_or(false));
            let listing = if let Some(member) = member
                && (http(&route.base) || (check_hls && eligible))
                && self.route_link_current(server, Some(member))
            {
                self.current_resource(server, member).await
            } else {
                None
            };
            (eligible, listing)
        };
        // Optional HTTP transcoder checks must leave time for the final
        // HTTPS registration check, even when the last account read stalls.
        // An HTTP file always needs the final listing itself.
        let (eligible, listing) = if check_hls && !http(&route.base) {
            let until = (deadline - Duration::from_millis(250)).min(Instant::now() + PROBE_TIMEOUT);
            tokio::time::timeout_at(until, confirm)
                .await
                .unwrap_or_default()
        } else {
            confirm.await
        };
        let mut file = self.alternate_registration(server, member, route, listing.as_ref())?;
        file.keep_hls = eligible
            && self
                .alternate_registration(server, member, &original, listing.as_ref())
                .is_ok();
        Ok(file)
    }

    async fn serves_part(&self, url: &str, server: &ServerConnection, lock: PlaybackRoute) -> bool {
        if !url.starts_with("http://") {
            drop(lock);
        }
        let mut headers = self.base_headers(Some(&server.access_token));
        headers.insert(header::ACCEPT, header::HeaderValue::from_static("*/*"));
        let Ok(mut response) = self
            .http
            .get(url)
            .headers(headers)
            .header(header::RANGE, "bytes=0-0")
            .timeout(PROBE_TIMEOUT)
            .send()
            .await
        else {
            return false;
        };
        match response.status() {
            StatusCode::OK => {}
            StatusCode::PARTIAL_CONTENT => {
                let mut ranges = response.headers().get_all(header::CONTENT_RANGE).iter();
                if !ranges
                    .next()
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(starts_at_zero)
                    || ranges.next().is_some()
                {
                    return false;
                }
            }
            _ => return false,
        }
        // A proxy can answer a file request with a successful login or error page.
        if let Some(kind) = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            && matches!(
                kind.trim().to_ascii_lowercase().as_str(),
                "text/html" | "application/json" | "application/xml" | "text/xml"
            )
        {
            return false;
        }
        // Some servers ignore Range. Drop the response after the first chunk
        // instead of reading the entire movie or accepting a bodyless success.
        response
            .chunk()
            .await
            .is_ok_and(|chunk| chunk.is_some_and(|bytes| !bytes.is_empty()))
    }

    async fn current_resource(&self, server: &ServerConnection, member: &str) -> Option<Value> {
        let resources = self.account_resources(member).await.ok()?;
        let mut matches = resources
            .as_array()?
            .iter()
            .filter(|r| r["clientIdentifier"].as_str() == Some(&server.machine_id));
        let resource = matches.next()?;
        (matches.next().is_none()
            && resource["accessToken"].as_str().unwrap_or(member) == server.access_token
            && permits_http(resource, server))
        .then(|| resource.clone())
    }

    pub(crate) fn requires_numeric_confirmation(
        &self,
        server: &ServerConnection,
        route: &str,
    ) -> bool {
        !matches!(self.route_member(server), Ok(None))
            && server_url(route).is_some_and(|url| ambiguous_numeric_routes(server).contains(&url))
    }

    /// A separately advertised numeric route can still be the only working
    /// metadata path. Resolve legacy ambiguity without persisting the result.
    async fn confirmed_numeric_base(
        &self,
        server: &ServerConnection,
        member: &str,
        base_only: bool,
    ) -> Option<PlaybackRoute> {
        let mut stored = saved_numeric_routes(server);
        let base = server_url(&server.base_url);
        stored.retain(|route| (Some(route) == base.as_ref()) == base_only);
        if stored.is_empty() {
            return None;
        }
        let resource = self.current_resource(server, member).await?;
        // Intersect the complete listing before batching identity probes.
        let routes = advertised_numeric_routes(&resource, &stored);
        let base = self.probe_urls(&routes, &server.machine_id).await?;
        // Identity can complete after another engine has replaced the
        // address list. Pin this exact registration through dispatch.
        self.playback_registration(
            server,
            Some(member),
            &RouteCandidate::saved(base),
            Some(&resource),
        )
        .ok()
    }

    pub(super) async fn metadata_route(&self, server: &ServerConnection) -> Option<PlaybackRoute> {
        let member = self.route_member(server).ok()?;
        if let Some(route) = self
            .registered_metadata_route(server, member.as_deref())
            .await
        {
            return Some(route);
        }
        // A refresh may have retired the winner of the identity probes.
        // Retry once with the replacement addresses and the captured member.
        let member = member.as_deref()?;
        let (current, lock) = self.playback_server(server, Some(member)).ok()?;
        drop(lock);
        if registered_urls(&current) == registered_urls(server) {
            return None;
        }
        // An address that lost its companion alias cannot become an
        // ordinary HTTP candidate during this request. Skip it on retry.
        let before = ambiguous_numeric_routes(server);
        let after = ambiguous_numeric_routes(&current);
        let mut current = current;
        let eligible = |base: &str| {
            server_url(base).is_some_and(|url| !before.contains(&url) || after.contains(&url))
        };
        current.alternate_urls.retain(|url| eligible(url));
        if !eligible(&current.base_url) {
            current.base_url.clear();
        }
        self.registered_metadata_route(&current, Some(member)).await
    }

    async fn registered_metadata_route(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
    ) -> Option<PlaybackRoute> {
        let scope = if let Some(member) = member {
            if let Some(route) = self.confirmed_numeric_base(server, member, true).await {
                return Some(route);
            }
            super::RouteScope::LinkedMetadata
        } else {
            super::RouteScope::Manual
        };
        if let Some(base) = self.cached_route(server, scope).await
            && let Ok(route) =
                self.playback_registration(server, member, &RouteCandidate::saved(base), None)
        {
            return Some(route);
        }
        self.confirmed_numeric_base(server, member?, false).await
    }

    async fn numeric_playback_routes(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
    ) -> Vec<RouteCandidate> {
        let Some(member) = member else { return vec![] };
        let Some(resource) = self.current_resource(server, member).await else {
            return vec![];
        };
        numeric_fallbacks(&resource, server)
    }

    pub(crate) fn route_link_current(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
    ) -> bool {
        self.route_member(server)
            .is_ok_and(|current| current.as_deref() == member)
    }

    async fn probe_playback_routes(
        &self,
        server: &ServerConnection,
        file: Option<FileProbe<'_>>,
        routes: Vec<RouteCandidate>,
        member: Option<&str>,
        metadata_base: &str,
    ) -> Option<PlaybackRoute> {
        // Only identity requests are speculative. Try each authenticated
        // part in preference order, with all HTTPS candidates before HTTP.
        let probes = stream::iter(routes)
            .map(|route| async move {
                self.probe_identity(&route.base, &server.machine_id)
                    .await
                    .then_some(route)
            })
            .buffered(MAX_ROUTES);
        // A stalled file read must not stop polling the other identity
        // responses until their HTTP timeouts expire. Keep both futures
        // scoped to this request so the winner cancels outstanding probes.
        let (send, mut ready) = tokio::sync::mpsc::channel(MAX_ROUTES);
        let identities = async move {
            futures_util::pin_mut!(probes);
            while let Some(result) = probes.next().await {
                if let Some(route) = result
                    && send.send(route).await.is_err()
                {
                    break;
                }
            }
        };
        let files = async {
            while let Some(route) = ready.recv().await {
                let Ok(verified) = self.alternate_handoff(server, member, &route).await else {
                    continue;
                };
                // Transcoding never reads the direct file.
                let Some(file) = file else {
                    return Some(verified);
                };
                let Ok(url) = version_part_url(&route.base, file.version, &server.access_token)
                else {
                    continue;
                };
                if !self.serves_part(&url, server, verified).await {
                    continue;
                }
                let handoff = self
                    .file_handoff(server, member, &route, metadata_base, file.deadline)
                    .await;
                if let Ok(verified) = handoff {
                    return Some(verified);
                }
            }
            None
        };
        tokio::pin!(files);
        tokio::select! {
            result = &mut files => result,
            () = identities => files.await,
        }
    }

    async fn saved_playback_alternate(
        &self,
        server: &ServerConnection,
        base: &str,
        member: Option<&str>,
        file: Option<FileProbe<'_>>,
    ) -> Option<PlaybackRoute> {
        // A refresh during Up Next or the original file probe may have
        // replaced every address without changing either credential.
        let (current, lock) = self.playback_server(server, member).ok()?;
        drop(lock);
        let server = &current;
        // Direct play handles ambiguous numeric candidates separately, after
        // all saved routes. HLS only considers explicitly saved addresses.
        let mut routes = connection_routes(server, file.is_some() && member.is_some());
        routes.retain(|route| !same_route(route, base));
        // Finish the HTTPS candidates before even probing HTTP alternatives.
        let (https, mut http): (Vec<_>, Vec<_>) = routes
            .into_iter()
            .map(RouteCandidate::saved)
            .partition(|route| server_url(&route.base).is_some_and(|url| url.scheme() == "https"));
        if let Some(route) = self
            .probe_playback_routes(server, file, https, member, base)
            .await
        {
            return Some(route);
        }
        if http.is_empty() || !self.route_link_current(server, member) {
            return None;
        }
        // Avoid probing addresses already withdrawn. This initial listing
        // does not authorize requests after an identity probe completes.
        if let Some(member) = member {
            let listing = self.current_resource(server, member).await?;
            let advertised = advertised_routes(&listing);
            http.retain(|route| advertised.iter().any(|url| same_route(url, &route.base)));
        }
        self.probe_playback_routes(server, file, http, member, base)
            .await
    }

    /// The base must be the route that just served the refreshed edition.
    pub(crate) async fn session_part_route(
        &self,
        server: &ServerConnection,
        part: &PlexPlaybackPart,
        member: Option<&str>,
    ) -> crate::error::Result<PlaybackRoute> {
        // Never contact a destination based on the captured URL alone.
        let old = &part.route;
        let matches = |base: &String| server_url(base).as_ref() == Some(old);
        if !matches(&server.base_url) {
            let candidate = if member.is_some() && ambiguous_numeric_routes(server).contains(old) {
                self.numeric_playback_routes(server, member)
                    .await
                    .into_iter()
                    .find(|route| matches(&route.base))
            } else {
                saved_routes(server, member.is_some())
                    .into_iter()
                    .find(matches)
                    .map(RouteCandidate::saved)
            };
            // A local refresh can remove just this address during the probe
            // without changing either credential. Recheck before binding.
            if let Some(route) = candidate
                && self.probe_identity(&route.base, &server.machine_id).await
                && let Ok(verified) = self.alternate_handoff(server, member, &route).await
            {
                return Ok(verified);
            }
        }
        // The metadata endpoint must still be eligible too.
        self.playback_handoff(
            server,
            member,
            &RouteCandidate::saved(server.base_url.clone()),
        )
        .await
    }

    pub(crate) async fn transcode_route(
        &self,
        server: &ServerConnection,
        member: Option<&str>,
        base: &str,
    ) -> crate::error::Result<PlaybackRoute> {
        let original = RouteCandidate::saved(base.to_owned());
        if let Ok(route) = self.playback_handoff(server, member, &original).await {
            return Ok(route);
        }
        tokio::time::timeout(
            Duration::from_secs(12),
            self.saved_playback_alternate(server, base, member, None),
        )
        .await
        .ok()
        .flatten()
        .ok_or_else(playback_route_error)
    }

    // A new transfer may change mounts. Resuming a partial file must use
    // the original source fingerprint and never enters this path.
    pub(crate) async fn select_download_mount(
        &self,
        server: &mut ServerConnection,
    ) -> crate::error::Result<()> {
        if !server.plex_linked
            || !server_url(&server.base_url).is_some_and(|url| url.scheme() == "http")
        {
            return Ok(());
        }
        let member = self
            .route_member(server)?
            .ok_or_else(playback_route_error)?;
        let original = RouteCandidate::saved(server.base_url.clone());
        if self
            .alternate_handoff(server, Some(&member), &original)
            .await
            .is_ok()
        {
            return Ok(());
        }
        let (current, lock) = self.playback_server(server, Some(&member))?;
        drop(lock);
        let routes = connection_routes(&current, true)
            .into_iter()
            .filter(|base| server_url(base).is_some_and(|url| url.scheme() == "https"))
            .map(RouteCandidate::saved)
            .collect();
        let deadline = Instant::now() + Duration::from_secs(12);
        // A full GET does not require byte-range support. Verify only
        // identity and registration here, then recheck at worker dispatch.
        let selected = tokio::time::timeout_at(
            deadline,
            self.probe_playback_routes(&current, None, routes, Some(&member), &server.base_url),
        )
        .await
        .ok()
        .flatten()
        .ok_or_else(playback_route_error)?;
        server.base_url = selected.base;
        Ok(())
    }

    pub(crate) async fn resolve_direct_play_route(
        &self,
        server: &ServerConnection,
        metadata_base: &str,
        version: &MediaVersion,
        session: &PlaybackSessionInfo,
        member: Option<&str>,
    ) -> crate::error::Result<PlaybackRoute> {
        let captured = server;
        let base = metadata_base;
        let original = RouteCandidate::saved(base.to_owned());
        let numeric = member.is_some() && !ambiguous_numeric_routes(server).is_empty();
        let (current, lock) = self.playback_server(server, member)?;
        drop(lock);
        let single_route = !numeric
            && (member.is_none() || ambiguous_numeric_routes(&current).is_empty())
            && connection_routes(&current, member.is_some())
                .iter()
                .all(|route| same_route(route, base));
        if single_route
            && let Ok(verified) = self.playback_registration(server, member, &original, None)
        {
            return Ok(verified);
        }
        // Up Next may have added a companion alias to the original address.
        // Keep the stricter classification through both file handoffs.
        let server = if member.is_some()
            && server_url(base).is_some_and(|url| ambiguous_numeric_routes(&current).contains(&url))
        {
            &current
        } else {
            server
        };
        let numeric_base = member.is_some()
            && server_url(base).is_some_and(|url| ambiguous_numeric_routes(server).contains(&url));
        let listing = match member {
            Some(member) if numeric_base => self.current_resource(server, member).await,
            _ => None,
        };
        let allowed = !numeric_base
            || (listing.as_ref().is_some_and(|resource| {
                advertised_numeric_routes(resource, &saved_numeric_routes(server))
                    .iter()
                    .any(|url| same_route(url, base))
            }) && self.probe_identity(base, &server.machine_id).await);
        let mut probed = false;
        if !single_route
            && allowed
            && let Ok(verified) = self.playback_handoff(server, member, &original).await
            && {
                probed = true;
                self.serves_part(&session.stream_url, server, verified)
                    .await
            }
            && let Ok(verified) = self.playback_handoff(server, member, &original).await
        {
            return Ok(verified);
        }
        let deadline = Instant::now() + Duration::from_secs(12);
        let linked_http =
            member.is_some() && server_url(base).is_some_and(|url| url.scheme() == "http");
        let file = Some(FileProbe { version, deadline });
        let recovery = async {
            if let Some(route) = self
                .saved_playback_alternate(server, base, member, file)
                .await
            {
                return Some(route);
            }
            // Up Next and earlier file probes can outlive a registration
            // refresh. Capture new aliases here and pin them through handoff.
            let (current, lock) = self.playback_server(server, member).ok()?;
            drop(lock);
            if ambiguous_numeric_routes(&current).is_empty() && !numeric_base {
                return None;
            }
            let resource = self.current_resource(&current, member?).await?;
            let mut fallback = recovery_fallbacks(&resource, captured, &current);
            fallback.retain(|route| {
                !same_route(&route.base, base) || (!probed && route.matches(&original))
            });
            self.probe_playback_routes(&current, file, fallback, member, base)
                .await
        };
        tokio::pin!(recovery);
        if !linked_http || (numeric_base && !allowed) {
            if let Ok(Some(route)) = tokio::time::timeout_at(deadline, recovery).await {
                return Ok(route);
            }
            if numeric_base {
                return Err(playback_route_error());
            }
            return self.playback_registration(server, member, &original, None);
        }

        // Direct files have priority through the shared deadline. Prepare
        // fallback authorization concurrently near the end, but never let
        // that result cancel a pending file. Recheck registration at handoff.
        let (finished, wait) = tokio::sync::oneshot::channel::<()>();
        let authorize = async {
            if numeric_base {
                drop(
                    self.alternate_handoff(server, member, &original)
                        .await
                        .ok()?,
                );
                if !self.probe_identity(base, &server.machine_id).await {
                    return None;
                }
            }
            // Delay the final account check until files are exhausted or
            // only the last second of the shared budget remains.
            let _ = tokio::time::timeout_at(deadline - Duration::from_secs(1), wait).await;
            self.current_resource(server, member?).await
        };
        let listing = match tokio::time::timeout_at(deadline - PROBE_TIMEOUT, &mut recovery).await {
            Ok(Some(route)) => return Ok(route),
            Ok(None) => {
                drop(finished);
                tokio::time::timeout(PROBE_TIMEOUT, authorize)
                    .await
                    .ok()
                    .flatten()
            }
            Err(_) => {
                let fallback = tokio::time::timeout_at(deadline, authorize);
                tokio::pin!(fallback);
                tokio::select! {
                    biased;
                    result = &mut recovery => match result {
                        Some(route) => return Ok(route),
                        None => { drop(finished); fallback.await.ok().flatten() },
                    },
                    listing = &mut fallback => {
                        if let Ok(Some(route)) = tokio::time::timeout_at(deadline, recovery).await {
                            return Ok(route);
                        }
                        listing.ok().flatten()
                    }
                }
            }
        };
        let mut route = self.alternate_registration(server, member, &original, listing.as_ref())?;
        route.use_hls = true;
        Ok(route)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(base: &str, alternates: Vec<String>) -> ServerConnection {
        serde_json::from_value(json!({
            "id":"s","server_type":"Plex","machine_id":"m","name":"Server",
            "profile_id":"p","is_online":true,"is_owned":false,"access_token":"fixture",
            "base_url":base,"alternate_urls":alternates
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn discovery_and_reconnect_reach_public_route_after_four_unavailable_local_routes() {
        use tokio::net::TcpListener;
        let public = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let working = format!("http://{}", public.local_addr().unwrap());
        let client = PlexClient::new("test".into());
        let mut connections: Vec<_> = (1..=4)
            .map(|id| {
                json!({
                    "uri":format!("https://10-20-30-{id}.certificate.plex.direct:32400"),
                    "local":true,"relay":false,"address":format!("10.20.30.{id}"),"port":32400
                })
            })
            .collect();
        connections.push(json!({"uri":working,"local":false,"relay":false}));
        let resource = json!({"httpsRequired":false,"connections":connections});
        let routes = advertised_routes(&resource);
        assert_eq!(routes.len(), 5);
        let server = fixture(&routes[0], routes[1..].to_vec());
        for mut urls in [routes, connection_routes(&server, false)] {
            assert_eq!(urls.last(), Some(&working));
            // Exercise the real probes without contacting any LAN or DNS host.
            for url in &mut urls[..4] {
                *url = "http://127.0.0.1:0".into();
            }
            let (selected, ()) = tokio::join!(
                client.probe_urls(&urls, "m"),
                super::super::serve_test_identity(&public, "m")
            );
            assert_eq!(selected.as_ref(), Some(&working));
        }
    }

    #[test]
    fn partial_response_must_describe_the_start_of_the_file() {
        for range in ["bytes 0-0/1234", "bytes 0-99/*", "BYTES 0-2/3"] {
            assert!(starts_at_zero(range), "{range}");
        }
        for range in [
            "",
            "bytes 1-1/1234",
            "bytes 0-0/0",
            "bytes */0",
            "bytes 0-3/3",
            "bytes 0-2/",
            "other 0-0/1",
            "bytes 0-0/1, 1-1/2",
        ] {
            assert!(!starts_at_zero(range), "{range}");
        }
    }

    #[test]
    fn file_routes_retain_every_https_candidate_before_http() {
        let local =
            (1..=16).map(|id| format!("https://10-20-30-{id}.certificate.plex.direct:32400"));
        let public = "https://remote.example";
        let last = "http://192.168.1.10:32400";
        let server = fixture(last, local.chain([public.into()]).collect());
        let routes = connection_routes(&server, false);
        assert_eq!(routes.len(), 18);
        assert_eq!(routes.last().unwrap(), last);
        assert!(routes.iter().any(|url| url == public));
        assert!(routes.iter().any(|url| url == last));
    }

    #[test]
    fn discovery_keeps_only_advertised_urls_and_prefers_https() {
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let public = "https://public.example";
        let relay = "https://relay.example";
        let mut resource = json!({"httpsRequired":false, "connections":[
            {"uri":relay, "relay":true},
            {"uri":public},
            {"uri":local, "local":true, "relay":false, "address":"10.20.30.40", "port":32400}
        ]});
        let numeric = "http://10.20.30.40:32400";
        assert_eq!(advertised_routes(&resource), [local, public, relay]);
        resource["connections"].as_array_mut().unwrap().push(json!({
            "uri":numeric, "local":true, "relay":false
        }));
        assert_eq!(
            advertised_routes(&resource),
            [local, public, relay, numeric]
        );
    }

    #[tokio::test]
    async fn discovery_keeps_a_verified_route_when_the_preferred_probe_stalls() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let urls = ["http://slow.invalid".into(), "http://ready.invalid".into()];
        let provider = async {
            let mut stalled = Vec::new();
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                if request.starts_with("GET http://slow.invalid/identity ") {
                    stalled.push(socket);
                    continue;
                }
                let body = r#"{"MediaContainer":{"machineIdentifier":"m"}}"#;
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        tokio::select! {
            _ = provider => unreachable!(),
            winner = client.probe_ordered(&urls,"m",vec![0,1], Duration::from_secs(1)) => assert_eq!(winner, urls.last().cloned()),
        }
    }

    #[tokio::test]
    async fn discovery_reuses_slots_for_later_lan_addresses() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let mut urls: Vec<_> = (0..8)
            .map(|i| format!("HTTPS://server{i}.invalid"))
            .collect();
        urls.extend((1..=4).map(|i| format!("http://10.0.0.{i}")));
        let provider = async {
            let mut stalled = Vec::new();
            for _ in 0..12 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                if request.starts_with("CONNECT ") {
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                } else if request.starts_with("GET http://10.0.0.4/identity ") {
                    let body = r#"{"MediaContainer":{"machineIdentifier":"m"}}"#;
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                } else {
                    stalled.push(socket);
                }
            }
            assert_eq!(stalled.len(), 3);
        };
        let (winner, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(client.probe_discovery(&urls, "m"), provider)
        })
        .await
        .expect("later LAN addresses must start before earlier requests time out");
        assert_eq!(winner, urls.last().cloned());
    }

    #[tokio::test]
    async fn discovery_saves_all_advertisements_and_probes_local_http_within_budget() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let local = "http://10.20.30.40:32400";
        let public = "HTTPS://public.invalid";
        let mut connections: Vec<_> = (0..12).map(|id| json!({
            "uri":format!("https://10-20-30-{id}.certificate.plex.direct:32400"), "local":true
        })).collect();
        connections.push(json!({"uri":public,"local":false}));
        connections.push(json!({"uri":local,"local":true,"relay":false}));
        let body = json!([{"provides":"server","clientIdentifier":"m","httpsRequired":false,
                            "connections":connections}])
        .to_string();
        let provider = async {
            // Stall the first HTTPS probes until the reserved HTTP slot runs.
            let mut stalled = Vec::new();
            let mut saw_local = false;
            for _ in 0..=connections.len() {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                if request.starts_with("CONNECT ") {
                    if !saw_local {
                        stalled.push(socket);
                        assert!(stalled.len() < MAX_ROUTES);
                        continue;
                    }
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                    continue;
                }
                let data = if request.starts_with("GET http://account.invalid/api/v2/resources?") {
                    body.as_str()
                } else {
                    assert!(request.starts_with(&format!("GET {local}/identity ")));
                    saw_local = true;
                    for mut pending in stalled.drain(..) {
                        pending.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                    }
                    r#"{"MediaContainer":{"machineIdentifier":"m"}}"#
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).as_bytes()).await.unwrap();
            }
        };
        let (servers, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(client.discover_servers("fixture", "p"), provider)
        })
        .await
        .expect("discovery fixture timed out");
        let server = servers.unwrap().pop().unwrap();
        assert!(server.is_online);
        assert_eq!(server.base_url, local);
        assert_eq!(server.alternate_urls.len(), 13);
        assert!(server.alternate_urls.contains(&public.to_owned()));
        assert!(
            server
                .alternate_urls
                .contains(&"https://10-20-30-11.certificate.plex.direct:32400".to_owned())
        );
        let routes = connection_routes(&server, false);
        assert_eq!(routes.len(), 14);
        assert!(routes.contains(&local.to_owned()));
        assert!(routes.contains(&public.to_owned()));
    }

    #[tokio::test]
    async fn discovery_and_reconnect_try_the_second_http_address_after_a_full_batch_fails() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let working = "http://10.20.30.40:32400";
        let mut connections = vec![
            json!({"uri":"http://10.20.30.39:32400", "local":true}),
            json!({"uri":working, "local":true}),
        ];
        connections.extend(
            (0..MAX_ROUTES).map(|id| json!({"uri":format!("https://remote-{id}.invalid")})),
        );
        let resource = json!({"httpsRequired":false, "connections":connections});
        let urls = advertised_routes(&resource);
        let mut server = fixture(&urls[0], urls[1..].to_vec());
        server.id = "plex-m".into();
        for candidates in [urls, metadata_routes(&server, false)] {
            assert!(!candidates[..MAX_ROUTES].iter().any(|url| url == working));
            let provider = async {
                for _ in 0..candidates.len() {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    if request.starts_with(&format!("GET {working}/identity ")) {
                        let body = r#"{"MediaContainer":{"machineIdentifier":"m"}}"#;
                        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                        continue;
                    }
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                }
            };
            let (selected, ()) = tokio::time::timeout(Duration::from_secs(8), async {
                tokio::join!(client.probe_urls(&candidates, "m"), provider)
            })
            .await
            .expect("second batch did not reach the working address");
            assert_eq!(selected.as_deref(), Some(working));
        }
    }

    #[tokio::test]
    async fn saved_numeric_base_is_reconfirmed_before_cached_identity_only_alias() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let mut server = fixture(numeric, vec![alias.into()]);
        server.id = "plex-m".into();
        let slot = client.connections.get(format!(
            "linked:{}",
            super::super::plex_connection_key(&server)
        ));
        *slot.lock().await = Some((std::time::Instant::now(), Some(alias.into())));
        let provider = async {
            let listing = json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                    "httpsRequired":false,"connections":[{"uri":alias},{"uri":numeric}]}]);
            for (prefix, data) in [
                (
                    "GET http://account.invalid/api/v2/resources?".to_owned(),
                    listing,
                ),
                (
                    format!("GET {numeric}/identity "),
                    json!({"MediaContainer":{"machineIdentifier":"m"}}),
                ),
                (format!("GET {numeric}/library/sections"), json!({})),
            ] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with(&prefix));
                let body = data.to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let exercise = async {
            let (_, base) = client
                .get_json_with_route(&server, "/library/sections")
                .await
                .unwrap();
            assert_eq!(base, numeric);
            assert_eq!(
                slot.lock().await.as_ref().unwrap().1.as_deref(),
                Some(alias)
            );
        };
        tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(exercise, provider)
        })
        .await
        .expect("saved numeric priority fixture timed out");
    }

    fn active_session(base: &str) -> (MediaVersion, PlaybackSessionInfo) {
        let edition: MediaVersion = serde_json::from_value(json!({
            "id":"1","part_id":"2","title":"Edition","streams":[]
        }))
        .unwrap();
        let session: PlaybackSessionInfo = serde_json::from_value(json!({
            "stream_url":version_part_url(base, &edition, "previous").unwrap(),
            "version_id":"1","headers":[],"audio_streams":[],"subtitle_streams":[],
            "chapters":[],"markers":[],"resume_position_ms":0,"is_direct_play":true,"is_offline":false
        })).unwrap();
        (edition, session)
    }

    #[test]
    fn transcoded_subtitles_require_the_captured_part_or_validated_key() {
        let base = "https://provider.invalid";
        let (mut version, mut session) = active_session(base);
        session.is_direct_play = false;
        session.stream_url = format!("{base}/video/transcode.m3u8");
        let capture = |v: &MediaVersion| {
            PlexPlaybackPart::capture(base, "movie", std::slice::from_ref(v), &session)
        };
        let part = capture(&version).unwrap();
        version.part_key = Some("/new/path".into());
        assert!(!part.changed(std::slice::from_ref(&version)));
        version.part_id = "replacement".into();
        assert!(part.changed(std::slice::from_ref(&version)));
        version.part_id.clear();
        version.part_key = None;
        assert!(!part.changed(std::slice::from_ref(&version)));
        version.part_key = Some("/file?a=1".into());
        assert!(part.changed(std::slice::from_ref(&version)));
        let part = capture(&version).unwrap();
        assert!(part.matches("movie", &session, std::slice::from_ref(&version)));
        version.part_key = Some("/file?a=2".into());
        assert!(!part.matches("movie", &session, std::slice::from_ref(&version)));
        version.part_key = Some("//other.invalid/file".into());
        assert!(capture(&version).is_none());
        assert!(!part.changed(std::slice::from_ref(&version)));
    }

    #[test]
    fn captured_route_retains_the_proxy_mount_after_part_path_normalization() {
        let base = "https://media.invalid/plex";
        let (mut version, mut session) = active_session(base);
        for key in ["/../plex/parts/movie", "/parts/movie"] {
            version.part_key = Some(key.into());
            session.stream_url = version_part_url(base, &version, "fixture").unwrap();
            let part =
                PlexPlaybackPart::capture(base, "movie", std::slice::from_ref(&version), &session)
                    .unwrap();
            assert_eq!(part.route, server_url(base).unwrap());
        }
    }

    #[test]
    fn subtitle_refresh_without_part_id_requires_the_exact_validated_key() {
        let base = "https://media.invalid/plex";
        let (mut version, mut session) = active_session(base);
        version.part_id.clear();
        let capture = |version: &MediaVersion, session: &PlaybackSessionInfo| {
            PlexPlaybackPart::capture(base, "movie", std::slice::from_ref(version), session)
        };
        session.stream_url = version_part_url(base, &version, "fixture").unwrap();
        assert!(capture(&version, &session).is_none());
        version.part_key = Some("//invalid.example/file".into());
        assert!(capture(&version, &session).is_none());
        version.part_key = Some("/parts/movie?edition=one".into());
        session.stream_url = version_part_url(base, &version, "fixture").unwrap();
        let part = capture(&version, &session).unwrap();
        let matches = |v: &MediaVersion| part.matches("movie", &session, std::slice::from_ref(v));
        assert!(matches(&version));
        let mut incomplete = version.clone();
        incomplete.part_key = None;
        assert!(!part.matches("movie", &session, &[incomplete, version.clone()]));
        version.part_id = "2".into();
        assert!(part.changed(std::slice::from_ref(&version)));
        assert!(!matches(&version));
        version.part_id.clear();
        version.part_key = Some("/parts/movie?edition=two".into());
        assert!(!matches(&version));
        version.part_key = None;
        assert!(!matches(&version));
    }

    #[tokio::test]
    async fn subtitle_refresh_recognizes_the_ninth_saved_route_and_checks_only_its_identity() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let active = "http://10.20.30.40:32400";
        let mut alternates: Vec<_> = (1..=6)
            .map(|n| format!("https://10.0.0.{n}:32400"))
            .collect();
        alternates.extend(["http://10.0.0.7:32400".into(), active.into()]);
        let server = fixture("https://public.invalid", alternates);
        let batch = &connection_routes(&server, false)[..MAX_ROUTES];
        assert_eq!(batch.len(), MAX_ROUTES);
        assert!(!batch.iter().any(|url| url == active));
        let (edition, session) = active_session(active);
        let part = PlexPlaybackPart::capture(active, "42", &[edition], &session).unwrap();
        for machine in ["m", "different"] {
            let provider = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with(&format!("GET {active}/identity ")));
                assert!(!request.to_ascii_lowercase().contains("x-plex-token"));
                let body = json!({"MediaContainer":{"machineIdentifier":machine}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(client.session_part_route(&server, &part, None), provider)
            })
            .await
            .expect("saved subtitle route fixture timed out");
            let expected = if machine == "m" {
                active
            } else {
                &server.base_url
            };
            assert_eq!(result.unwrap().base, expected);
        }
    }

    #[tokio::test]
    async fn subtitle_refresh_reconfirms_advertised_numeric_part_after_https_recovers() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let mut server = fixture(alias, vec![numeric.into()]);
        server.id = "plex-m".into();
        let (edition, session) = active_session(numeric);
        let part = PlexPlaybackPart::capture(numeric, "42", &[edition], &session).unwrap();
        for case in ["available", "withdrawn", "https_only", "different_machine"] {
            let provider = async {
                let mut connections = vec![json!({"uri":alias})];
                if case != "withdrawn" {
                    connections
                        .push(json!({"uri":format!("{numeric}/"),"local":true,"relay":false}));
                }
                let listing = json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                    "httpsRequired":case == "https_only","connections":connections}]);
                let machine = if case == "different_machine" {
                    "other"
                } else {
                    "m"
                };
                for (prefix, data) in [
                    (
                        "GET http://account.invalid/api/v2/resources?",
                        listing.clone(),
                    ),
                    (
                        "GET http://10.20.30.40:32400/identity ",
                        json!({"MediaContainer":{"machineIdentifier":machine}}),
                    ),
                    ("GET http://account.invalid/api/v2/resources?", listing),
                ] {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    assert!(request.starts_with(prefix));
                    if prefix.ends_with("/identity ") {
                        assert!(!matches!(case, "withdrawn" | "https_only"));
                    }
                    let body = data.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
                std::future::pending::<()>().await;
            };
            let route = tokio::select! {
                _ = provider => unreachable!(),
                result = client.session_part_route(&server, &part, Some("member")) => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("subtitle fixture timed out"),
            };
            assert_eq!(
                route.unwrap().base.trim_end_matches('/'),
                if case == "available" { numeric } else { alias }
            );
        }
    }

    #[tokio::test]
    async fn generated_subtitle_route_requires_a_fresh_matching_identity() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let mut alternates: Vec<_> = (1..=8)
            .map(|n| format!("https://10-0-0-{n}.certificate.plex.direct:32400"))
            .collect();
        alternates.push(local.into());
        let server = fixture("https://public.invalid", alternates);
        assert!(
            !connection_routes(&server, false)[..MAX_ROUTES]
                .iter()
                .any(|url| url == local)
        );
        let (edition, session) = active_session(numeric);
        let part = PlexPlaybackPart::capture(numeric, "42", &[edition], &session).unwrap();
        for machine in ["m", "different"] {
            let provider = async {
                let mut connections: Vec<_> = (1..=8)
                    .map(|n| {
                        json!({
                            "uri":server.alternate_urls[n-1], "local":true,"relay":false,
                            "address":format!("10.0.0.{n}"),"port":32400
                        })
                    })
                    .collect();
                connections.push(json!({"uri":local,"local":true,"relay":false,
                    "address":"10.20.30.40","port":32400}));
                let listing = json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                    "httpsRequired":false,"connections":connections}]);
                let identity = json!({"MediaContainer":{"machineIdentifier":machine}});
                let mut responses = vec![
                    (
                        "GET http://account.invalid/api/v2/resources?",
                        listing.clone(),
                    ),
                    ("GET http://10.20.30.40:32400/identity ", identity),
                ];
                if machine == "m" {
                    responses.push(("GET http://account.invalid/api/v2/resources?", listing));
                }
                for (prefix, data) in responses {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    assert!(request.starts_with(prefix));
                    if prefix.ends_with("/identity ") {
                        assert!(!request.to_ascii_lowercase().contains("x-plex-token"));
                    }
                    let body = data.to_string();
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
                tokio::join!(
                    client.session_part_route(&server, &part, Some("member")),
                    provider
                )
            })
            .await
            .expect("subtitle refresh fixture timed out");
            let expected = if machine == "m" {
                numeric
            } else {
                &server.base_url
            };
            assert_eq!(result.unwrap().base, expected);
        }
    }

    #[test]
    fn numeric_fallback_requires_confirmed_lan_endpoint_and_http_permission() {
        let connection = json!({
            "uri":"https://10-20-30-40.certificate.plex.direct:32400",
            "local":true, "relay":false, "address":"10.20.30.40", "port":32400
        });
        let server = fixture(connection["uri"].as_str().unwrap(), vec![]);
        let allowed = json!({"provides":"server","clientIdentifier":"m","httpsRequired":false,
                            "connections":[connection]});
        let expected = [RouteCandidate {
            base: "http://10.20.30.40:32400".into(),
            alias: server_url(&server.base_url),
        }];
        assert_eq!(numeric_fallbacks(&allowed, &server), expected);
        let replaced = fixture("https://10-20-30-40.other.plex.direct:32400", vec![]);
        assert!(registered_numeric_routes(&allowed, &server, &replaced).is_empty());
        let explicit = fixture(&server.base_url, vec!["http://10.20.30.40:32400".into()]);
        assert!(registered_numeric_routes(&allowed, &explicit, &server).is_empty());
        assert!(recovery_fallbacks(&allowed, &explicit, &server).is_empty());
        assert_eq!(recovery_fallbacks(&allowed, &replaced, &server), expected);
        let mut slash = allowed.clone();
        slash["connections"][0]["uri"] = json!(format!("{}/", server.base_url));
        assert_eq!(numeric_fallbacks(&slash, &server), expected);
        let saved_slash = fixture(&format!("{}/", server.base_url), vec![]);
        assert_eq!(numeric_fallbacks(&allowed, &saved_slash), expected);
        for required in [Value::Null, json!(true)] {
            let mut changed = allowed.clone();
            changed["httpsRequired"] = required;
            assert!(numeric_fallbacks(&changed, &server).is_empty());
        }
        let mut other = allowed.clone();
        other["clientIdentifier"] = json!("other");
        assert!(numeric_fallbacks(&other, &server).is_empty());
        for (field, value) in [
            ("local", json!(false)),
            ("relay", json!(true)),
            ("relay", Value::Null),
            ("port", json!(32401)),
            ("address", json!("10.20.30.41")),
            (
                "uri",
                json!("https://10-20-30-40.certificate.plex.direct:32400/proxy"),
            ),
            (
                "uri",
                json!("https://10-20-30-40.certificate.example:32400"),
            ),
        ] {
            let mut changed = connection.clone();
            changed[field] = value;
            let mut resource = allowed.clone();
            resource["connections"] = json!([changed]);
            assert!(numeric_fallbacks(&resource, &server).is_empty(), "{field}");
        }
        assert!(
            plex_lan_ip(&Url::parse("https://203-0-113-20.certificate.plex.direct:8443").unwrap())
                .is_none()
        );
    }

    #[tokio::test]
    async fn direct_play_rechecks_the_link_during_numeric_recovery() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use tokio::{io::AsyncWriteExt, net::TcpListener};

        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let replacement = "https://10-20-30-40.other.plex.direct:32400";
        let mut server = fixture(alias, vec![replacement.into()]);
        server.id = "plex-scoped-m".into();
        let (edition, session) = active_session(alias);
        for change in ["listing", "identity", "part", "swap_alias", "unchanged"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let current = Arc::new(AtomicBool::new(true));
            let link = Arc::clone(&current);
            let client = PlexClient::with_fixture_proxy(&format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .with_linked_member(move |_| Ok(link.load(Ordering::SeqCst).then(|| "member".into())));
            let parts = std::cell::Cell::new(0);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let (step, body) = if request
                        .starts_with("GET http://account.invalid/api/v2/resources?")
                    {
                        let source = if change == "swap_alias" && parts.get() > 0 {
                            replacement
                        } else {
                            alias
                        };
                        ("listing", json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                        "httpsRequired":false,"connections":[{"uri":source,"local":true,"relay":false,
                            "address":"10.20.30.40","port":32400}]}]).to_string())
                    } else if request.starts_with(&format!("GET {numeric}/identity ")) {
                        (
                            "identity",
                            json!({"MediaContainer":{"machineIdentifier":"m"}}).to_string(),
                        )
                    } else {
                        assert!(
                            request.starts_with(&format!("GET {numeric}/library/parts/2/file?"))
                        );
                        parts.set(parts.get() + 1);
                        ("part", "x".to_owned())
                    };
                    if change == step {
                        current.store(false, Ordering::SeqCst);
                    }
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let route = tokio::select! {
                _ = provider => unreachable!(),
                result = client.resolve_direct_play_route(&server, alias, &edition, &session, Some("member")) => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("numeric recovery stalled at {change}"),
            };
            assert_eq!(
                current.load(Ordering::SeqCst),
                matches!(change, "unchanged" | "swap_alias")
            );
            assert_eq!(
                parts.get(),
                u32::from(matches!(change, "part" | "unchanged" | "swap_alias"))
            );
            if change == "unchanged" {
                assert_eq!(route.unwrap().base, numeric);
            } else if change == "swap_alias" {
                assert_eq!(route.unwrap().base, alias);
            } else {
                assert!(
                    route.is_err(),
                    "retired link at {change} must stop playback"
                );
            }
        }
    }

    #[test]
    fn metadata_keeps_https_ahead_of_reserved_http_across_batches() {
        let local = (1..=7).map(|id| format!("https://10.0.0.{id}"));
        let http = "http://10.0.0.8";
        let server = fixture(
            "https://public.invalid",
            local.chain([http.into()]).collect(),
        );
        let routes = metadata_routes(&server, true);
        assert_eq!(routes[0], server.base_url);
        assert!(
            routes[..MAX_ROUTES]
                .iter()
                .all(|route| route.starts_with("https://"))
        );
        assert_eq!(routes[MAX_ROUTES], http);
        let mut connections: Vec<_> = routes
            .iter()
            .map(|uri| json!({"uri":uri,"local":true}))
            .collect();
        connections[0]["local"] = json!(false);
        assert_eq!(
            advertised_routes(&json!({"connections":connections}))
                .last()
                .unwrap(),
            http
        );
    }

    #[tokio::test]
    async fn stalled_alternate_files_leave_time_to_reauthorize_original_http_transcoder() {
        slow_file_recovery(true, false).await;
    }

    #[tokio::test]
    async fn withdrawn_transcoder_leaves_the_full_budget_for_alternate_files() {
        slow_file_recovery(false, true).await;
    }

    #[tokio::test]
    async fn authorized_transcoder_does_not_cancel_late_direct_file() {
        slow_file_recovery(true, true).await;
    }

    async fn slow_file_recovery(original_available: bool, working_file: bool) {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let original = "http://metadata.invalid";
        let server = fixture(
            original,
            (1..=4).map(|i| format!("http://file{i}.invalid")).collect(),
        );
        let (edition, session) = active_session(original);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let mut stalled = Vec::new();
        let mut last_listing = 0;
        let provider = async {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                let url = request.split_whitespace().nth(1).unwrap();
                let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                    last_listing = stalled.len();
                    let connections: Vec<_> = server
                        .alternate_urls
                        .iter()
                        .chain(original_available.then_some(&server.base_url))
                        .map(|uri| json!({"uri":uri}))
                        .collect();
                    json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                        "httpsRequired":false,"connections":connections}])
                    .to_string()
                } else if url.ends_with("/identity") {
                    json!({"MediaContainer":{"machineIdentifier":"m"}}).to_string()
                } else if url.starts_with(original) {
                    socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                    continue;
                } else {
                    assert!(url.contains("/library/parts/2/file?"));
                    if !working_file || stalled.len() < 3 {
                        stalled.push(socket);
                        continue;
                    }
                    "x".to_owned()
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let route = tokio::select! {
            _ = provider => unreachable!(),
            route = client.resolve_direct_play_route(&server, original, &edition, &session, Some("member")) => route.unwrap(),
            _ = tokio::time::sleep(Duration::from_secs(13)) => panic!("recovery exceeded its deadline"),
        };
        assert_eq!(route.use_hls, !working_file);
        if !working_file {
            assert_eq!(route.base, original);
        } else {
            assert_eq!(stalled.len(), 3);
            assert!(server.alternate_urls.contains(&route.base));
            assert_eq!(route.keep_hls, original_available);
        }
        assert!(!stalled.is_empty());
        assert!(last_listing >= 3);
    }

    #[tokio::test]
    async fn slow_final_hls_listing_keeps_only_the_verified_https_file() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let original = "http://metadata.invalid";
        let alternate = "https://file.invalid";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = fixture(original, vec![alternate.into()]);
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let mut stalled = false;
        let provider = async {
            for step in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                let body = if step == 1 {
                    assert!(request.starts_with(&format!("GET {original}/identity ")));
                    json!({"MediaContainer":{"machineIdentifier":"m"}})
                } else {
                    assert!(request.starts_with("GET http://account.invalid/api/v2/resources?"));
                    if step == 2 {
                        stalled = true;
                        std::future::pending::<()>().await;
                    }
                    json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                        "httpsRequired":false,"connections":[{"uri":original},{"uri":alternate}]}])
                }
                .to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        };
        let route = RouteCandidate::saved(alternate.to_owned());
        let deadline = Instant::now() + Duration::from_secs(2);
        let file = tokio::select! {
            _ = provider => unreachable!(),
            result = tokio::time::timeout_at(deadline, client.file_handoff(
                &server, Some("member"), &route, original, deadline)) => result.unwrap().unwrap(),
        };
        assert!(stalled);
        assert_eq!(file.base, alternate);
        assert!(!file.keep_hls);
    }

    #[tokio::test]
    async fn stalled_transcoder_leaves_time_for_required_http_file_listing() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let original = "http://metadata.invalid";
        let alternate = "http://file.invalid";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = fixture(original, vec![alternate.into()]);
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let provider = async {
            let (mut stalled, _) = listener.accept().await.unwrap();
            let request = super::super::read_fixture_headers(&mut stalled).await;
            assert!(request.starts_with("GET http://account.invalid/api/v2/resources?"));
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = super::super::read_fixture_headers(&mut socket).await;
            assert!(request.starts_with("GET http://account.invalid/api/v2/resources?"));
            let body = json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                "httpsRequired":false,"connections":[{"uri":alternate}]}])
            .to_string();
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
        };
        let route = RouteCandidate::saved(alternate.to_owned());
        let deadline = Instant::now() + Duration::from_secs(2);
        let (file, ()) = tokio::time::timeout_at(deadline, async {
            tokio::join!(
                client.file_handoff(&server, Some("member"), &route, original, deadline),
                provider
            )
        })
        .await
        .expect("mandatory listing starved by the old transcoder");
        let file = file.unwrap();
        assert_eq!(file.base, alternate);
        assert!(!file.keep_hls);
    }

    #[tokio::test]
    async fn linked_http_alternates_require_current_permission_after_identity_and_file() {
        use std::cell::Cell;
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let original = "http://10.20.30.40:32400";
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let alternate = "http://lan.invalid:32400";
        let next = "http://other.invalid:32400";
        let (edition, session) = active_session(original);
        for direct in [true, false] {
            for case in [
                "available",
                "removed",
                "https_only",
                "revoke_at_identity",
                "remove_at_identity",
                "continue",
                "revoke_at_file",
            ] {
                if !direct && case == "revoke_at_file" {
                    continue;
                }
                let mut server = fixture(original, vec![alias.into(), alternate.into()]);
                if case == "continue" {
                    server.alternate_urls.push(next.into());
                }
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let client = PlexClient::with_fixture_proxy(&format!(
                    "http://{}",
                    listener.local_addr().unwrap()
                ))
                .with_linked_member(|_| Ok(Some("member".into())));
                let identity = Cell::new(false);
                let file = Cell::new(false);
                let provider = async {
                    loop {
                        let (mut socket, _) = listener.accept().await.unwrap();
                        let request = super::super::read_fixture_headers(&mut socket).await;
                        if request.starts_with("CONNECT ") {
                            socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                            continue;
                        }
                        let url = request.split_whitespace().nth(1).unwrap();
                        let body = if url.starts_with("http://account.invalid/api/v2/resources?") {
                            // The numeric metadata address was already withdrawn.
                            let mut connections = vec![json!({"uri":alias}), json!({"uri":next})];
                            if case != "removed"
                                && !(identity.get()
                                    && matches!(case, "remove_at_identity" | "continue"))
                            {
                                connections.push(json!({"uri":format!("{alternate}/")}));
                            }
                            let required = case == "https_only"
                                || (case == "revoke_at_identity" && identity.get())
                                || (case == "revoke_at_file" && file.get());
                            json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                                "httpsRequired":required,"connections":connections}]).to_string()
                        } else if url.ends_with("/identity") {
                            assert!(!request.to_ascii_lowercase().contains("x-plex-token"));
                            if url == format!("{alternate}/identity") {
                                identity.set(true);
                            } else {
                                assert_eq!(case, "continue");
                                assert_eq!(url, format!("{next}/identity"));
                            }
                            json!({"MediaContainer":{"machineIdentifier":"m"}}).to_string()
                        } else {
                            assert!(direct && identity.get() && !file.replace(true));
                            assert!(matches!(case, "available" | "continue" | "revoke_at_file"));
                            let expected = if case == "continue" { next } else { alternate };
                            assert!(url.starts_with(&format!("{expected}/library/parts/2/file?")));
                            "x".to_owned()
                        };
                        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                    }
                };
                let select = async {
                    if direct {
                        client
                            .resolve_direct_play_route(
                                &server,
                                original,
                                &edition,
                                &session,
                                Some("member"),
                            )
                            .await
                    } else {
                        client
                            .transcode_route(&server, Some("member"), original)
                            .await
                    }
                };
                let result = tokio::select! {
                    _ = provider => unreachable!(),
                    route = select => route,
                    _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("alternate selection stalled during {case}"),
                };
                assert_eq!(
                    identity.get(),
                    !matches!(case, "removed" | "https_only"),
                    "{case}"
                );
                assert_eq!(
                    file.get(),
                    direct && matches!(case, "available" | "continue" | "revoke_at_file")
                );
                match case {
                    "available" => assert_eq!(result.unwrap().base, alternate),
                    "continue" => assert_eq!(result.unwrap().base, next),
                    _ => assert!(result.is_err(), "{case}"),
                }
            }
        }
    }

    #[tokio::test]
    async fn initial_numeric_file_requires_its_own_listing_and_identity() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let alias = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let server = fixture(numeric, vec![alias.into()]);
        let (edition, session) = active_session(numeric);
        for case in [
            "available",
            "withdrawn",
            "https_only",
            "wrong_machine",
            "revoke_after_success",
            "revoke_during_recovery",
            "authorized_hls",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = PlexClient::with_fixture_proxy(&format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .with_linked_member(|_| Ok(Some("member".into())));
            let mut checked_listing = false;
            let mut checked_identity = false;
            let mut probed = false;
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let body = if request
                        .starts_with("GET http://account.invalid/api/v2/resources?")
                    {
                        checked_listing = true;
                        let mut connections = vec![json!({"uri":alias})];
                        if case != "withdrawn" {
                            connections.push(json!({"uri":numeric}));
                        }
                        json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                            "httpsRequired":case == "https_only" || (probed && case.starts_with("revoke_")),"connections":connections}])
                        .to_string()
                    } else if request.starts_with(&format!("GET {numeric}/identity ")) {
                        assert!(checked_listing && !matches!(case, "withdrawn" | "https_only"));
                        checked_identity = true;
                        let machine = if case == "wrong_machine" {
                            "other"
                        } else {
                            "m"
                        };
                        json!({"MediaContainer":{"machineIdentifier":machine}}).to_string()
                    } else {
                        assert!(checked_identity && !probed);
                        probed = true;
                        if matches!(case, "revoke_during_recovery" | "authorized_hls") {
                            socket.write_all(b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                            continue;
                        }
                        assert!(
                            request.starts_with(&format!("GET {numeric}/library/parts/2/file?"))
                        );
                        "x".to_owned()
                    };
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let result = tokio::select! {
                _ = provider => unreachable!(),
                result = client.resolve_direct_play_route(&server, numeric, &edition, &session, Some("member")) => result,
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("initial numeric probe stalled"),
            };
            assert!(checked_listing);
            assert_eq!(
                probed,
                !matches!(case, "withdrawn" | "https_only" | "wrong_machine"),
                "{case}"
            );
            assert_eq!(
                result.is_ok(),
                matches!(case, "available" | "authorized_hls"),
                "{case}"
            );
        }
    }

    #[tokio::test]
    async fn saved_numeric_part_requires_current_advertisement_permission_and_identity() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let alias = "https://10-20-30-40.certificate.plex.direct:80";
        let numeric = "http://10.20.30.40";
        let server = fixture(alias, vec![numeric.into()]);
        let (edition, session) = active_session(alias);
        for case in ["available", "withdrawn", "https_only", "wrong_machine"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = PlexClient::with_fixture_proxy(&format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .with_linked_member(|_| Ok(Some("member".into())));
            assert!(client.requires_numeric_confirmation(&server, numeric));
            assert!(client.requires_numeric_confirmation(&server, &format!("{numeric}:80/")));
            assert_eq!(metadata_routes(&server, true), [alias]);
            assert_eq!(metadata_routes(&server, false), [alias, numeric]);
            let parts = std::cell::Cell::new(0);
            let provider = async {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let request = super::super::read_fixture_headers(&mut socket).await;
                    if request.starts_with("CONNECT ") {
                        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                        continue;
                    }
                    let body = if request
                        .starts_with("GET http://account.invalid/api/v2/resources?")
                    {
                        let mut connections = vec![json!({"uri":alias,"local":true,"relay":false})];
                        if case == "withdrawn" {
                            connections[0]["address"] = json!("10.20.30.40");
                            connections[0]["port"] = json!(80);
                        } else {
                            connections.push(
                                json!({"uri":format!("{numeric}:80/"),"local":true,"relay":false}),
                            );
                        }
                        json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                            "httpsRequired":case == "https_only","connections":connections}])
                        .to_string()
                    } else if request.starts_with(&format!("GET {numeric}/identity ")) {
                        assert!(matches!(case, "available" | "wrong_machine"));
                        let machine = if case == "wrong_machine" {
                            "other"
                        } else {
                            "m"
                        };
                        json!({"MediaContainer":{"machineIdentifier":machine}}).to_string()
                    } else {
                        assert_eq!(case, "available");
                        assert!(
                            request.starts_with(&format!("GET {numeric}/library/parts/2/file?"))
                        );
                        parts.set(parts.get() + 1);
                        "x".to_owned()
                    };
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            };
            let exercise = async {
                let route = client
                    .resolve_direct_play_route(&server, alias, &edition, &session, Some("member"))
                    .await
                    .unwrap();
                assert_eq!(same_route(&route.base, numeric), case == "available");
                assert_eq!(parts.get(), u32::from(case == "available"));
                let metadata = client.resolve_working_url(&server).await;
                assert_eq!(
                    metadata
                        .as_deref()
                        .is_some_and(|url| same_route(url, numeric)),
                    case == "available"
                );
            };
            tokio::select! {
                _ = provider => unreachable!(),
                _ = exercise => {},
                _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("numeric fallback stalled at {case}"),
            }
        }
    }

    #[tokio::test]
    async fn generated_http_is_session_only_and_rechecks_policy_before_reuse() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listing = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_account_base(format!("http://{}", listing.local_addr().unwrap()));
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let mut server = fixture(local, vec![]);
        server.id = "plex-scoped-m".into();
        assert_eq!(connection_routes(&server, true), [local]);
        for required in [false, true] {
            let response = async {
                let (mut socket, _) =
                    tokio::time::timeout(Duration::from_secs(5), listing.accept())
                        .await
                        .expect("expected a fresh resource lookup")
                        .unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                assert!(request.starts_with("GET /api/v2/resources?"));
                let body =
                    json!([{"provides":"server","clientIdentifier":"m","accessToken":"fixture",
                    "httpsRequired":required,"connections":[{"uri":local,"local":true,"relay":false,
                        "address":"10.20.30.40","port":32400}]}])
                    .to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            };
            let (routes, ()) = tokio::join!(
                client.numeric_playback_routes(&server, Some("member")),
                response
            );
            if required {
                assert!(routes.is_empty());
            } else {
                assert_eq!(
                    routes,
                    [RouteCandidate {
                        base: numeric.into(),
                        alias: server_url(local)
                    }]
                );
            }
            assert_eq!(connection_routes(&server, true), [local]);
        }
    }

    #[tokio::test]
    async fn identity_only_lan_alternate_cannot_displace_working_metadata_base() {
        use tokio::{io::AsyncWriteExt, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()));
        let public = "http://remote.invalid:32400";
        let local = "http://10.20.30.40:32400";
        let server = fixture(public, vec![local.into()]);
        let provider = async {
            // Let both probes arrive before replying so the slower probe
            // cannot be cancelled while the fixture reads its request.
            let mut probes = std::collections::HashMap::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = super::super::read_fixture_headers(&mut socket).await;
                probes.insert(
                    request.split_whitespace().nth(1).unwrap().to_owned(),
                    socket,
                );
            }
            let body = r#"{"MediaContainer":{"machineIdentifier":"m"}}"#;
            for base in [local, public] {
                let mut socket = probes.remove(&format!("{base}/identity")).unwrap();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
            let (mut socket, _) = listener.accept().await.unwrap();
            let request = super::super::read_fixture_headers(&mut socket).await;
            assert!(request.starts_with(&format!("GET {public}/library/sections ")));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(
                client.get_json_with_route(&server, "/library/sections"),
                provider
            )
        })
        .await
        .expect("metadata fixture timed out");
        assert_eq!(result.unwrap().1, public);
    }

    #[test]
    fn linked_history_excludes_custom_proxies_and_unrelated_https_hosts() {
        let direct = "https://203-0-113-4.cert.plex.direct:32400";
        let server = fixture(
            "https://proxy.invalid",
            vec![
                "https://203-0-113-4.cert.plex.direct.invalid".into(),
                "https://203-0-113-4.cert.plex.direct/proxy".into(),
                "https://cert.plex.direct".into(),
                "https://extra.203-0-113-4.cert.plex.direct".into(),
                "http://203-0-113-4.cert.plex.direct".into(),
                direct.into(),
            ],
        );
        assert_eq!(linked_write_routes(&server), [direct]);
    }

    #[tokio::test]
    async fn linked_history_uses_only_the_https_cache_and_rechecks_the_current_link() {
        let http = "http://metadata.invalid:32400";
        let https = "https://10-0-0-1.cert.plex.direct:32400";
        let mut server = fixture(http, vec![https.into()]);
        server.id = "plex-scoped-m".into();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client =
            PlexClient::with_fixture_proxy(&format!("http://{}", listener.local_addr().unwrap()))
                .with_linked_member(|_| Ok(Some("member".into())));
        let key = super::super::plex_connection_key(&server);
        for (key, route) in [
            (format!("direct-write:{key}"), https),
            (format!("linked:{key}"), http),
        ] {
            let slot = client.connections.get(key);
            *slot.lock().await = Some((std::time::Instant::now(), Some(route.into())));
        }
        let cached = async {
            assert_eq!(client.verified_base(&server).await.unwrap().base, http);
            let write = client.server_write_base(&server).await.unwrap();
            assert!(write.linked);
            assert_eq!(write.base, https);
            let unlinked = client.with_linked_member(|_| {
                Err(crate::CinlumError::Network {
                    message: "retired".into(),
                })
            });
            assert!(unlinked.server_write_base(&server).await.is_err());
        };
        tokio::select! {
            _ = listener.accept() => panic!("a cache hit must not contact Plex"),
            _ = cached => {},
        }
    }

    #[test]
    fn linked_write_routes_exclude_saved_http_even_when_it_serves_metadata() {
        let http = "http://10.0.0.1:32400";
        let https = "https://10-0-0-1.cert.plex.direct:32400";
        let mut server = fixture(http, vec![https.into()]);
        server.id = "plex-scoped-m".into();
        assert_eq!(metadata_routes(&server, false), [http, https]);
        assert_eq!(linked_write_routes(&server), [https]);
        server.alternate_urls.clear();
        assert!(linked_write_routes(&server).is_empty());
    }

    #[test]
    fn metadata_keeps_saved_base_while_recovery_prefers_https_and_deduplicates() {
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let public = "https://public.example";
        let mut server: ServerConnection = serde_json::from_value(json!({
            "id":"s","server_type":"Plex","machine_id":"m","name":"Server",
            "profile_id":"p","is_online":true,"is_owned":false,"access_token":"fixture",
            "base_url":public,"alternate_urls":[numeric,local,format!("{local}/"),public]
        }))
        .unwrap();
        assert_eq!(connection_routes(&server, false), [local, public, numeric]);
        assert_eq!(metadata_routes(&server, false), [public, local, numeric]);
        assert_eq!(
            metadata_routes(&fixture(numeric, vec![local.into()]), false),
            [numeric, local]
        );
        let mut linked = fixture(numeric, vec![local.into()]);
        linked.id = "plex-m".into();
        assert_eq!(metadata_routes(&linked, true), [local]);
        server
            .alternate_urls
            .extend((0..20).map(|id| format!("https://remote-{id}.example")));
        assert_eq!(connection_routes(&server, false).len(), 23);
    }
}
