use std::{collections::HashSet, future::Future};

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
    let mut starts = HashSet::new();
    let mut selected = None;
    let mut playable = 0;
    while Some(offset) != expected {
        let page = fetch(i32::try_from(offset).map_err(|_| changed_library())?).await?;
        validate_late_count(&mut expected, offset, &page)?;
        let Some(first) = page.items.first() else {
            break;
        };
        if !starts.insert(first.id.clone()) {
            return Err(changed_library());
        }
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
                selected = page.items;
            }
        }
    } else if stride > 0 {
        // With no count, use weighted reservoir sampling. Only keep one
        // selected page and a page-start ID per request to detect loops.
        let mut seen = HashSet::from([selected[0].id.clone()]);
        let mut count = stride;
        let mut expected = None;
        while expected != Some(count) {
            let page = fetch(i32::try_from(count).map_err(|_| changed_library())?).await?;
            validate_late_count(&mut expected, count, &page)?;
            let Some(first) = page.items.first() else {
                break;
            };
            if !seen.insert(first.id.clone()) {
                return Err(changed_library());
            }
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

/// Children and collections normally arrive in a single response, which
/// may omit the total. If a server advertises more, finish its capped list
/// before publishing a queue or replacing a cached collection.
pub(crate) async fn collect_declared_items<F, Fut>(
    parent: crate::MediaType,
    mut fetch: F,
) -> Result<Vec<crate::MediaItem>>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    let first = fetch(0, 0).await?;
    if first
        .total_count
        .is_none_or(|n| n as usize == first.items.len())
    {
        return Ok(first.items);
    }
    let stride = i32::try_from(first.items.len()).map_err(|_| changed_library())?;
    Ok(
        collect_remaining_pages(first, stride, parent == crate::MediaType::Playlist, fetch)
            .await?
            .items,
    )
}

/// Deliver only the first page to an artwork prefetcher; the caller still receives
/// metadata as one complete snapshot, preserving the final scrollbar extent.
pub(crate) async fn collect_all_pages_with_preview<F, Fut>(
    page_size: i32,
    mut fetch: F,
    preview: impl FnOnce(&[crate::MediaItem]),
) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    let first = fetch(0, page_size).await?;
    preview(&first.items);
    collect_remaining_pages(first, page_size, false, fetch).await
}

async fn collect_remaining_pages<F, Fut>(
    first: LibraryPage,
    page_size: i32,
    playlist: bool,
    mut fetch: F,
) -> Result<LibraryPage>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: Future<Output = Result<LibraryPage>>,
{
    use futures_util::{StreamExt, stream};
    let expected = first.total_count.map(|total| total.max(0) as usize);
    let stride = first.items.len();
    let mut items = Vec::new();
    // A playlist position identifies an entry. The same media ID can
    // legitimately occupy several positions, including on separate pages.
    // Only counted playlists reach this branch, so the total bounds paging.
    let mut seen = (!playlist || expected.is_none()).then(HashSet::new);
    append_page(&mut items, &mut seen, first.items)?;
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
            let mut requests = stream::iter(requests).buffered(6);
            while let Some((offset, page)) = requests.next().await {
                let page = page?;
                if page
                    .total_count
                    .is_some_and(|count| count.max(0) as usize != total)
                {
                    return Err(changed_library());
                }
                if page.items.len() != stride.min(total - offset) {
                    return Err(incomplete_library());
                }
                append_page(&mut items, &mut seen, page.items)?;
            }
        }
    } else if stride > 0 {
        // Missing counts cannot support random ranges. Continue to exhaustion,
        // including short capped responses, before publishing any rows.
        let mut expected = None;
        loop {
            let offset = i32::try_from(items.len()).map_err(|_| changed_library())?;
            let page = fetch(offset, page_size).await?;
            validate_late_count(&mut expected, items.len(), &page)?;
            if page.items.is_empty() {
                break;
            }
            append_page(&mut items, &mut seen, page.items)?;
            if expected.is_some_and(|total| items.len() == total) {
                break;
            }
        }
    }
    Ok(LibraryPage {
        total_count: Some(items.len() as i32),
        items,
    })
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

fn append_page(
    items: &mut Vec<crate::MediaItem>,
    seen: &mut Option<HashSet<(String, String)>>,
    page: Vec<crate::MediaItem>,
) -> Result<()> {
    for item in page {
        if let Some(ids) = seen
            && !ids.insert((item.server_id.clone(), item.id.clone()))
        {
            return Err(changed_library());
        }
        items.push(item);
    }
    Ok(())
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
            assert_eq!(limit, 500);
            offsets.push(offset);
            async move {
                Ok(page(
                    offset as usize,
                    (offset as usize + 120).min(1600),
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
        assert_eq!(offsets, vec![0, 2, 4, 5]);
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
