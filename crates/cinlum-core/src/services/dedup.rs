use crate::models::{Hub, MediaItem, MediaType, ServerCopyRef};
use std::collections::{HashMap, HashSet};

fn normalized(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn is_series_guid(item: &MediaItem) -> bool {
    item.media_type == MediaType::Episode
        && item
            .external_ids
            .plex_guid
            .as_deref()
            .is_some_and(|id| !id.is_empty() && !id.starts_with("plex://episode/"))
}

fn album_id(item: &MediaItem) -> Option<&str> {
    item.external_ids
        .plex_guid
        .as_deref()?
        .strip_prefix("plex://album/")
        .filter(|id| !id.trim().is_empty())
}

// Keep series evidence separate from episode evidence, including when a
// third copy bridges a group with both kinds of GUID.
fn identities(item: &MediaItem) -> [Option<&str>; 5] {
    let ids = &item.external_ids;
    let [imdb, tmdb, tvdb, plex] = [&ids.imdb, &ids.tmdb, &ids.tvdb, &ids.plex_guid]
        .map(|id| id.as_deref().filter(|s| !s.is_empty()));
    if item.media_type == MediaType::Album {
        [imdb, tmdb, tvdb, album_id(item), None]
    } else if is_series_guid(item) {
        let series =
            plex.filter(|_| item.parent_index_number.is_some() && item.index_number.is_some());
        [imdb, tmdb, tvdb, None, series]
    } else {
        [imdb, tmdb, tvdb, plex, None]
    }
}

fn keys(item: &MediaItem) -> (Vec<String>, Option<String>) {
    if item.media_type == MediaType::Album {
        let keys = album_id(item)
            .map(|id| format!("Album:plex:{id}"))
            .into_iter()
            .collect();
        // Plex supplies the album artist as its parent. Jellyfin's parent
        // title can be the album itself and cannot establish the artist.
        let fallback = item.year.filter(|year| *year > 0).and_then(|year| {
            let artist = normalized(item.parent_title.as_deref()?);
            let title = normalized(&item.title);
            (item.server_type == crate::models::ServerType::Plex
                && !artist.is_empty()
                && !title.is_empty())
            .then(|| format!("Album:title:{artist}:{title}:{year}"))
        });
        return (keys, fallback);
    }
    if item.media_type == MediaType::Track {
        // Physical repeats were already merged. Film IDs and a shared title
        // (e.g. "Intro") do not identify a recording across albums.
        let keys = item
            .external_ids
            .plex_guid
            .as_deref()
            .and_then(|id| id.strip_prefix("plex://track/"))
            .filter(|id| !id.trim().is_empty())
            .map(|id| format!("Track:plex:{id}"))
            .into_iter()
            .collect();
        return (keys, None);
    }
    let scope = match item.media_type {
        MediaType::Episode | MediaType::Season => format!(
            "{:?}:{:?}:{:?}",
            item.media_type, item.parent_index_number, item.index_number
        ),
        _ => format!("{:?}", item.media_type),
    };
    let mut keys = Vec::new();
    for (provider, id) in ["imdb", "tmdb", "tvdb", "plex", "series"]
        .into_iter()
        .zip(identities(item))
    {
        if let Some(id) = id {
            let id_scope = if item.media_type == MediaType::Episode && provider != "series" {
                "Episode"
            } else {
                &scope
            };
            keys.push(format!("{id_scope}:{provider}:{id}"));
        }
    }
    let series = match item.media_type {
        MediaType::Episode => {
            // parent_title is often just "Season 1", common to many series.
            let name = normalized(item.grandparent_title.as_deref().unwrap_or_default());
            if name.is_empty() || item.parent_index_number.is_none() || item.index_number.is_none()
            {
                return (keys, None);
            }
            name
        }
        MediaType::Season => {
            let Some(name) = [
                item.grandparent_title.as_deref(),
                item.parent_title.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(normalized)
            .find(|name| !name.is_empty()) else {
                return (keys, None);
            };
            name
        }
        _ => String::new(),
    };
    let title = normalized(&item.title);
    let fallback =
        (!title.is_empty()).then(|| format!("{scope}:title:{series}:{title}:{:?}", item.year));
    (keys, fallback)
}

pub(crate) fn merge_missing_ids(first: &mut MediaItem, later: &MediaItem) -> bool {
    if first.media_type != later.media_type {
        return false;
    }
    if identities(first)
        .iter()
        .zip(identities(later))
        .any(|(a, b)| a.is_some() && b.is_some() && *a != b)
    {
        return false;
    }
    fill_missing_ids(first, later);
    true
}

fn fill_missing_ids(first: &mut MediaItem, later: &MediaItem) {
    // ExternalIds has one Plex slot. Prefer an episode ID to its series ID.
    let series = is_series_guid(later);
    let prefer_episode = is_series_guid(first) && !series;
    let prefer_album = first.media_type == MediaType::Album
        && album_id(first).is_none()
        && album_id(later).is_some();
    // A series GUID identifies an episode only with its original coordinates.
    let can_copy_guid = !series
        || (later.parent_index_number.is_some()
            && later.index_number.is_some()
            && first.parent_index_number == later.parent_index_number
            && first.index_number == later.index_number);
    let ids = &mut first.external_ids;
    let other = &later.external_ids;
    let present = |id: &Option<String>| id.as_ref().is_some_and(|id| !id.is_empty());
    if can_copy_guid
        && (prefer_episode || prefer_album || !present(&ids.plex_guid))
        && present(&other.plex_guid)
    {
        ids.plex_guid.clone_from(&other.plex_guid);
    }
    let pairs = [
        (&mut ids.imdb, &other.imdb),
        (&mut ids.tmdb, &other.tmdb),
        (&mut ids.tvdb, &other.tvdb),
    ];
    for (a, b) in pairs {
        if !present(a) && present(b) {
            a.clone_from(b);
        }
    }
}

fn add_copy(existing: &mut MediaItem, copy: ServerCopyRef) {
    if (existing.server_id != copy.server_id || existing.id != copy.item_id)
        && !existing
            .alternate_copies
            .iter()
            .any(|c| c.server_id == copy.server_id && c.item_id == copy.item_id)
    {
        existing.alternate_copies.push(copy);
    }
}

/// Resolve all identity aliases before merging, including items that bridge two groups
/// (e.g. IMDb-only and TMDB-only copies). Preserve every playable physical copy.
pub fn deduplicate_continue_watching(items: Vec<MediaItem>) -> Vec<MediaItem> {
    // A provider can return different metadata for a single physical item
    // across hubs. Keep the highest-priority row and all known alternatives.
    let mut physical = HashMap::new();
    let mut unique = Vec::with_capacity(items.len());
    for item in items {
        let key = (item.server_id.clone(), item.id.clone());
        if let Some(&index) = physical.get(&key) {
            merge_missing_ids(&mut unique[index], &item);
            for copy in item.alternate_copies {
                add_copy(&mut unique[index], copy);
            }
        } else {
            physical.insert(key, unique.len());
            unique.push(item);
        }
    }
    let items = unique;
    let mut parents: Vec<usize> = (0..items.len()).collect();
    fn root(parents: &mut [usize], mut i: usize) -> usize {
        while parents[i] != i {
            parents[i] = parents[parents[i]];
            i = parents[i];
        }
        i
    }
    let mut identities: Vec<_> = items.iter().map(identities).collect();
    // Resolve strong aliases first. Track every ID on the root so a row
    // missing one provider cannot bridge two conflicting groups.
    let mut aliases: HashMap<String, Vec<usize>> = HashMap::new();
    let mut titles = Vec::new();
    let mut strong = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let (ids, title) = keys(item);
        if let Some(title) = title {
            titles.push((title, i));
        }
        strong.extend(ids.into_iter().map(|key| (key, i)));
    }
    for (key, i) in strong.into_iter().chain(titles) {
        let candidates = aliases.entry(key).or_default();
        let mut joined = false;
        for &j in candidates.iter() {
            let a = root(&mut parents, i);
            let b = root(&mut parents, j);
            if identities[a]
                .iter()
                .zip(identities[b])
                .any(|(x, y)| x.is_some() && y.is_some() && *x != y)
            {
                continue;
            }
            let target = a.min(b);
            parents[a.max(b)] = target;
            for k in 0..identities[target].len() {
                identities[target][k] = identities[a][k].or(identities[b][k]);
            }
            joined = true;
            break;
        }
        if !joined {
            candidates.push(i);
        }
    }
    let mut result: Vec<MediaItem> = Vec::new();
    let mut groups = HashMap::new();
    for (i, item) in items.into_iter().enumerate() {
        let group = root(&mut parents, i);
        if let Some(&idx) = groups.get(&group) {
            let existing = &mut result[idx];
            fill_missing_ids(existing, &item);
            add_copy(
                existing,
                ServerCopyRef {
                    library_title: item.library_title,
                    server_id: item.server_id,
                    server_name: item.server_name,
                    item_id: item.id,
                    resolution: item.badges.resolution,
                },
            );
            for copy in item.alternate_copies {
                add_copy(existing, copy);
            }
        } else {
            groups.insert(group, result.len());
            result.push(item);
        }
    }
    result
}

/// Shared recommendations are merged across servers/libraries. Library-specific
/// recent rows preserve their own copies so each library can be shown independently.
pub fn merge_discover_hubs(mut hubs: Vec<Hub>) -> Vec<Hub> {
    fn is_continue(h: &Hub) -> bool {
        if h.hub_key.starts_with("recent_library:") {
            return false;
        }
        [&h.id, &h.hub_key].iter().any(|key| {
            let path = key
                .split('?')
                .next()
                .unwrap_or_default()
                .trim_end_matches('/');
            let identifier = path.rsplit([':', '/', '.']).next().unwrap_or_default();
            matches!(
                normalized(identifier).as_str(),
                "continuewatching" | "ondeck" | "continue"
            )
        })
    }
    hubs.sort_by_key(|h| !is_continue(h));
    let unique = deduplicate_continue_watching(
        hubs.iter()
            .filter(|h| !h.hub_key.starts_with("recent_library:"))
            .flat_map(|h| h.items.clone())
            .collect(),
    );
    let mut copies = HashMap::new();
    for (i, item) in unique.iter().enumerate() {
        copies.insert((item.server_id.clone(), item.id.clone()), i);
        for c in &item.alternate_copies {
            copies.insert((c.server_id.clone(), c.item_id.clone()), i);
        }
    }
    let mut claimed = HashSet::new();
    let mut rows: Vec<Hub> = Vec::new();
    for mut hub in hubs {
        if hub.hub_key.starts_with("recent_library:") {
            hub.items = deduplicate_continue_watching(hub.items);
            rows.push(hub);
            continue;
        }
        let continuation = is_continue(&hub);
        let raw = format!("{} {}", hub.id, hub.hub_key).to_lowercase();
        let media = hub.items.first().map(|i| i.media_type);
        let (key, title) = if continuation {
            (
                "continue_watching".to_string(),
                "Continue Watching".to_string(),
            )
        } else if raw.contains("recentlyadded")
            || raw.contains("recently_added")
            || raw.contains("recently-added")
        {
            match media {
                Some(MediaType::Movie) => ("recent_movies".into(), "Recently Added Movies".into()),
                Some(MediaType::Show | MediaType::Season | MediaType::Episode) => {
                    ("recent_shows".into(), "Recently Added TV".into())
                }
                _ => (format!("recent_{media:?}"), hub.title.clone()),
            }
        } else {
            (
                format!("{}:{media:?}", normalized(&hub.title)),
                hub.title.clone(),
            )
        };
        let items: Vec<_> = hub
            .items
            .into_iter()
            .filter_map(|item| {
                let i = *copies.get(&(item.server_id, item.id))?;
                if claimed.insert(i) {
                    Some(unique[i].clone())
                } else {
                    None
                }
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        if let Some(row) = rows.iter_mut().find(|h| h.id == key) {
            row.items.extend(items);
        } else {
            rows.push(Hub {
                id: key.clone(),
                title,
                hub_key: key,
                server_id: None,
                items,
            });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::plex::parse_plex_item;
    use crate::models::{ServerConnection, ServerType};
    use serde_json::json;

    fn item(server: &str, id: &str, title: &str, media_type: &str) -> MediaItem {
        let server = ServerConnection {
            plex_linked: false,
            id: server.into(),
            name: server.into(),
            server_type: ServerType::Plex,
            base_url: "http://localhost".into(),
            alternate_urls: vec![],
            access_token: "".into(),
            user_id: None,
            machine_id: "".into(),
            is_owned: true,
            is_online: true,
            profile_id: "default".into(),
        };
        parse_plex_item(
            &server,
            &json!({"ratingKey":id,"title":title,"year":2026,"type":media_type}),
        )
    }
    fn hub(id: &str, title: &str, items: Vec<MediaItem>) -> Hub {
        Hub {
            id: id.into(),
            title: title.into(),
            hub_key: id.into(),
            server_id: None,
            items,
        }
    }

    #[test]
    fn empty_normalized_titles_preserve_only_physical_and_exact_matches() {
        let mut a = item("a", "1", "!!!", "movie");
        let mut b = item("b", "2", "...", "movie");
        let rows = deduplicate_continue_watching(vec![a.clone(), a.clone(), b.clone()]);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.alternate_copies.is_empty()));
        for row in [&mut a, &mut b] {
            row.external_ids.imdb = Some("tt123".into());
        }
        let rows = deduplicate_continue_watching(vec![a, b]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].alternate_copies.len(), 1);
    }

    #[test]
    fn album_fallback_ignores_artist_guids_but_keeps_album_conflicts() {
        let album = |id: &str, guid: &str| {
            let mut row = item(id, id, "Hits", "album");
            row.parent_title = Some("Artist".into());
            row.external_ids.plex_guid = Some(guid.into());
            row
        };
        let a = album("a", "plex://artist/1");
        let b = album("b", "plex://artist/2");
        let c = album("c", "plex://album/1");
        let d = album("d", "plex://album/2");
        let rows = deduplicate_continue_watching(vec![a.clone(), b, c.clone(), d.clone()]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].alternate_copies.len(), 2);
        assert_eq!(rows[0].external_ids.plex_guid, c.external_ids.plex_guid);
        let mut first = a;
        assert!(merge_missing_ids(&mut first, &c));
        assert!(!merge_missing_ids(&mut first, &d));
    }

    #[test]
    fn season_fallback_requires_a_nonempty_series_but_preserves_strong_matches() {
        let mut a = item("a", "1", "Season 1", "season");
        a.index_number = Some(1);
        let mut b = a.clone();
        b.server_id = "b".into();
        let merge = |a: &MediaItem, b: &MediaItem| {
            deduplicate_continue_watching(vec![a.clone(), a.clone(), b.clone()])
        };
        assert_eq!(merge(&a, &b).len(), 2);
        for row in [&mut a, &mut b] {
            row.grandparent_title = Some(" ".into());
            row.parent_title = Some("---".into());
        }
        assert_eq!(merge(&a, &b).len(), 2);
        for row in [&mut a, &mut b] {
            row.external_ids.plex_guid = Some("plex://season/1".into());
        }
        assert_eq!(merge(&a, &b)[0].alternate_copies.len(), 1);
        for row in [&mut a, &mut b] {
            row.external_ids.plex_guid = None;
            row.parent_title = Some("Series".into());
        }
        assert_eq!(merge(&a, &b).len(), 1);
        b.parent_title = Some("Other".into());
        assert_eq!(merge(&a, &b).len(), 2);
    }

    #[test]
    fn series_guid_follows_its_episode_coordinates_even_on_physical_repeats() {
        let mut first = item("a", "1", "Pilot", "episode");
        first.parent_index_number = Some(1);
        first.index_number = Some(1);
        let mut wrong = first.clone();
        wrong.external_ids.plex_guid = Some("plex://show/wrong".into());
        wrong.external_ids.imdb = Some("tt1".into());
        let mut matching = first.clone();
        matching.external_ids.plex_guid = Some("plex://show/right".into());
        for coords in [(Some(2), Some(1)), (Some(1), Some(2)), (None, Some(1))] {
            (wrong.parent_index_number, wrong.index_number) = coords;
            let mut merged = first.clone();
            assert!(merge_missing_ids(&mut merged, &wrong));
            assert_eq!(merged.external_ids.imdb, wrong.external_ids.imdb);
            assert!(merged.external_ids.plex_guid.is_none());
            let rows =
                deduplicate_continue_watching(vec![first.clone(), wrong.clone(), matching.clone()]);
            assert_eq!(
                rows[0].external_ids.plex_guid,
                matching.external_ids.plex_guid
            );
        }
        wrong.external_ids.plex_guid = Some("plex://episode/exact".into());
        assert!(merge_missing_ids(&mut matching, &wrong));
        assert_eq!(
            matching.external_ids.plex_guid,
            wrong.external_ids.plex_guid
        );
    }

    #[test]
    fn album_fallback_requires_an_artist_title_and_release_year() {
        let mut first = item("a", "1", "Greatest Hits", "album");
        let mut other = item("b", "2", "Greatest Hits", "album");
        let merge = |a: &MediaItem, b: &MediaItem| {
            deduplicate_continue_watching(vec![a.clone(), a.clone(), b.clone()])
        };
        assert_eq!(merge(&first, &other).len(), 2);
        first.parent_title = Some("Artist A".into());
        other.parent_title = Some("Artist B".into());
        assert_eq!(merge(&first, &other).len(), 2);
        other.parent_title = Some("artist a".into());
        assert_eq!(merge(&first, &other)[0].alternate_copies.len(), 1);
        other.year = Some(2025);
        assert_eq!(merge(&first, &other).len(), 2);
        first.year = None;
        other.year = None;
        assert_eq!(merge(&first, &other).len(), 2);
        for album in [&mut first, &mut other] {
            album.external_ids.plex_guid = Some("plex://artist/shared".into());
        }
        assert_eq!(merge(&first, &other).len(), 2);
        for album in [&mut first, &mut other] {
            album.external_ids.plex_guid = Some("plex://album/release".into());
        }
        assert_eq!(merge(&first, &other).len(), 1);
    }

    #[test]
    fn track_titles_do_not_merge_unrelated_recordings() {
        let mut first = item("a", "1", "Intro", "track");
        let mut other = item("a", "2", "Intro", "track");
        first.parent_title = Some("Album A".into());
        other.parent_title = Some("Album B".into());
        let rows = deduplicate_continue_watching(vec![first.clone(), first.clone(), other.clone()]);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.alternate_copies.is_empty()));
        first.external_ids.plex_guid = Some("plex://track/recording".into());
        other
            .external_ids
            .plex_guid
            .clone_from(&first.external_ids.plex_guid);
        let rows = deduplicate_continue_watching(vec![first, other]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].alternate_copies.len(), 1);
    }

    #[test]
    fn merges_four_library_curations_and_keeps_all_copies() {
        let first = item("plex", "1", "A Christmas Film", "movie");
        let rows = merge_discover_hubs(vec![
            hub(
                "movie.curated.1.1",
                "Santa’s Nice List",
                vec![first.clone()],
            ),
            hub(
                "movie.curated.2.1",
                "Santa’s Nice List",
                vec![item("plex", "2", "A Christmas Film", "movie")],
            ),
            hub(
                "movie.curated.6.1",
                "Santa’s Nice List",
                vec![item("plex", "3", "Another Christmas Film", "movie")],
            ),
            hub(
                "movie.curated.5.1",
                "Santa’s Nice List",
                vec![item("other", "1", "A Christmas Film", "movie"), first],
            ),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].items.len(), 2);
        assert_eq!(rows[0].items[0].alternate_copies.len(), 2);
    }

    #[test]
    fn curated_titles_do_not_claim_continuation_or_override_identical_copies() {
        let mut first = item("a", "1", "Original", "movie");
        first.external_ids.imdb = Some("tt1".into());
        let mut later = item("a", "1", "Later", "movie");
        later.external_ids.imdb = Some("tt2".into());
        let rows = merge_discover_hubs(vec![
            hub(
                "curated",
                "Continue the Adventure",
                vec![later, item("a", "2", "Other", "movie")],
            ),
            hub("/hubs/continueWatching?count=24", "Playing", vec![first]),
        ]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Continue Watching");
        assert_eq!(rows[0].items[0].title, "Original");
        assert_eq!(rows[1].title, "Continue the Adventure");
    }

    #[test]
    fn continue_watching_wins_across_rows_and_still_offers_other_copies() {
        let rows = merge_discover_hubs(vec![
            hub(
                "recent",
                "Recently Added Movies",
                vec![item("plex", "1", "Film", "movie")],
            ),
            hub(
                "home.ondeck",
                "On Deck",
                vec![item("plex", "2", "Film", "movie")],
            ),
            hub(
                "home.continue",
                "Continue Watching",
                vec![item("plex", "2", "Film", "movie")],
            ),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Continue Watching");
        assert_eq!(rows[0].items[0].alternate_copies.len(), 1);
    }

    #[test]
    fn library_recent_rows_keep_their_own_copies_and_can_be_configured_independently() {
        let rows = merge_discover_hubs(vec![
            hub(
                "home.continue",
                "Continue Watching",
                vec![item("plex", "1", "Film", "movie")],
            ),
            hub(
                "recent_library:plex:movies",
                "Recently Added · Movies",
                vec![
                    item("plex", "1", "Film", "movie"),
                    item("plex", "1", "Film", "movie"),
                ],
            ),
            hub(
                "recent_library:plex:4k",
                "Recently Added · Movies 4K",
                vec![item("plex", "2", "Film", "movie")],
            ),
            hub(
                "recent_library:plex:photos",
                "Recently Added · Photos",
                vec![],
            ),
        ]);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1].items.len(), 1);
        assert_eq!(rows[1].items[0].id, "1");
        assert_eq!(rows[2].items[0].id, "2");
        assert_ne!(rows[1].id, rows[2].id);
        assert!(rows[3].items.is_empty());
    }

    #[test]
    fn missing_ids_do_not_bridge_conflicting_groups() {
        let mut a = item("a", "1", "Film", "movie");
        let blank = item("b", "2", "Film", "movie");
        let mut c = item("c", "3", "Film", "movie");
        a.external_ids.imdb = Some("tt1".into());
        c.external_ids.imdb = Some("tt2".into());
        assert_eq!(deduplicate_continue_watching(vec![blank, a, c]).len(), 2);
    }

    #[test]
    fn aliases_bridge_translated_titles_and_partial_external_ids() {
        let mut a = item("a", "1", "Translated title", "movie");
        a.external_ids.imdb = Some("tt1".into());
        a.view_offset_ms = 1234;
        let mut b = item("b", "1", "Original title", "movie");
        b.external_ids.tmdb = Some("1".into());
        let mut bridge = b.clone();
        bridge.id = "2".into();
        bridge.external_ids.imdb = Some("tt1".into());
        let merged = deduplicate_continue_watching(vec![a, b, bridge]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "Translated title");
        assert_eq!(merged[0].view_offset_ms, 1234);
        assert_eq!(merged[0].external_ids.imdb.as_deref(), Some("tt1"));
        assert_eq!(merged[0].external_ids.tmdb.as_deref(), Some("1"));
        assert_eq!(
            merged[0]
                .alternate_copies
                .iter()
                .map(|copy| (copy.server_id.as_str(), copy.item_id.as_str()))
                .collect::<Vec<_>>(),
            [("b", "1"), ("b", "2")]
        );
    }

    #[test]
    fn exact_episode_ids_do_not_require_indexes_but_series_and_title_keys_do() {
        let mut a = item("a", "1", "Pilot", "episode");
        a.parent_index_number = Some(1);
        a.index_number = Some(1);
        let mut b = item("b", "2", "Pilot", "episode");
        assert_eq!(
            deduplicate_continue_watching(vec![a.clone(), b.clone()]).len(),
            2
        );
        b.title = "Première".into();
        a.external_ids.plex_guid = Some("plex://show/shared".into());
        b.external_ids.plex_guid = a.external_ids.plex_guid.clone();
        assert_eq!(
            deduplicate_continue_watching(vec![a.clone(), b.clone()]).len(),
            2
        );
        for indexes in [(None, None), (Some(1), None), (None, Some(1))] {
            (a.parent_index_number, a.index_number) = indexes;
            (b.parent_index_number, b.index_number) = indexes;
            assert_eq!(
                deduplicate_continue_watching(vec![a.clone(), b.clone()]).len(),
                2
            );
        }
        a.external_ids.imdb = Some("tt123".into());
        b.external_ids.imdb = a.external_ids.imdb.clone();
        let merged = deduplicate_continue_watching(vec![a, b]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].alternate_copies.len(), 1);
    }

    #[test]
    fn series_guids_do_not_override_exact_episode_ids() {
        let mut a = item("a", "1", "Pilot", "episode");
        let mut b = item("b", "2", "Première", "episode");
        a.external_ids.plex_guid = Some("plex://show/a".into());
        b.external_ids.plex_guid = Some("plex://show/b".into());
        a.external_ids.imdb = Some("tt1".into());
        b.external_ids.imdb = a.external_ids.imdb.clone();
        assert_eq!(
            deduplicate_continue_watching(vec![a.clone(), b.clone()]).len(),
            1
        );
        b.external_ids.plex_guid = Some("plex://episode/1".into());
        let mut c = b.clone();
        c.server_id = "c".into();
        c.external_ids.plex_guid = Some("plex://episode/2".into());
        let rows = deduplicate_continue_watching(vec![a.clone(), b.clone(), c]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].external_ids.plex_guid, b.external_ids.plex_guid);
        for row in [&mut a, &mut b] {
            row.external_ids.imdb = None;
            row.external_ids.plex_guid = Some("plex://show/shared".into());
            row.parent_index_number = Some(1);
            row.index_number = Some(2);
        }
        assert_eq!(deduplicate_continue_watching(vec![a, b]).len(), 1);
    }

    #[test]
    fn unrelated_episodes_remakes_and_different_media_types_are_distinct() {
        let mut a = item("a", "1", "Pilot", "episode");
        a.grandparent_title = Some("Series A".into());
        let mut b = item("a", "2", "Pilot", "episode");
        b.grandparent_title = Some("Series B".into());
        let movie = item("a", "3", "Pilot", "movie");
        let mut remake = movie.clone();
        remake.id = "4".into();
        remake.year = Some(1999);
        assert_eq!(
            deduplicate_continue_watching(vec![a, b, movie, remake]).len(),
            4
        );
    }
    #[test]
    fn repeated_physical_rows_supply_only_compatible_aliases() {
        let mut first = item("a", "1", "Original", "movie");
        first.external_ids.tmdb = Some("1".into());
        let mut later = item("a", "1", "Later", "movie");
        later.external_ids.imdb = Some("tt1".into());
        let mut translated = item("b", "2", "Translated", "movie");
        translated.external_ids.imdb = later.external_ids.imdb.clone();
        let merged =
            deduplicate_continue_watching(vec![first.clone(), later.clone(), translated.clone()]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "Original");
        assert_eq!(merged[0].alternate_copies.len(), 1);
        later.external_ids.tmdb = Some("2".into());
        assert_eq!(
            deduplicate_continue_watching(vec![first, later, translated]).len(),
            2
        );
    }

    #[test]
    fn episode_title_fallback_requires_series_and_both_indexes() {
        let mut a = item("a", "1", "Pilot", "episode");
        a.year = None;
        a.parent_title = Some("Season 1".into());
        for (series, season, episode, count) in [
            (None, None, None, 2),
            (None, Some(1), Some(1), 2),
            (Some("Series"), None, Some(1), 2),
            (Some("Series"), Some(1), None, 2),
            (Some("Series"), Some(1), Some(1), 1),
        ] {
            a.grandparent_title = series.map(str::to_owned);
            a.parent_index_number = season;
            a.index_number = episode;
            let mut b = a.clone();
            b.server_id = "b".into();
            assert_eq!(
                deduplicate_continue_watching(vec![a.clone(), b]).len(),
                count
            );
        }
    }
}
