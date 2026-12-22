use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

const MAX_DOUBLINGS: u32 = 20;

pub(crate) fn random_seed() -> u64 {
    RandomState::new().build_hasher().finish() | 1
}

#[derive(Debug, Clone)]
pub struct Backoff {
    min: Duration,
    max: Duration,
    failures: u32,
    state: u64,
}

impl Backoff {
    #[must_use]
    pub fn new(min: Duration, max: Duration) -> Self {
        Self::with_seed(min, max, random_seed())
    }

    #[must_use]
    pub fn with_seed(min: Duration, max: Duration, seed: u64) -> Self {
        Self { min, max: max.max(min), failures: 0, state: seed | 1 }
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn ceiling(&self) -> Duration {
        let factor = 1_u32 << self.failures.min(MAX_DOUBLINGS);
        self.min.saturating_mul(factor).min(self.max)
    }

    pub fn failure(&mut self) -> Duration {
        let ceiling = self.ceiling();
        self.failures = self.failures.saturating_add(1);
        self.jitter(ceiling)
    }

    pub fn spread(&mut self, base: Duration) -> Duration {
        let span = u64::try_from((base / 2).as_millis()).unwrap_or(u64::MAX);
        base + Duration::from_millis(self.next_random() % span.saturating_add(1))
    }

    pub fn maximum(&mut self) -> Duration {
        self.failures = self.failures.saturating_add(1);
        self.jitter(self.max)
    }

    fn jitter(&mut self, ceiling: Duration) -> Duration {
        let floor = ceiling / 2;
        let span = u64::try_from(ceiling.saturating_sub(floor).as_millis()).unwrap_or(u64::MAX);
        floor + Duration::from_millis(self.next_random() % span.saturating_add(1))
    }

    fn next_random(&mut self) -> u64 {
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.state = value;
        value.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Backoff;

    fn backoff(seed: u64) -> Backoff {
        Backoff::with_seed(Duration::from_secs(1), Duration::from_secs(60), seed)
    }

    #[test]
    fn the_ceiling_doubles_until_the_maximum() {
        let mut backoff = backoff(1);
        let mut ceilings = Vec::new();
        for _ in 0..9 {
            ceilings.push(backoff.ceiling().as_secs());
            backoff.failure();
        }
        assert_eq!(ceilings, vec![1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn every_delay_lies_between_half_the_ceiling_and_the_ceiling() {
        for seed in 1..200 {
            let mut backoff = backoff(seed);
            for _ in 0..40 {
                let ceiling = backoff.ceiling();
                let delay = backoff.failure();
                assert!(delay >= ceiling / 2, "{delay:?} < half of {ceiling:?}");
                assert!(delay <= ceiling, "{delay:?} > {ceiling:?}");
                assert!(delay <= Duration::from_secs(60));
            }
        }
    }

    #[test]
    fn jitter_actually_varies_the_delay() {
        let delays: std::collections::BTreeSet<u128> = (1..50)
            .map(|seed| {
                let mut backoff = backoff(seed);
                for _ in 0..4 {
                    backoff.failure();
                }
                backoff.failure().as_millis()
            })
            .collect();
        assert!(delays.len() > 10, "{delays:?}");
    }

    #[test]
    fn a_success_starts_the_schedule_over() {
        let mut backoff = backoff(7);
        for _ in 0..10 {
            backoff.failure();
        }
        assert_eq!(backoff.ceiling(), Duration::from_secs(60));
        backoff.reset();
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.ceiling(), Duration::from_secs(1));
    }

    #[test]
    fn many_failures_never_overflow() {
        let mut backoff = backoff(3);
        for _ in 0..1000 {
            let delay = backoff.failure();
            assert!(delay <= Duration::from_secs(60));
        }
        assert!(backoff.maximum() <= Duration::from_secs(60));
    }

    #[test]
    fn spreading_adds_up_to_half_the_base_and_never_changes_the_schedule() {
        let mut backoff = backoff(11);
        for _ in 0..200 {
            let spread = backoff.spread(Duration::from_secs(10));
            assert!(spread >= Duration::from_secs(10));
            assert!(spread <= Duration::from_secs(15));
        }
        assert_eq!(backoff.failures(), 0);
    }

    #[test]
    fn a_maximum_below_the_minimum_is_raised_to_it() {
        let mut backoff = Backoff::with_seed(Duration::from_secs(5), Duration::from_secs(1), 9);
        assert_eq!(backoff.ceiling(), Duration::from_secs(5));
        assert!(backoff.failure() <= Duration::from_secs(5));
    }
}
