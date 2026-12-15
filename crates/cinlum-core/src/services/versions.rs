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
                        .map(|s| {
                            (
                                s.height.unwrap_or_default().max(0) as u32,
                                s.width.unwrap_or_default().max(0),
                            )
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

// Legacy agent GUIDs put the namespace in the scheme. Modern Plex
// GUIDs also distinguish the media kind (plex://movie/, plex://show/, …).
fn guid_namespace(guid: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = guid.split_once("://")?;
    if scheme == "plex" {
        let (kind, _) = rest.split_once('/')?;
        Some((scheme, kind))
    } else {
        Some((scheme, ""))
    }
}

// These legacy agents append the metadata language to the same item ID.
// Ignore that qualifier for matching and conflict detection. Other parameters and
// unknown namespaces may be part of the identity.
fn guid_identity(guid: &str) -> &str {
    if let Some((id, query)) = guid.split_once('?')
        && let Some((agent, item)) = id.split_once("://")
        && matches!(
            agent,
            "com.plexapp.agents.imdb"
                | "com.plexapp.agents.themoviedb"
                | "com.plexapp.agents.thetvdb"
        )
        && !item.is_empty()
        && query.starts_with("lang=")
        && !query.contains(['&', '#'])
    {
        return id;
    }
    guid
}

pub(crate) fn legacy_imdb_id(item: &MediaItem) -> Option<&str> {
    legacy_movie_imdb(
        item.media_type,
        item.external_ids.plex_guid.as_deref().map(guid_identity),
    )
}

fn legacy_movie_imdb(kind: MediaType, guid: Option<&str>) -> Option<&str> {
    if kind != MediaType::Movie {
        return None;
    }
    let id = guid?.strip_prefix("com.plexapp.agents.imdb://")?;
    let digits = id.strip_prefix("tt")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(id)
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
    fn present(value: &Option<String>) -> Option<&str> {
        value.as_deref().filter(|s| !s.is_empty())
    }
    let guid = present(&ids.plex_guid).map(guid_identity);
    let other_guid = present(&other.plex_guid).map(guid_identity);
    let plex = guid.zip(other_guid);
    if let Some((a, b)) = plex
        && a != b
        && guid_namespace(a).is_some_and(|ns| Some(ns) == guid_namespace(b))
    {
        return false;
    }
    let pairs = [
        present(&ids.imdb).zip(present(&other.imdb)),
        present(&ids.tmdb).zip(present(&other.tmdb)),
        present(&ids.tvdb).zip(present(&other.tvdb)),
        legacy_movie_imdb(kind, guid).zip(present(&other.imdb)),
        present(&ids.imdb).zip(legacy_movie_imdb(kind, other_guid)),
    ];
    let matched = pairs.iter().any(Option::is_some) || plex.is_some_and(|(a, b)| a == b);
    let conflicting = pairs.into_iter().flatten().any(|(a, b)| a != b);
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
    fn legacy_movie_guids_match_translations_and_veto_conflicting_imdb_ids() {
        let mut candidate: MediaItem = serde_json::from_value(serde_json::json!({
            "id":"local", "server_id":"plex", "server_name":"Plex", "server_type":"Plex",
            "media_type":"Movie", "title":"Titel", "year":2011,
            "duration_ms":0, "view_offset_ms":0, "is_watched":false, "is_favorite":false, "genres":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{"plex_guid":"com.plexapp.agents.imdb://tt42?lang=de"}, "alternate_copies":[],
        })).unwrap();
        let mut ids = candidate.external_ids.clone();
        let matches = |ids: &ExternalIds, title: &str, candidate: &MediaItem| {
            matches_title(MediaType::Movie, ids, title, Some(2011), candidate)
        };
        ids.plex_guid = Some("com.plexapp.agents.imdb://tt42?lang=en".into());
        assert!(matches(&ids, "Title", &candidate));
        ids.plex_guid = Some("com.plexapp.agents.imdb://tt42?lang=en&edition=2".into());
        assert!(!matches(&ids, "Titel", &candidate));
        ids.plex_guid = None;
        assert!(matches(&ids, "Titel", &candidate));
        for reverse in [false, true] {
            for id in ["tt42", "tt99"] {
                ids.imdb = Some(id.into());
                if reverse {
                    std::mem::swap(&mut ids, &mut candidate.external_ids);
                }
                assert_eq!(matches(&ids, "Title", &candidate), id == "tt42");
                assert_eq!(matches(&ids, "Titel", &candidate), id == "tt42");
                if reverse {
                    std::mem::swap(&mut ids, &mut candidate.external_ids);
                }
            }
        }
        candidate.external_ids.tmdb = Some("11".into());
        ids.tmdb = Some("11".into());
        assert!(!matches(&ids, "Titel", &candidate));
        candidate.external_ids.plex_guid = Some("com.plexapp.agents.imdb://tt42?edition=2".into());
        ids.tmdb = None;
        ids.imdb = Some("tt42".into());
        assert!(!matches(&ids, "Title", &candidate));
    }

    #[test]
    fn legacy_agent_languages_do_not_conflict_with_shared_standard_ids() {
        let mut candidate: MediaItem = serde_json::from_value(serde_json::json!({
            "id":"local", "server_id":"plex", "server_name":"Plex", "server_type":"Plex",
            "media_type":"Movie", "title":"Titel", "year":2011,
            "duration_ms":0, "view_offset_ms":0, "is_watched":false, "is_favorite":false, "genres":[],
            "badges":{"is_hdr":false,"is_dolby_vision":false,"is_atmos":false},
            "external_ids":{"imdb":"tt1"}, "alternate_copies":[],
        })).unwrap();
        for agent in [
            "com.plexapp.agents.imdb",
            "com.plexapp.agents.themoviedb",
            "com.plexapp.agents.thetvdb",
            "unknown",
            "plex",
        ] {
            let base = format!("{agent}://movie/1");
            candidate.external_ids.plex_guid = Some(format!("{base}?lang=de"));
            let matches = |guid: String, imdb: &str| {
                let mut ids = candidate.external_ids.clone();
                ids.plex_guid = Some(guid);
                ids.imdb = Some(imdb.into());
                matches_title(MediaType::Movie, &ids, "Title", Some(2011), &candidate)
            };
            let known = agent.starts_with("com.plexapp.agents.");
            assert_eq!(matches(format!("{base}?lang=en"), "tt1"), known);
            assert_eq!(matches(base.clone(), "tt1"), known);
            assert!(!matches(format!("{base}?lang=en"), "tt2"));
            assert!(!matches(format!("{agent}://movie/2?lang=en"), "tt1"));
            assert!(!matches(format!("{base}?edition=2"), "tt1"));
        }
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
        another.external_ids.plex_guid = Some("plex://movie/123".into());
        let mut conflict = another.external_ids.clone();
        conflict.plex_guid = Some("com.plexapp.agents.imdb://tt1270798".into());
        assert!(matches_title(
            MediaType::Movie,
            &conflict,
            "X-Men: First Class",
            Some(2011),
            &another
        ));
        let mut other_plex = conflict.clone();
        other_plex.plex_guid = Some("plex://movie/456".into());
        assert!(!matches_title(
            MediaType::Movie,
            &other_plex,
            &another.title,
            Some(2011),
            &another
        ));
        conflict.tmdb = Some("222".into());
        assert!(!matches_title(
            MediaType::Movie,
            &conflict,
            &another.title,
            Some(2011),
            &another
        ));
        another.external_ids.plex_guid = None;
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
