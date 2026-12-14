use crate::error::{CinlumError, Result};
use crate::models::{DeepLinkAction, ExternalIds, MediaType};
use url::Url;

pub fn parse_deep_link(raw: &str) -> Result<DeepLinkAction> {
    let url = Url::parse(raw).map_err(|e| CinlumError::InvalidInput {
        message: format!("Invalid cinlum:// URL: {}", e),
    })?;
    if url.scheme() != "cinlum" {
        return Err(CinlumError::InvalidInput {
            message: format!("Unsupported scheme: {}", url.scheme()),
        });
    }

    let host = url.host_str().unwrap_or("");
    // Count even blank options before filtering or overwriting values.
    for option in ["mode", "start"] {
        if url
            .query_pairs()
            .filter(|(key, _)| key == option)
            .nth(1)
            .is_some()
        {
            return Err(CinlumError::InvalidInput {
                message: format!("Specify {option} only once."),
            });
        }
    }
    let params: std::collections::HashMap<String, String> = url
        .query_pairs()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let profile = params.get("profile").cloned();

    match host {
        "open" => Ok(DeepLinkAction::Open { profile }),
        "" if matches!(url.path(), "" | "/") => Ok(DeepLinkAction::Open { profile }),
        "play" => {
            // Inspect the original pairs so a blank or repeated unsupported
            // type cannot disappear when the other parameters are collected.
            let mut media_type = MediaType::Movie;
            for (_, value) in url.query_pairs().filter(|(key, _)| key == "type") {
                media_type = match value.as_ref() {
                    "movie" => MediaType::Movie,
                    "show" => MediaType::Show,
                    _ => {
                        return Err(CinlumError::InvalidInput {
                            message: "Unsupported media type. Use movie or show.".into(),
                        });
                    }
                };
            }
            if let (Some(server_id), Some(item_id)) = (params.get("server"), params.get("id")) {
                Ok(DeepLinkAction::PlayItem {
                    server_id: server_id.clone(),
                    item_id: item_id.clone(),
                    profile,
                })
            } else {
                if !["tmdb", "tvdb", "imdb", "plex"]
                    .iter()
                    .any(|id| params.contains_key(*id))
                {
                    return Err(CinlumError::InvalidInput {
                        message: "Specify a server and item or an external media ID.".into(),
                    });
                }
                let mode = params
                    .get("mode")
                    .cloned()
                    .unwrap_or_else(|| "next".to_string());
                Ok(DeepLinkAction::PlayByExternalId {
                    media_type,
                    tmdb: params.get("tmdb").map(|id| ExternalIds::canonical_tmdb(id)),
                    tvdb: params.get("tvdb").cloned(),
                    imdb: params.get("imdb").cloned(),
                    plex: params.get("plex").cloned(),
                    mode,
                    profile,
                })
            }
        }
        "live" => {
            let channel =
                params
                    .get("channel")
                    .cloned()
                    .ok_or_else(|| CinlumError::InvalidInput {
                        message: "Missing channel parameter".into(),
                    })?;
            let start = params
                .get("start")
                .cloned()
                .unwrap_or_else(|| "live".to_string());
            Ok(DeepLinkAction::TuneLiveChannel {
                channel,
                server_id: params.get("server").cloned(),
                start,
                profile,
            })
        }
        other => Err(CinlumError::InvalidInput {
            message: format!("Unknown cinlum:// host '{}'", other),
        }),
    }
}

pub fn build_item_link(server_id: &str, item_id: &str, profile: Option<&str>) -> String {
    let mut url = Url::parse("cinlum://play").expect("static URL");
    url.query_pairs_mut()
        .append_pair("server", server_id)
        .append_pair("id", item_id);
    if let Some(name) = profile {
        url.query_pairs_mut().append_pair("profile", name);
    }
    url.into()
}

pub fn build_profile_link(profile_name: &str) -> String {
    format!(
        "cinlum://open?profile={}",
        crate::clients::plex::urlencoding(profile_name)
    )
}

#[test]
fn hostless_links_only_launch_without_an_action_path() {
    for link in ["cinlum://", "cinlum:///", "cinlum://open"] {
        assert!(matches!(
            parse_deep_link(link),
            Ok(DeepLinkAction::Open { .. })
        ));
    }
    for link in [
        "cinlum:///play",
        "cinlum:/play?imdb=tt1",
        "cinlum:live",
        "cinlum:///open",
    ] {
        assert!(parse_deep_link(link).is_err());
    }
}

#[test]
fn playback_options_reject_repetitions_including_blanks_and_encoded_keys() {
    for link in [
        "cinlum://play?tmdb=42&mode=next&mode=shuffle",
        "cinlum://play?server=local&id=42&mode=&m%6Fde=next",
        "cinlum://live?channel=one&start=live&start=live",
        "cinlum://live?channel=one&start=beginning&start=%20",
    ] {
        assert!(matches!(
            parse_deep_link(link),
            Err(CinlumError::InvalidInput { .. })
        ));
    }
    for (suffix, expected) in [("", "next"), ("&mode=shuffle", "shuffle")] {
        assert!(
            matches!(parse_deep_link(&format!("cinlum://play?tmdb=42{suffix}")),
            Ok(DeepLinkAction::PlayByExternalId { mode, .. }) if mode == expected)
        );
    }
    for (suffix, expected) in [("", "live"), ("&start=beginning", "beginning")] {
        assert!(
            matches!(parse_deep_link(&format!("cinlum://live?channel=one{suffix}")),
            Ok(DeepLinkAction::TuneLiveChannel { start, .. }) if start == expected)
        );
    }
}

#[test]
fn play_type_defaults_only_when_absent() {
    for (suffix, expected) in [
        ("", MediaType::Movie),
        ("&type=movie", MediaType::Movie),
        ("&type=show", MediaType::Show),
    ] {
        assert!(matches!(
            parse_deep_link(&format!("cinlum://play?tmdb=42{suffix}")),
            Ok(DeepLinkAction::PlayByExternalId { media_type, .. }) if media_type == expected
        ));
    }
    for value in ["episode", "", "%20", "unknown&type=movie"] {
        for target in ["tmdb=42", "server=local&id=42"] {
            assert!(matches!(
                parse_deep_link(&format!("cinlum://play?{target}&type={value}")),
                Err(CinlumError::InvalidInput { message }) if message.contains("movie or show")
            ));
        }
    }
}

#[test]
fn play_link_requires_and_round_trips_a_target() {
    for link in [
        "cinlum://play",
        "cinlum://play?server=x&id=%20",
        "cinlum://play?tmdb=",
    ] {
        assert!(parse_deep_link(link).is_err());
    }
    assert!(matches!(
        parse_deep_link("cinlum://play?imdb=tt123"),
        Ok(DeepLinkAction::PlayByExternalId { .. })
    ));
    assert!(matches!(
        parse_deep_link("cinlum://play?tmdb=042&imdb=tt0042"),
        Ok(DeepLinkAction::PlayByExternalId { tmdb: Some(tmdb), imdb: Some(imdb), .. })
            if tmdb == "42" && imdb == "tt0042"
    ));
    for target in ["server=&id=", "server=x&id=%20", "server=&id=y"] {
        assert!(
            matches!(parse_deep_link(&format!("cinlum://play?{target}&tmdb=123")),Ok(DeepLinkAction::PlayByExternalId{tmdb:Some(id),..}) if id=="123")
        );
    }
    for (server, item) in [("s", "1"), ("a+b&c", "x=y ?#%")] {
        assert!(
            matches!(parse_deep_link(&build_item_link(server,item,Some("A+B"))),Ok(DeepLinkAction::PlayItem{server_id,item_id,profile}) if server_id==server && item_id==item && profile.as_deref()==Some("A+B"))
        );
    }
}
