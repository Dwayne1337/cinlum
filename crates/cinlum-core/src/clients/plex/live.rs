use super::{PlexClient, parse_plex_item, plex_flag, plex_part_url, urlencoding};
use crate::error::{CinlumError, Result};
use crate::models::*;
use serde_json::Value;

impl PlexClient {
    // The EPG key identifies a guide entry, not a library movie. Plex's
    // DVR tune endpoint wants the device channel (e.g. 2.1).
    pub(crate) async fn tune_channel(
        &self,
        mut server: ServerConnection,
        channel: LiveTvChannel,
    ) -> Result<PreparedPlayback> {
        // The DVR list can be reordered between opening the guide and Play.
        let id = channel.dvr_key.ok_or_else(|| CinlumError::NotFound {
            message:
                "This channel cannot be played because Plex did not provide a numeric DVR key."
                    .into(),
        })?;
        // A guide display number can differ from the tuner's device channel.
        let (details, resolved) = self
            .get_json_with_server(&server, &format!("/livetv/dvrs/{id}"))
            .await?;
        let number = mapped_channel(&details["MediaContainer"], &channel.id).ok_or_else(|| {
            CinlumError::NotFound {
                message: "This channel has no enabled tuner mapping on the Plex DVR.".into(),
            }
        })?;
        // Use the same verified route for the tune request and its playlist.
        server = resolved;
        let guard = self.recheck_mount(&server).await?;
        let url = format!(
            "{}/livetv/dvrs/{id}/channels/{}/tune?waitUntilTuned=1",
            server.base_url.trim_end_matches('/'),
            urlencoding(number)
        );
        let response = self
            .write_http
            .post(url)
            .headers(self.base_headers(Some(&server.access_token)))
            .send()
            .await?;
        drop(guard);
        let tuned = super::super::http_policy::confirmed_write(response)?
            .json::<Value>()
            .await?;
        // The tune response can outlive the authorization for its POST.
        // Pin the same mount again while constructing the playlist URL.
        let _playlist = self.recheck_mount(&server).await?;
        live_playback(&server, channel, &tuned)
    }
}

fn mapped_channel<'a>(container: &'a Value, guide: &str) -> Option<&'a str> {
    if guide.is_empty() {
        return None;
    }
    let mappings = container["ChannelMapping"]
        .as_array()
        .or_else(|| container["Dvr"][0]["ChannelMapping"].as_array())?;
    mappings.iter().find_map(|row| {
        if !plex_flag(&row["enabled"])
            || (row["channelKey"].as_str() != Some(guide)
                && row["lineupIdentifier"].as_str() != Some(guide))
        {
            return None;
        }
        row["deviceIdentifier"]
            .as_str()
            .map(str::trim)
            .filter(|id| !matches!(*id, "" | "." | ".."))
    })
}

fn live_playback(
    server: &ServerConnection,
    channel: LiveTvChannel,
    tuned: &Value,
) -> Result<PreparedPlayback> {
    let container = &tuned["MediaContainer"];
    let metadata = &container["Metadata"][0];
    // Older DVR responses may supply only a playlist. An explicit pending
    // or failed tune must never launch a stale consumer playlist.
    for status in [container, metadata]
        .into_iter()
        .filter_map(|row| row.get("tuneStatus"))
    {
        if !plex_flag(status)
            && !status.as_str().is_some_and(|s| {
                ["tuned", "success", "ok"]
                    .iter()
                    .any(|ready| s.eq_ignore_ascii_case(ready))
            })
        {
            return Err(CinlumError::Protocol {
                message: "The Plex DVR did not finish tuning this channel.".into(),
            });
        }
    }
    // Use the playlist supplied for this consumer. A media UUID alone
    // doesn't identify a consumer and must not be used as a library ID.
    let stream_url = metadata["Media"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["Part"].as_array().into_iter().flatten())
        .filter_map(|part| part["key"].as_str())
        .filter(|key| {
            key.starts_with("/livetv/sessions/")
                && key.split('?').next().is_some_and(|p| p.ends_with(".m3u8"))
        })
        .find_map(|key| plex_part_url(&server.base_url, key, &server.access_token).ok())
        .ok_or_else(|| CinlumError::Protocol {
            message: "The Plex DVR did not return a playable live playlist for this channel."
                .into(),
        })?;
    let mut item = parse_plex_item(server, metadata);
    item.media_type = MediaType::Channel;
    item.id = channel.id;
    item.title = channel.name;
    item.thumb_url = channel.thumb_url;
    Ok(PreparedPlayback {
        detail: Some(MediaDetail {
            item,
            versions: vec![],
            chapters: vec![],
            markers: vec![],
            cast: vec![],
            directors: vec![],
            extras: vec![],
            related: vec![],
            children: vec![],
            tracker_scores: vec![],
        }),
        session: PlaybackSessionInfo {
            hls_stream_url: Some(stream_url.clone()),
            stream_url,
            container: Some("hls".into()),
            is_direct_play: false,
            is_offline: false,
            headers: vec![KeyValue {
                key: "X-Plex-Token".into(),
                value: server.access_token.clone(),
            }],
            version_id: "live".into(),
            audio_streams: vec![],
            subtitle_streams: vec![],
            chapters: vec![],
            markers: vec![],
            resume_position_ms: 0,
            next_item: None,
            scrub_bif_url: None,
            progress_owner: None,
        },
    })
}

#[test]
fn channel_mapping_skips_unusable_matches_before_the_first_enabled_device() {
    let rows = serde_json::json!([
        {"enabled":true, "channelKey":"guide", "deviceIdentifier":"  "},
        {"enabled":1, "lineupIdentifier":"guide"},
        {"enabled":false, "channelKey":"guide", "deviceIdentifier":"1.0"},
        {"enabled":true, "channelKey":"other", "deviceIdentifier":"1.1"},
        {"enabled":true, "channelKey":"guide", "deviceIdentifier":" . "},
        {"enabled":true, "channelKey":"guide", "deviceIdentifier":".."},
        {"enabled":"1", "lineupIdentifier":"guide", "deviceIdentifier":" 2.1 "},
        {"enabled":true, "channelKey":"guide", "deviceIdentifier":"3.1"}
    ]);
    for container in [
        serde_json::json!({"ChannelMapping":rows}),
        serde_json::json!({"Dvr":[{"ChannelMapping":rows}]}),
    ] {
        assert_eq!(mapped_channel(&container, "guide"), Some("2.1"));
        assert_eq!(mapped_channel(&container, "other"), Some("1.1"));
        assert_eq!(mapped_channel(&container, ""), None);
        assert_eq!(mapped_channel(&container, "missing"), None);
    }
}
