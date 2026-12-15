use super::{PlexClient, plex_identity_matches, version_part_url};
use crate::models::{MediaVersion, PlaybackSessionInfo, ServerConnection};
use futures_util::{StreamExt, stream};
use reqwest::{StatusCode, header};
use serde_json::Value;
use std::net::Ipv4Addr;
use std::time::Duration;
use url::Url;

const MAX_ROUTES: usize = 8;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

fn server_url(route: &str) -> Option<Url> {
    let url = Url::parse(route).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn plex_lan_ip(url: &Url) -> Option<Ipv4Addr> {
    let (encoded, certificate) = url
        .host_str()?
        .strip_suffix(".plex.direct")?
        .split_once('.')?;
    if certificate.is_empty() || certificate.contains('.') {
        return None;
    }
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

pub(super) fn advertised_routes(resource: &Value) -> Vec<String> {
    let mut ranked = Vec::new();
    for connection in resource["connections"].as_array().into_iter().flatten() {
        let Some(uri) = connection["uri"].as_str() else {
            continue;
        };
        let local = connection["local"].as_bool() == Some(true);
        let relay = connection["relay"].as_bool() == Some(true);
        let rank = if relay {
            3
        } else if local {
            0
        } else {
            2
        };
        ranked.push((rank, uri.to_owned()));
        if local
            && connection["relay"].as_bool() == Some(false)
            && resource["httpsRequired"].as_bool() == Some(false)
            && let Some(numeric) = numeric_route(connection, uri)
        {
            ranked.push((1, numeric));
        }
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    let mut seen = std::collections::HashSet::new();
    ranked
        .into_iter()
        .map(|(_, url)| url)
        .filter(|url| seen.insert(url.trim_end_matches('/').to_owned()))
        .collect()
}

pub(super) fn connection_routes(server: &ServerConnection) -> Vec<String> {
    // The last working route can be a public one after reconnecting off LAN.
    // Keep the last working base in the bounded set, even if a server
    // advertises more than eight interfaces.
    let mut seen = std::collections::HashSet::new();
    let mut routes: Vec<_> = std::iter::once(&server.base_url)
        .chain(&server.alternate_urls)
        .filter(|route| seen.insert(route.trim_end_matches('/')))
        .filter_map(|route| {
            let url = server_url(route)?;
            let local = plex_lan_ip(&url).is_some()
                || match url.host() {
                    Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback(),
                    Some(url::Host::Ipv6(ip)) => ip.is_unique_local() || ip.is_loopback(),
                    _ => false,
                };
            let rank = if !local {
                2
            } else if url.scheme() == "https" {
                0
            } else {
                1
            };
            Some((rank, route.clone()))
        })
        .take(MAX_ROUTES)
        .collect();
    routes.sort_by_key(|(rank, _)| *rank);
    routes.into_iter().map(|(_, url)| url).collect()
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

    pub(super) async fn probe_urls(&self, urls: &[String], machine_id: &str) -> Option<String> {
        // Poll concurrently within the calling future, preserving preference
        // order even when a relay answers first.
        let candidates: Vec<_> = urls
            .iter()
            .filter(|url| server_url(url).is_some())
            .take(MAX_ROUTES)
            .cloned()
            .collect();
        let probes = stream::iter(candidates)
            .map(|url| async move { self.probe_identity(&url, machine_id).await.then_some(url) })
            .buffered(MAX_ROUTES);
        futures_util::pin_mut!(probes);
        while let Some(result) = probes.next().await {
            if result.is_some() {
                return result;
            }
        }
        None
    }

    async fn serves_part(&self, url: &str, token: &str) -> bool {
        let mut headers = self.base_headers(Some(token));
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
        if !matches!(
            response.status(),
            StatusCode::OK | StatusCode::PARTIAL_CONTENT
        ) {
            return false;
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

    pub(crate) async fn resolve_direct_play_route(
        &self,
        server: &ServerConnection,
        metadata_base: &str,
        version: &MediaVersion,
        session: &mut PlaybackSessionInfo,
    ) {
        let base = metadata_base.trim_end_matches('/');
        let mut routes = connection_routes(server);
        routes.retain(|route| route.trim_end_matches('/') != base);
        // The metadata route already passed the machine check. Avoid touching
        // any other server when it also serves this particular edition.
        if routes.is_empty()
            || self
                .serves_part(&session.stream_url, &server.access_token)
                .await
        {
            return;
        }

        let probes = stream::iter(routes)
            .map(|route| async move {
                if !self.probe_identity(&route, &server.machine_id).await {
                    return None;
                }
                let url = version_part_url(&route, version, &server.access_token).ok()?;
                self.serves_part(&url, &server.access_token)
                    .await
                    .then_some((route, url))
            })
            .buffered(MAX_ROUTES);
        futures_util::pin_mut!(probes);
        while let Some(result) = probes.next().await {
            let Some((route, url)) = result else { continue };
            session.stream_url = url;
            move_resources(
                session,
                base,
                route.trim_end_matches('/'),
                &server.access_token,
            );
            break;
        }
        // Inconclusive probes leave the original session and HLS fallback intact.
    }
}

fn move_resources(session: &mut PlaybackSessionInfo, base: &str, route: &str, token: &str) {
    // resource_url normalizes host names and default ports. HLS, BIF and
    // chapter URLs use the original spelling of the metadata route.
    let Ok(normalized) = Url::parse(base) else {
        return;
    };
    let canonical = normalized.as_str().trim_end_matches('/');
    let chapter_images = session
        .chapters
        .iter_mut()
        .filter_map(|c| c.thumb_url.as_mut());
    let sidecars = session
        .subtitle_streams
        .iter_mut()
        .chain(&mut session.audio_streams)
        .filter_map(|s| s.external_url.as_mut());
    for url in session
        .hls_stream_url
        .iter_mut()
        .chain(session.scrub_bif_url.iter_mut())
        .chain(chapter_images)
        .chain(sidecars)
    {
        // Leave independently signed absolute resources alone, even when
        // their host happens to be the original media server.
        let path = [base, canonical].into_iter().find_map(|prefix| {
            url.strip_prefix(prefix)
                .filter(|path| path.starts_with('/'))
        });
        if let Some(path) = path
            && Url::parse(url).is_ok_and(|parsed| {
                parsed
                    .query_pairs()
                    .any(|(key, value)| key == "X-Plex-Token" && value == token)
            })
        {
            *url = format!("{route}{path}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn discovery_prefers_local_then_numeric_then_public_and_relay() {
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let public = "https://public.example";
        let relay = "https://relay.example";
        let mut resource = json!({"httpsRequired":false, "connections":[
            {"uri":relay, "relay":true},
            {"uri":public},
            {"uri":local, "local":true, "relay":false, "address":"10.20.30.40", "port":32400}
        ]});
        let numeric = "http://10.20.30.40:32400";
        assert_eq!(
            advertised_routes(&resource),
            [local, numeric, public, relay]
        );
        resource["connections"].as_array_mut().unwrap().push(json!({
            "uri":numeric, "local":true, "relay":false
        }));
        assert_eq!(
            advertised_routes(&resource),
            [local, numeric, public, relay]
        );
    }

    #[test]
    fn numeric_fallback_requires_confirmed_lan_endpoint_and_http_permission() {
        let connection = json!({
            "uri":"https://10-20-30-40.certificate.plex.direct:32400",
            "local":true, "relay":false, "address":"10.20.30.40", "port":32400
        });
        for required in [Value::Null, json!(true)] {
            assert_eq!(
                advertised_routes(&json!({"httpsRequired":required,"connections":[connection]}))
                    .len(),
                1
            );
        }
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
            assert_eq!(
                advertised_routes(&json!({"httpsRequired":false,"connections":[changed]})).len(),
                1,
                "{field}"
            );
        }
        assert!(
            plex_lan_ip(&Url::parse("https://203-0-113-20.certificate.plex.direct:8443").unwrap())
                .is_none()
        );
    }

    #[test]
    fn reconnect_recovers_lan_priority_and_deduplicates_before_limiting() {
        let local = "https://10-20-30-40.certificate.plex.direct:32400";
        let numeric = "http://10.20.30.40:32400";
        let public = "https://public.example";
        let mut server: ServerConnection = serde_json::from_value(json!({
            "id":"s","server_type":"Plex","machine_id":"m","name":"Server",
            "profile_id":"p","is_online":true,"is_owned":false,"access_token":"fixture",
            "base_url":public,"alternate_urls":[numeric,local,format!("{local}/"),public]
        }))
        .unwrap();
        assert_eq!(connection_routes(&server), [local, numeric, public]);
        server
            .alternate_urls
            .extend((0..20).map(|id| format!("https://remote-{id}.example")));
        assert_eq!(connection_routes(&server).len(), MAX_ROUTES);
    }
}
