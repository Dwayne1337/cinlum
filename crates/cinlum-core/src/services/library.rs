use std::{
    collections::{HashMap, HashSet},
    future::Future,
};

use crate::{
    LibraryPage,
    error::{CinlumError, Result},
};

/// Folder counts include directories. Advance by the raw page length but
/// give only playable rows a chance in the reservoir.
pub(crate) async fn shuffle_folder<F, Fut>(
    mut fetch: F,
    mut draw: impl FnMut(usize) -> usize,
) -> Result<Vec<crate::MediaItem>>
where
    F: FnMut(i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    use crate::MediaType::*;
    let mut offset = 0;
    let mut expected = None;
    let mut seen = PageHistory::default();
    let mut selected = None;
    let mut playable = 0;
    while Some(offset) != expected {
        let page = fetch(i32::try_from(offset).map_err(|_| changed_library())?).await?;
        validate_late_count(&mut expected, offset, &page)?;
        if page.items.is_empty() {
            break;
        }
        seen.validate(&page.items, None)?;
        offset += page.items.len();
        for item in page.items {
            if matches!(
                item.media_type,
                Movie | Show | Season | Episode | Clip | Track | Album
            ) {
                playable += 1;
                if draw(playable) == 0 {
                    selected = Some(item);
                }
            }
        }
    }
    Ok(selected.into_iter().collect())
}

/// Pick a page with probability proportional to its length. Shuffling that
/// page then gives every title the same chance to be first, even on a short
/// final page. Counted libraries need at most two bounded requests.
pub(crate) async fn shuffle_page<F, Fut>(
    mut fetch: F,
    mut draw: impl FnMut(usize) -> usize,
) -> Result<Vec<crate::MediaItem>>
where
    F: FnMut(i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    use rand::seq::SliceRandom;
    let first = fetch(0).await?;
    let mut seen = PageHistory::default();
    seen.validate(&first.items, None)?;
    let mut selected = first.items;
    let stride = selected.len();
    if let Some(total) = first.total_count {
        let total = usize::try_from(total).map_err(|_| changed_library())?;
        if total < stride {
            return Err(changed_library());
        }
        if total > stride {
            if stride == 0 {
                return Err(incomplete_library());
            }
            let start = draw(total) / stride * stride;
            if start != 0 {
                let page = fetch(start as i32).await?;
                if page.total_count.is_some_and(|n| n != total as i32)
                    || page.items.len() != stride.min(total - start)
                {
                    return Err(changed_library());
                }
                seen.validate(&page.items, None)?;
                selected = page.items;
            }
        }
    } else if stride > 0 {
        // With no count, weight each distinct page by its actual length.
        let mut count = stride;
        let mut expected = None;
        while expected != Some(count) {
            let page = fetch(i32::try_from(count).map_err(|_| changed_library())?).await?;
            validate_late_count(&mut expected, count, &page)?;
            if page.items.is_empty() {
                break;
            }
            seen.validate(&page.items, None)?;
            count += page.items.len();
            if draw(count) < page.items.len() {
                selected = page.items;
            }
        }
    }
    selected.shuffle(&mut rand::rng());
    Ok(selected)
}

/// Fetch a complete title snapshot. Learn the server's actual page size, then
/// read up to six known ranges concurrently while retaining server sort order.
#[cfg(test)]
pub(crate) async fn collect_all_pages<F, Fut>(page_size: i32, fetch: F) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    collect_all_pages_with_preview(page_size, fetch, |_| {}).await
}

/// Keep provider evidence separate from the media IDs exposed to playback.
/// An omitted offset is not a confirmation of the requested position.
pub(crate) struct PlaylistPage {
    offset_confirmed: bool,
    entry_ids: Vec<Option<String>>,
}

impl PlaylistPage {
    pub(crate) fn new<'a>(
        offset_confirmed: bool,
        ids: impl Iterator<Item = &'a serde_json::Value>,
    ) -> Self {
        let entry_ids = ids
            .map(|id| {
                id.as_u64().map(|n| n.to_string()).or_else(|| {
                    id.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
            })
            .collect();
        Self {
            offset_confirmed,
            entry_ids,
        }
    }
}

type ItemPage = (LibraryPage, Option<PlaylistPage>);

/// Plex can cap children and collections without declaring a total. The
/// unpaged Jellyfin/Emby child requests instead return a single list unless
/// they explicitly advertise more.
pub(crate) enum MissingTotal {
    ContinueUntilEmpty,
    SingleResponse,
}

pub(crate) const DEFAULT_PAGE_CONCURRENCY: usize = 6;

pub(crate) async fn collect_declared_items<F, Fut>(
    missing: MissingTotal,
    fetch: F,
) -> Result<Vec<crate::MediaItem>>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<ItemPage>>,
{
    Ok(
        collect_pages(0, missing, DEFAULT_PAGE_CONCURRENCY, fetch, |_| {})
            .await?
            .items,
    )
}

/// Deliver only the first page to an artwork prefetcher; the caller still receives
/// metadata as one complete snapshot, preserving the final scrollbar extent.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn collect_all_pages_with_preview<F, Fut>(
    page_size: i32,
    fetch: F,
    preview: impl FnOnce(&[crate::MediaItem]),
) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    collect_all_pages_with_concurrency(page_size, DEFAULT_PAGE_CONCURRENCY, fetch, preview).await
}

pub(crate) async fn collect_all_pages_with_concurrency<F, Fut>(
    page_size: i32,
    concurrency: usize,
    mut fetch: F,
    preview: impl FnOnce(&[crate::MediaItem]),
) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    use futures_util::TryFutureExt;
    collect_pages(
        page_size,
        MissingTotal::ContinueUntilEmpty,
        concurrency.max(1),
        |offset, limit| fetch(offset, limit).map_ok(|page| (page, None)),
        preview,
    )
    .await
}

// Neither provider supplies a revision token for these offset queries. Even
// with stable totals and unique IDs, a deletion before an offset can skip a
// title. Re-read the joins after assembly and restart once if they moved.
async fn collect_pages<F, Fut>(
    first_limit: i32,
    missing: MissingTotal,
    concurrency: usize,
    mut fetch: F,
    preview: impl FnOnce(&[crate::MediaItem]),
) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<ItemPage>>,
{
    let mut preview = Some(preview);
    for _ in 0..2 {
        let (first, playlist) = fetch(0, first_limit).await?;
        if let Some(preview) = preview.take() {
            preview(&first.items);
        }
        if first.total_count.is_none() && matches!(missing, MissingTotal::SingleResponse) {
            PageHistory::default().validate(&first.items, playlist)?;
            return Ok(first);
        }
        let limit = if first_limit == 0 {
            i32::try_from(first.items.len()).map_err(|_| changed_library())?
        } else {
            first_limit
        };
        let (page, boundaries) =
            collect_remaining_pages((first, playlist), limit, concurrency, &mut fetch).await?;
        if boundaries_match(&page, boundaries, concurrency, &mut fetch).await? {
            return Ok(page);
        }
    }
    Err(changed_library())
}

// Only retain playlist identities at the two edges that will be re-read.
// The same media ID can legitimately appear on both sides of a join.
struct PageBoundary {
    offset: usize,
    entries: [Option<String>; 2],
}

async fn boundaries_match<F, Fut>(
    snapshot: &LibraryPage,
    boundaries: Vec<PageBoundary>,
    concurrency: usize,
    fetch: &mut F,
) -> Result<bool>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<ItemPage>>,
{
    use futures_util::{StreamExt, stream};
    let matches = |start: usize, expected: &[Option<String>], (probe, playlist): &ItemPage| {
        !probe.items.is_empty()
            && probe
                .total_count
                .is_none_or(|n| Some(n) == snapshot.total_count)
            && probe
                .items
                .iter()
                .zip(&snapshot.items[start..])
                .zip(expected)
                .enumerate()
                .all(|(index, ((a, b), entry))| {
                    a.server_id == b.server_id
                        && a.id == b.id
                        && entry.as_ref().is_none_or(|id| {
                            playlist
                                .as_ref()
                                .and_then(|p| p.entry_ids.get(index))
                                .and_then(Option::as_ref)
                                == Some(id)
                        })
                })
    };
    let mut missing = Vec::new();
    let probes = boundaries.into_iter().map(|boundary| {
        let start = boundary.offset - 1;
        let request = fetch(start as i32, 2);
        async move { (start, boundary.entries, request.await) }
    });
    let mut probes = stream::iter(probes).buffered(concurrency.max(1));
    while let Some((start, entries, result)) = probes.next().await {
        let probe = result?;
        if !matches(start, &entries, &probe) {
            return Ok(false);
        }
        if probe.0.items.len() == 1 {
            let [_, right] = entries;
            missing.push((start + 1, right));
        }
    }
    drop(probes);
    // A one-row server cap needs a separate read for the other edge.
    for (start, entry) in missing {
        let probe = fetch(start as i32, 1).await?;
        if !matches(start, &[entry], &probe) {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn collect_remaining_pages<F, Fut>(
    (first, playlist): ItemPage,
    page_size: i32,
    concurrency: usize,
    mut fetch: F,
) -> Result<(LibraryPage, Vec<PageBoundary>)>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<ItemPage>>,
{
    use futures_util::{StreamExt, stream};
    let expected = first.total_count.map(|total| total.max(0) as usize);
    let stride = first.items.len();
    let mut boundaries = Vec::new();
    let mut seen = PageHistory::default();
    let last_entry = |page: &Option<PlaylistPage>| {
        page.as_ref()
            .and_then(|p| p.entry_ids.last())
            .cloned()
            .flatten()
    };
    let mut previous = last_entry(&playlist);
    seen.validate(&first.items, playlist)?;
    let mut items = first.items;
    let mut append = |items: &mut Vec<crate::MediaItem>,
                      page: LibraryPage,
                      playlist: Option<PlaylistPage>|
     -> Result<()> {
        let next = playlist
            .as_ref()
            .and_then(|p| p.entry_ids.first())
            .cloned()
            .flatten();
        boundaries.push(PageBoundary {
            offset: items.len(),
            entries: [previous.take(), next],
        });
        previous = last_entry(&playlist);
        seen.validate(&page.items, playlist)?;
        items.extend(page.items);
        Ok(())
    };
    if let Some(total) = expected {
        if stride == 0 && total > 0 {
            return Err(incomplete_library());
        }
        if items.len() > total {
            return Err(changed_library());
        }
        if stride > 0 {
            let requests = (stride..total).step_by(stride).map(|offset| {
                let request = fetch(offset as i32, page_size);
                async move { (offset, request.await) }
            });
            let mut requests = stream::iter(requests).buffered(concurrency.max(1));
            while let Some((offset, page)) = requests.next().await {
                let (page, playlist) = page?;
                if page
                    .total_count
                    .is_some_and(|count| count.max(0) as usize != total)
                {
                    return Err(changed_library());
                }
                if page.items.len() != stride.min(total - offset) {
                    return Err(incomplete_library());
                }
                append(&mut items, page, playlist)?;
            }
        }
    } else if stride > 0 {
        // Missing counts cannot support random ranges. Continue to exhaustion,
        // including short capped responses, before publishing any rows.
        let mut expected = None;
        loop {
            let offset = i32::try_from(items.len()).map_err(|_| changed_library())?;
            let (page, playlist) = fetch(offset, page_size).await?;
            validate_late_count(&mut expected, items.len(), &page)?;
            if page.items.is_empty() {
                break;
            }
            append(&mut items, page, playlist)?;
            if expected.is_some_and(|total| items.len() == total) {
                break;
            }
        }
    }
    Ok((
        LibraryPage {
            total_count: Some(i32::try_from(items.len()).map_err(|_| changed_library())?),
            items,
        },
        boundaries,
    ))
}

// Once a server supplies a count it remains binding, even on uncounted pages.
fn validate_late_count(
    expected: &mut Option<usize>,
    seen: usize,
    page: &LibraryPage,
) -> Result<()> {
    if let Some(total) = page.total_count {
        let total = usize::try_from(total).map_err(|_| changed_library())?;
        if expected.is_some_and(|prior| prior != total) {
            return Err(changed_library());
        }
        *expected = Some(total);
    }
    if expected.is_some_and(|total| seen + page.items.len() > total) {
        return Err(changed_library());
    }
    if page.items.is_empty() && expected.is_some_and(|total| seen < total) {
        return Err(incomplete_library());
    }
    Ok(())
}

#[derive(Default)]
struct PageHistory {
    media: HashSet<(String, String)>,
    playlist_entries: HashSet<String>,
    // Within a playlist, did every previous copy of this track have an entry ID?
    identified_tracks: HashMap<String, bool>,
}

impl PageHistory {
    fn validate(
        &mut self,
        rows: &[crate::MediaItem],
        playlist: Option<PlaylistPage>,
    ) -> Result<()> {
        let Some(playlist) = playlist else {
            for item in rows {
                if !self.media.insert((item.server_id.clone(), item.id.clone())) {
                    return Err(changed_library());
                }
            }
            return Ok(());
        };

        // Repeats within one response occupy separate slots. Across responses,
        // require a matching offset or distinct IDs for the repeated entries.
        if rows.len() != playlist.entry_ids.len() {
            return Err(changed_library());
        }
        if !playlist.offset_confirmed {
            for (item, entry) in rows.iter().zip(&playlist.entry_ids) {
                if let Some(identified) = self.identified_tracks.get(&item.id)
                    && (!identified || entry.is_none())
                {
                    return Err(changed_library());
                }
            }
        }
        for (item, entry) in rows.iter().zip(playlist.entry_ids) {
            *self
                .identified_tracks
                .entry(item.id.clone())
                .or_insert(true) &= entry.is_some();
            if let Some(id) = entry
                && !self.playlist_entries.insert(id)
            {
                return Err(changed_library());
            }
        }
        Ok(())
    }
}

fn incomplete_library() -> CinlumError {
    CinlumError::Protocol {
        message: "The server returned an incomplete library. Please try again.".into(),
    }
}

fn changed_library() -> CinlumError {
    CinlumError::Protocol {
        message: "The library changed while loading. Please try again.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ServerConnection, ServerType, clients::plex::parse_plex_item};

    fn page(start: usize, end: usize, total_count: Option<i32>) -> LibraryPage {
        let server = ServerConnection {
            plex_linked: false,
            id: "test".into(),
            name: "Test".into(),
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
        LibraryPage {
            items: (start..end).map(|id| parse_plex_item(&server, &serde_json::json!({
                "ratingKey": id.to_string(), "title": format!("Title {id}"), "type": "show",
            }))).collect(), total_count,
        }
    }

    #[tokio::test]
    async fn single_page_children_reject_repeated_episode_ids_with_or_without_a_total() {
        for total in [None, Some(2)] {
            let result =
                collect_declared_items(MissingTotal::ContinueUntilEmpty, |_, _| async move {
                    let mut episodes = page(0, 1, total);
                    episodes.items[0].media_type = crate::MediaType::Episode;
                    episodes.items.push(episodes.items[0].clone());
                    Ok((episodes, None))
                })
                .await;
            assert!(matches!(result, Err(CinlumError::Protocol { .. })));
        }
    }

    #[tokio::test]
    async fn folder_shuffle_counts_directories_and_artists_but_never_selects_them() {
        for playable in [true, false] {
            let mut offsets = Vec::new();
            let result = shuffle_folder(
                |offset| {
                    offsets.push(offset);
                    async move {
                        let mut page = page(offset as usize, offset as usize + 2, Some(4));
                        for row in &mut page.items {
                            if row.id == "1" {
                                row.media_type = crate::MediaType::Artist;
                            } else if !playable || row.id != "3" {
                                row.media_type = crate::MediaType::Folder;
                            }
                        }
                        Ok(page)
                    }
                },
                |count| {
                    assert_eq!(count, 1);
                    0
                },
            )
            .await
            .unwrap();
            assert_eq!(offsets, [0, 2]);
            assert_eq!(
                result.first().map(|m| m.id.as_str()),
                playable.then_some("3")
            );
        }
    }

    #[tokio::test]
    async fn shuffle_rejects_noninitial_overlaps_with_or_without_counts() {
        for total in [Some(4), None] {
            let fetch = |offset| async move {
                Ok(match offset {
                    0 => page(0, 2, total),
                    2 => {
                        let mut next = page(2, 4, total);
                        next.items[1].id = "1".into();
                        next
                    }
                    _ => page(4, 4, total),
                })
            };
            assert!(matches!(
                shuffle_folder(fetch, |_| 0).await,
                Err(CinlumError::Protocol { .. })
            ));
            assert!(matches!(
                shuffle_page(fetch, |_| 2).await,
                Err(CinlumError::Protocol { .. })
            ));
        }
    }

    #[tokio::test]
    async fn uncounted_shuffle_weights_distinct_pages_by_actual_length() {
        for (draw, expected) in [(0, 1), (1, 3)] {
            let selected = shuffle_page(
                |offset| async move {
                    Ok(match offset {
                        0 => page(0, 3, None),
                        3 => page(3, 4, None),
                        _ => page(4, 4, None),
                    })
                },
                |count| {
                    assert_eq!(count, 4);
                    draw
                },
            )
            .await
            .unwrap();
            assert_eq!(selected.len(), expected);
        }
    }

    #[tokio::test]
    async fn shuffle_can_pick_title_201_with_or_without_a_count() {
        for total in [Some(201), None] {
            let mut offsets = vec![];
            let selected = shuffle_page(
                |offset| {
                    offsets.push(offset);
                    async move {
                        Ok(page(
                            offset as usize,
                            (offset as usize + 200).min(201),
                            total,
                        ))
                    }
                },
                |count| {
                    assert_eq!(count, 201);
                    if total.is_some() { 200 } else { 0 }
                },
            )
            .await
            .unwrap();
            assert_eq!(selected[0].id, "200");
            assert_eq!(
                offsets,
                if total.is_some() {
                    vec![0, 200]
                } else {
                    vec![0, 200, 201]
                }
            );
        }
    }

    #[tokio::test]
    async fn shuffle_honors_a_late_count_until_exhaustion() {
        for (end, last, valid) in [
            (4, None, false),
            (5, Some(6), false),
            (6, None, false),
            (5, None, true),
        ] {
            let selected = shuffle_page(
                |offset| async move {
                    Ok(match offset {
                        0 => page(0, 2, None),
                        2 => page(2, 4, Some(5)),
                        4 => page(4, end, last),
                        _ => panic!("unexpected fetch beyond the reported total"),
                    })
                },
                |_| 0,
            )
            .await;
            assert_eq!(selected.is_ok(), valid);
            if let Ok(rows) = selected {
                assert_eq!(rows[0].id, "4");
            }
        }
    }

    #[tokio::test]
    async fn shuffle_respects_caps_empty_libraries_and_repeated_pages() {
        let selected = shuffle_page(
            |offset| async move {
                Ok(page(
                    offset as usize,
                    (offset as usize + 10).min(51),
                    Some(51),
                ))
            },
            |_| 50,
        )
        .await
        .unwrap();
        assert_eq!(selected[0].id, "50");
        assert!(
            shuffle_page(|_| async { Ok(page(0, 0, Some(0))) }, |_| unreachable!())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            shuffle_page(|_| async { Ok(page(0, 2, None)) }, |_| 0)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn collects_all_titles_despite_server_page_caps_before_publishing() {
        let mut offsets = Vec::new();
        let result = collect_all_pages(500, |offset, limit| {
            if limit == 500 {
                offsets.push(offset);
            } else {
                assert_eq!(limit, 2);
                assert_eq!(offset % 120, 119);
            }
            async move {
                Ok(page(
                    offset as usize,
                    (offset as usize + limit.min(120) as usize).min(1600),
                    Some(1600),
                ))
            }
        })
        .await
        .unwrap();
        assert_eq!(offsets, (0..1600).step_by(120).collect::<Vec<_>>());
        assert_eq!(result.total_count, Some(1600));
        assert_eq!(result.items.len(), 1600);
        assert_eq!(result.items.last().unwrap().id, "1599");
    }

    #[tokio::test]
    async fn shifted_boundaries_retry_once_even_with_unique_ids_and_stable_counts() {
        for total in [Some(4), None] {
            for settles in [true, false] {
                let mut attempts = 0;
                let mut previews = 0;
                let result = collect_all_pages_with_preview(
                    10,
                    |offset, limit| {
                        if offset == 0 {
                            attempts += 1;
                        }
                        // Delete the first title and append a new one between requests.
                        // Each assembled page is unique and the count stays unchanged.
                        let shift = usize::from(offset != 0 || (settles && attempts == 2));
                        let start = offset as usize;
                        let end = (start + limit.min(2) as usize).min(4);
                        async move { Ok(page(start + shift, end + shift, total)) }
                    },
                    |_| previews += 1,
                )
                .await;
                assert_eq!(attempts, 2);
                assert_eq!(previews, 1);
                if settles {
                    let rows = result.unwrap().items;
                    assert_eq!(
                        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
                        ["1", "2", "3", "4"]
                    );
                } else {
                    assert!(matches!(result, Err(CinlumError::Protocol { .. })));
                }
            }
        }
    }

    #[tokio::test]
    async fn late_total_rejects_overflow_even_when_the_next_page_omits_it() {
        let result = collect_all_pages(2, |offset, _| async move {
            Ok(match offset {
                0 => page(0, 2, None),
                2 => page(2, 4, Some(5)),
                4 => page(4, 6, None),
                _ => page(6, 6, None),
            })
        })
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn late_total_is_binding_even_on_an_empty_last_page() {
        for (total, last) in [(5, None), (3, None), (5, Some(4))] {
            let result = collect_all_pages(2, |offset, _| async move {
                Ok(match offset {
                    0 => page(0, 2, None),
                    2 => page(2, 4, Some(total)),
                    _ => page(4, 4, last),
                })
            })
            .await;
            assert!(result.is_err());
        }
    }

    #[tokio::test]
    async fn first_page_artwork_is_available_before_remaining_metadata() {
        let previewed = std::cell::Cell::new(false);
        let snapshot = collect_all_pages_with_preview(
            2,
            |offset, _| {
                if offset > 0 {
                    assert!(previewed.get(), "artwork starts before more pages");
                }
                async move { Ok(page(offset as usize, (offset as usize + 2).min(6), Some(6))) }
            },
            |items| {
                assert_eq!(items.len(), 2);
                previewed.set(true);
            },
        )
        .await
        .unwrap();
        assert!(previewed.get());
        assert_eq!(snapshot.items.len(), 6);
    }

    #[tokio::test]
    async fn known_pages_are_parallel_bounded_and_keep_the_original_order() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let result = collect_all_pages(500, |offset, _| {
            let active = active.clone();
            let peak = peak.clone();
            async move {
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(if offset % 4 == 0 {
                    4
                } else {
                    1
                }))
                .await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(page(
                    offset as usize,
                    (offset as usize + 2).min(30),
                    Some(30),
                ))
            }
        })
        .await
        .unwrap();
        assert!(peak.load(Ordering::SeqCst) > 1);
        assert!(peak.load(Ordering::SeqCst) <= 6);
        assert_eq!(
            result
                .items
                .iter()
                .map(|item| item.id.parse::<usize>().unwrap())
                .collect::<Vec<_>>(),
            (0..30).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn missing_total_continues_until_empty_even_with_short_pages() {
        let mut offsets = Vec::new();
        let result = collect_all_pages(500, |offset, _| {
            offsets.push(offset);
            async move { Ok(page(offset as usize, (offset as usize + 2).min(5), None)) }
        })
        .await
        .unwrap();
        assert_eq!(offsets, vec![0, 2, 4, 5, 1, 3]);
        assert_eq!(result.total_count, Some(5));
    }

    #[tokio::test]
    async fn repeated_or_incomplete_pages_are_errors_instead_of_partial_libraries() {
        let repeated = collect_all_pages(500, |_, _| async { Ok(page(0, 2, Some(5))) }).await;
        assert!(matches!(repeated, Err(CinlumError::Protocol { .. })));
        let incomplete = collect_all_pages(500, |offset, _| async move {
            Ok(if offset == 0 {
                page(0, 2, Some(5))
            } else {
                page(0, 0, Some(5))
            })
        })
        .await;
        assert!(matches!(incomplete, Err(CinlumError::Protocol { .. })));
    }

    #[tokio::test]
    async fn empty_filtered_libraries_complete_and_request_failures_propagate() {
        let empty = collect_all_pages(500, |_, _| async { Ok(page(0, 0, Some(0))) })
            .await
            .unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.total_count, Some(0));
        let failed = collect_all_pages(500, |offset, _| async move {
            if offset == 0 {
                Ok(page(0, 2, Some(5)))
            } else {
                Err(CinlumError::Network {
                    message: "offline".into(),
                })
            }
        })
        .await;
        assert!(matches!(failed, Err(CinlumError::Network { .. })));
    }
}
