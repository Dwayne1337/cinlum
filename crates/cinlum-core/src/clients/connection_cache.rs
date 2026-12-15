use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard};

const MAX_RETAINED_CHECKS: usize = 64;
type CheckResult = Option<(Instant, Option<String>)>;
type Check = Arc<AsyncMutex<CheckResult>>;

pub(super) fn freshness(url: &Option<String>) -> Duration {
    Duration::from_secs(if url.is_some() { 15 } else { 1 })
}

/// Keeps active checks shared while bounding retained server/credential keys.
/// Active leases are exempt from eviction, so concurrent callers still wait on
/// one probe. Completion and cancellation both release the lease and trim keys.
#[derive(Default)]
pub(super) struct ConnectionCache {
    checks: Mutex<HashMap<String, Check>>,
}

impl ConnectionCache {
    pub(super) fn get(&self, key: String) -> ConnectionLease<'_> {
        let mut checks = self.checks.lock().unwrap();
        trim(&mut checks);
        let check = checks
            .entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
            .clone();
        ConnectionLease {
            cache: self,
            check: Some(check),
        }
    }
}

pub(super) struct ConnectionLease<'a> {
    cache: &'a ConnectionCache,
    check: Option<Check>,
}

impl ConnectionLease<'_> {
    pub(super) async fn lock(&self) -> MutexGuard<'_, CheckResult> {
        self.check
            .as_ref()
            .expect("live connection lease")
            .lock()
            .await
    }
}

impl Drop for ConnectionLease<'_> {
    fn drop(&mut self) {
        // Release our Arc before trimming, making a completed or cancelled last
        // owner eligible for eviction. No map lock spans an async operation.
        self.check.take();
        trim(&mut self.cache.checks.lock().unwrap());
    }
}

fn trim(checks: &mut HashMap<String, Check>) {
    let now = Instant::now();
    checks.retain(|_, check| {
        if Arc::strong_count(check) > 1 {
            return true;
        }
        check.try_lock().is_ok_and(|value| {
            value.as_ref().is_some_and(|(checked, url)| {
                now.saturating_duration_since(*checked) < freshness(url)
            })
        })
    });
    while checks.len() > MAX_RETAINED_CHECKS {
        let oldest = checks
            .iter()
            .filter(|(_, check)| Arc::strong_count(check) == 1)
            .filter_map(|(key, check)| {
                check
                    .try_lock()
                    .ok()?
                    .as_ref()
                    .map(|(checked, _)| (key, *checked))
            })
            .min_by_key(|(_, checked)| *checked)
            .map(|(key, _)| key.clone());
        let Some(oldest) = oldest else { break };
        checks.remove(&oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete(lease: &ConnectionLease<'_>, checked: Instant, url: Option<String>) {
        *lease.check.as_ref().unwrap().try_lock().unwrap() = Some((checked, url));
    }

    #[test]
    fn changing_credentials_retains_only_a_bounded_set_of_completed_checks() {
        let cache = ConnectionCache::default();
        let first = cache.get("first-credential".into());
        let first_weak = Arc::downgrade(first.check.as_ref().unwrap());
        complete(
            &first,
            Instant::now() - Duration::from_secs(1),
            Some("http://server".into()),
        );
        drop(first);
        for id in 0..MAX_RETAINED_CHECKS * 4 {
            let lease = cache.get(format!("credential-{id}"));
            complete(&lease, Instant::now(), Some("http://server".into()));
        }
        assert_eq!(cache.checks.lock().unwrap().len(), MAX_RETAINED_CHECKS);
        assert!(first_weak.upgrade().is_none());
    }

    #[test]
    fn expired_checks_and_cancelled_empty_slots_release_their_keys() {
        let cache = ConnectionCache::default();
        for url in [None, Some("http://server".into())] {
            let lease = cache.get("expired".into());
            let weak = Arc::downgrade(lease.check.as_ref().unwrap());
            complete(
                &lease,
                Instant::now() - freshness(&url) - Duration::from_secs(1),
                url,
            );
            drop(lease);
            assert!(weak.upgrade().is_none());
        }
        let lease = cache.get("cancelled".into());
        let weak = Arc::downgrade(lease.check.as_ref().unwrap());
        drop(lease);
        assert!(weak.upgrade().is_none());
        assert!(cache.checks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn capacity_pressure_preserves_in_flight_sharing_and_releases_cancelled_probes() {
        let cache = ConnectionCache::default();
        let leases: Vec<_> = (0..MAX_RETAINED_CHECKS * 2)
            .map(|id| cache.get(id.to_string()))
            .collect();
        let joined = cache.get("0".into());
        assert!(Arc::ptr_eq(
            leases[0].check.as_ref().unwrap(),
            joined.check.as_ref().unwrap()
        ));
        {
            let mut in_flight = leases[0].lock().await;
            let waiting = joined.lock();
            tokio::pin!(waiting);
            assert!(
                tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                    .await
                    .is_err()
            );
            *in_flight = Some((Instant::now(), Some("http://shared-result".into())));
            drop(in_flight);
            assert_eq!(
                waiting.await.as_ref().unwrap().1.as_deref(),
                Some("http://shared-result")
            );
        }
        drop(joined);
        drop(leases);
        assert!(cache.checks.lock().unwrap().is_empty());
    }
}
