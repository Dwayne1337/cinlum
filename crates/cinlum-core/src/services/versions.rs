use crate::models::{ExternalIds, MediaItem, MediaType, MediaVersion};

pub fn resolution_rank(resolution: Option<&str>) -> u32 {
    let value = resolution.unwrap_or("").trim().to_ascii_lowercase();
    match value.as_str() {
        "4k" | "uhd" => 2160,
        "8k" => 4320,
        _ => value.trim_end_matches(['p', 'i']).parse().unwrap_or(0),
    }
}

pub fn preferred_version(versions: &[MediaVersion]) -> Option<&MediaVersion> {
    versions
        .iter()
        .enumerate()
        .max_by_key(|(index, version)| {
            (
                match resolution_rank(version.video_resolution.as_deref()) {
                    0 => version
                        .streams
                        .iter()
                        .filter(|s| s.kind == crate::StreamKind::Video)
                        .filter_map(|s| {
                            Some((
                                u32::try_from(s.height?).ok()?,
                                s.width.unwrap_or_default().max(0),
                            ))
                        })
                        .max()
                        .unwrap_or_default(),
                    label => (
                        label,
                        version
                            .streams
                            .iter()
                            .filter(|s| s.kind == crate::StreamKind::Video)
                            .filter_map(|s| s.width)
                            .max()
                            .unwrap_or_default()
                            .max(0),
                    ),
                },
                std::cmp::Reverse(*index),
            )
        })
        .map(|(_, version)| version)
}

/// External identities take precedence; title/year is a fallback for older libraries.
pub fn matches_title(
    kind: MediaType,
    ids: &ExternalIds,
    title: &str,
    year: Option<i32>,
    candidate: &MediaItem,
) -> bool {
    if kind != candidate.media_type {
        return false;
    }
    let other = &candidate.external_ids;
    let pairs = [
        (&ids.imdb, &other.imdb),
        (&ids.tmdb, &other.tmdb),
        (&ids.tvdb, &other.tvdb),
        (&ids.plex_guid, &other.plex_guid),
    ];
    let present = |v: &Option<String>| v.as_ref().is_some_and(|s| !s.is_empty());
    let matched = pairs.iter().any(|(a, b)| present(a) && a == b);
    let conflicting = pairs
        .iter()
        .any(|(a, b)| present(a) && present(b) && a != b);
    !conflicting
        && (matched
            || (title.to_lowercase() == candidate.title.to_lowercase()
                && (year.is_none() || candidate.year.is_none() || year == candidate.year)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_4k_independent_of_server_order_and_accepts_resolution_aliases() {
        let version = |id: &str, resolution: &str| {
            serde_json::from_value(serde_json::json!({
                "id": id, "part_id": id, "title": id, "video_resolution": resolution, "streams": [],
            }))
            .unwrap()
        };
        let versions = vec![
            version("hd", "1080"),
            version("uhd", "4k"),
            version("sd", "480"),
        ];
        assert_eq!(preferred_version(&versions).unwrap().id, "uhd");
        assert_eq!(resolution_rank(Some("2160p")), resolution_rank(Some("4K")));
        assert!(preferred_version(&[]).is_none());
    }

    #[test]
    fn copy_matching_supports_translations_and_rejects_conflicting_identities() {
        let candidate: MediaItem = serde_json::from_value(serde_json::json!({
            "id":"local", "server_id":"plex", "server_name":"Plex", "server_type":"Plex",
            "media_type":"Movie", "title":"X-Men: Erste Entscheidung", "year":2011,
            "duration_ms":0, "view_offset_ms":0, "is_watched":false, "is_favorite":false, "genres":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{"imdb":"tt1270798"}, "alternate_copies":[],
        })).unwrap();
        assert!(matches_title(
            MediaType::Movie,
            &candidate.external_ids,
            "X-Men: First Class",
            Some(2011),
            &candidate
        ));
        let mut another = candidate.clone();
        another.external_ids.tmdb = Some("111".into());
        let mut conflict = another.external_ids.clone();
        conflict.tmdb = Some("222".into());
        assert!(!matches_title(
            MediaType::Movie,
            &conflict,
            &another.title,
            Some(2011),
            &another
        ));
        another.title = "über".into();
        another.external_ids.imdb = None;
        another.external_ids.tmdb = None;
        assert!(matches_title(
            MediaType::Movie,
            &another.external_ids,
            "Über",
            Some(2011),
            &another
        ));
        let mut other_ids = candidate.external_ids.clone();
        other_ids.imdb = Some("different-film".into());
        assert!(!matches_title(
            MediaType::Movie,
            &other_ids,
            &candidate.title,
            Some(2011),
            &candidate
        ));
        assert!(!matches_title(
            MediaType::Show,
            &candidate.external_ids,
            &candidate.title,
            Some(2011),
            &candidate
        ));
    }
}
