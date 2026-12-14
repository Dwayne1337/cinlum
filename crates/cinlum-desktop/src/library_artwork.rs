//! Small, replaceable lookahead queue. Visible cards retain most download slots.
use std::{future::Future, ops::Range, sync::Arc};
use tokio::{runtime::Handle, sync::Semaphore};
use velorra::ImageCache;

const PREFETCH_CONCURRENCY: usize = 3;
pub const GRID_CARD_WIDTH: f32 = 156.0;

pub fn card_dimensions(kind: cinlum_core::MediaType, width: f32, open_details: bool) -> (f32, u32) {
    let height = match kind {
        cinlum_core::MediaType::Episode | cinlum_core::MediaType::Clip if open_details => {
            width * 9.0 / 16.0
        }
        cinlum_core::MediaType::Album
        | cinlum_core::MediaType::Artist
        | cinlum_core::MediaType::Track => width,
        _ => width * 1.5,
    };
    let decode_size = ((height * 2.0).ceil() as u32).div_ceil(128) * 128;
    (height, decode_size)
}

pub fn grid_artwork(item: &cinlum_core::MediaItem) -> Option<(String, u32)> {
    let url = item.thumb_url.clone()?;
    Some((
        url,
        card_dimensions(item.media_type, GRID_CARD_WIDTH, false).1,
    ))
}

#[test]
fn library_grid_prefetch_matches_square_and_poster_buckets() {
    use cinlum_core::MediaType::*;
    for (kind, size) in [
        (Track, 384),
        (Artist, 384),
        (Album, 384),
        (Movie, 512),
        (Show, 512),
    ] {
        assert_eq!(card_dimensions(kind, GRID_CARD_WIDTH, false).1, size);
    }
}

#[derive(Clone)]
pub struct ArtworkPrefetcher {
    generation: tokio::sync::watch::Sender<u64>,
    slots: Arc<Semaphore>,
}
impl Default for ArtworkPrefetcher {
    fn default() -> Self {
        Self {
            generation: tokio::sync::watch::channel(0).0,
            slots: Arc::new(Semaphore::new(PREFETCH_CONCURRENCY)),
        }
    }
}
impl ArtworkPrefetcher {
    pub fn cancel_queued(&self) {
        self.generation
            .send_modify(|current| *current = current.wrapping_add(1));
    }

    pub fn version(&self) -> u64 {
        *self.generation.borrow()
    }

    pub fn schedule(&self, urls: Vec<(String, u32)>, images: Arc<ImageCache>, runtime: &Handle) {
        self.schedule_images(urls, images, runtime, None);
    }

    pub fn schedule_preview(
        &self,
        version: u64,
        urls: Vec<(String, u32)>,
        images: Arc<ImageCache>,
        runtime: &Handle,
    ) {
        self.schedule_images(urls, images, runtime, Some(version));
    }

    fn schedule_images(
        &self,
        urls: Vec<(String, u32)>,
        images: Arc<ImageCache>,
        runtime: &Handle,
        expected: Option<u64>,
    ) {
        self.schedule_with(
            urls,
            runtime,
            move |(url, size)| {
                let images = images.clone();
                async move {
                    if let Err(request) = images.get_or_claim_sized(&url, size) {
                        images.fetch_and_store_sized(request).await;
                    }
                }
            },
            expected,
        );
    }

    fn schedule_with<T: Clone + Send + Sync + 'static, F, Fut>(
        &self,
        urls: Vec<T>,
        runtime: &Handle,
        load: F,
        expected: Option<u64>,
    ) where
        F: Fn(T) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        // Subscribe before replacement, so a newer target cannot be missed
        // between choosing the generation and polling the first permit.
        let mut changes = self.generation.subscribe();
        let mut generation = 0;
        if !self.generation.send_if_modified(|current| {
            if expected.is_some_and(|version| version != *current) {
                return false;
            }
            generation = current.wrapping_add(1);
            *current = generation;
            true
        }) || *changes.borrow_and_update() != generation
        {
            return;
        }
        let urls = Arc::new(urls);
        let load = Arc::new(load);
        for worker in 0..PREFETCH_CONCURRENCY.min(urls.len()) {
            let slots = self.slots.clone();
            let mut changes = changes.clone();
            let urls = urls.clone();
            let load = load.clone();
            runtime.spawn(async move {
                for url in urls.iter().skip(worker).step_by(PREFETCH_CONCURRENCY) {
                    let Ok(_permit) = (tokio::select! {
                        biased;
                        _ = changes.changed() => return,
                        permit = slots.acquire() => permit,
                    }) else {
                        return;
                    };
                    if *changes.borrow() != generation {
                        return;
                    }
                    // Finish started work: a prefetched image may now be visible.
                    // Only obsolete queued work is discarded on scroll/navigation.
                    load(url.clone()).await;
                }
            });
        }
    }
}

pub fn lookahead_range(
    visible: Range<usize>,
    columns: usize,
    count: usize,
    forward: bool,
) -> Range<usize> {
    if visible.is_empty() {
        return 0..0;
    }
    let rows = columns.saturating_mul(2);
    if forward {
        let start = visible.end.min(count);
        start..start.saturating_add(rows).min(count)
    } else {
        let end = visible.start.min(count);
        end.saturating_sub(rows)..end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookahead_stays_near_the_viewport_and_follows_scroll_direction() {
        assert_eq!(lookahead_range(0..15, 5, 50_000, true), 15..25);
        assert_eq!(lookahead_range(100..115, 5, 50_000, true), 115..125);
        assert_eq!(lookahead_range(100..115, 5, 50_000, false), 90..100);
        assert_eq!(lookahead_range(0..15, 5, 15, true), 15..15);
        assert_eq!(lookahead_range(0..15, 5, 15, false), 0..0);
        assert_eq!(lookahead_range(0..0, 5, 50_000, true), 0..0);
    }

    #[tokio::test]
    async fn obsolete_artwork_waits_release_their_targets_while_all_permits_are_busy() {
        let queue = ArtworkPrefetcher::default();
        let _busy = queue
            .slots
            .acquire_many(PREFETCH_CONCURRENCY as u32)
            .await
            .unwrap();
        let target = Arc::new(());
        let observer = Arc::downgrade(&target);
        queue.schedule_with(
            vec![target],
            &Handle::current(),
            |_| async { panic!("obsolete fetch") },
            None,
        );
        tokio::task::yield_now().await;
        assert!(observer.upgrade().is_some());
        queue.cancel_queued();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while observer.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("obsolete waiter should not require a permit to exit");
    }

    #[tokio::test]
    async fn replacing_targets_discards_stale_queue_but_finishes_started_images() {
        let queue = ArtworkPrefetcher::default();
        let gate = Arc::new(Semaphore::new(0));
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let loader = {
            let gate = gate.clone();
            move |url: String| {
                let gate = gate.clone();
                let sent = sent.clone();
                async move {
                    sent.send((url.clone(), "started")).unwrap();
                    gate.acquire().await.unwrap().forget();
                    sent.send((url, "finished")).unwrap();
                }
            }
        };
        let runtime = Handle::current();
        queue.schedule_with(
            ["a", "b", "c", "stale-d", "stale-e", "stale-f"]
                .map(str::to_string)
                .to_vec(),
            &runtime,
            loader.clone(),
            None,
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            for _ in 0..3 {
                assert_eq!(received.recv().await.unwrap().1, "started");
            }
        })
        .await
        .expect("three artwork workers should start");
        queue.schedule_with(
            vec!["new-x".into(), "new-y".into()],
            &runtime,
            loader.clone(),
            None,
        );
        queue.schedule_with(vec!["late-preview".into()], &runtime, loader, Some(0));
        tokio::task::yield_now().await;
        assert!(
            received.try_recv().is_err(),
            "speculative requests share a global three-slot limit"
        );
        gate.add_permits(5);
        let mut finished = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while finished.len() < 5 {
                let (url, stage) = received.recv().await.unwrap();
                assert!(!url.starts_with("stale"));
                if stage == "finished" {
                    finished.push(url);
                }
            }
        })
        .await
        .unwrap();
        finished.sort();
        assert_eq!(finished, ["a", "b", "c", "new-x", "new-y"]);
    }
}
