use std::collections::BTreeMap;
use std::sync::Mutex;

pub struct RateLimiter {
    buckets: Mutex<BTreeMap<String, (f64, u64)>>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    pub fn new() -> Self {
        Self { buckets: Mutex::new(BTreeMap::new()) }
    }

    pub fn allow(&self, client: &str, per_minute: u32, now_ms: u64) -> bool {
        let Ok(mut buckets) = self.buckets.lock() else {
            return false;
        };
        let capacity = f64::from(per_minute);
        let bucket = buckets.entry(client.to_owned()).or_insert((capacity, now_ms));
        let elapsed = f64::from(
            u32::try_from(now_ms.saturating_sub(bucket.1).min(u64::from(u32::MAX)))
                .unwrap_or(u32::MAX),
        );
        bucket.0 = (bucket.0 + elapsed * capacity / 60_000.0).min(capacity);
        bucket.1 = now_ms;
        if bucket.0 >= 1.0 {
            bucket.0 -= 1.0;
            true
        } else {
            false
        }
    }
}

opaque_debug!(RateLimiter);

#[cfg(test)]
mod tests {
    use super::RateLimiter;

    #[test]
    fn a_client_gets_its_quota_then_refills_over_time_and_clients_are_independent() {
        let limiter = RateLimiter::new();
        let allowed = (0..10).filter(|_| limiter.allow("a", 3, 0)).count();
        assert_eq!(allowed, 3);
        assert!(limiter.allow("b", 3, 0));
        assert!(!limiter.allow("a", 3, 5_000));
        assert!(limiter.allow("a", 3, 20_000));
        assert!(!limiter.allow("a", 3, 20_001));
        let steady =
            (0..10).filter(|index| limiter.allow("c", 60, 1_000_000 + index * 1_000)).count();
        assert_eq!(steady, 10);
    }
}
