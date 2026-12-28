use std::fmt;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysora_telemetry::Timestamp;
use thiserror::Error;

pub const MAX_ATTEMPTS: u32 = 5;
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(120);
const LONGEST_BACKOFF: Duration = Duration::from_secs(300);

pub trait Clock: Send + Sync + fmt::Debug {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
    fn wall(&self) -> Timestamp;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }

    fn wall(&self) -> Timestamp {
        Timestamp::now()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum RetryError {
    #[error("the number of attempts must be between 1 and {MAX_ATTEMPTS}")]
    Attempts,
    #[error("the first backoff must be above zero and not longer than the largest one")]
    Backoff,
    #[error("the largest backoff cannot be longer than five minutes")]
    TooLong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    max_attempts: u32,
    initial_backoff: Duration,
    max_backoff: Duration,
}

impl RetryPolicy {
    pub fn new(
        max_attempts: u32,
        initial_backoff: Duration,
        max_backoff: Duration,
    ) -> Result<Self, RetryError> {
        if !(1..=MAX_ATTEMPTS).contains(&max_attempts) {
            return Err(RetryError::Attempts);
        }
        if initial_backoff.is_zero() || initial_backoff > max_backoff {
            return Err(RetryError::Backoff);
        }
        if max_backoff > LONGEST_BACKOFF {
            return Err(RetryError::TooLong);
        }
        Ok(Self { max_attempts, initial_backoff, max_backoff })
    }

    pub fn none() -> Self {
        Self {
            max_attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(1),
        }
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    pub fn initial_backoff(&self) -> Duration {
        self.initial_backoff
    }

    pub fn max_backoff(&self) -> Duration {
        self.max_backoff
    }

    pub fn ceiling(&self, failures: u32) -> Duration {
        let shift = failures.saturating_sub(1).min(20);
        let scaled = self.initial_backoff.saturating_mul(1_u32 << shift);
        scaled.min(self.max_backoff)
    }

    pub fn backoff(
        &self,
        failures: u32,
        jitter: &mut Jitter,
        retry_after: Option<Duration>,
    ) -> Duration {
        let ceiling = self.ceiling(failures);
        let floor = ceiling / 2;
        let spread = u64::try_from(ceiling.saturating_sub(floor).as_nanos()).unwrap_or(u64::MAX);
        let delay = floor + Duration::from_nanos(jitter.below(spread.saturating_add(1)));
        match retry_after {
            Some(requested) => delay.max(requested.min(MAX_RETRY_AFTER)),
            None => delay,
        }
    }

    pub fn worst_case(&self, timeout: Duration) -> Duration {
        let attempts = self.max_attempts;
        let waits: Duration =
            (1..attempts).map(|failure| self.max_backoff.max(self.ceiling(failure))).sum();
        timeout.saturating_mul(attempts).saturating_add(waits)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(8),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Jitter {
    state: u64,
}

impl Jitter {
    pub fn seeded(seed: u64) -> Self {
        Self { state: seed | 1 }
    }

    pub fn from_clock() -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let mixed = u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or_default();
        let marker = 0_u8;
        let address = u64::try_from(std::ptr::from_ref(&marker).addr()).unwrap_or_default();
        Self::seeded(mixed ^ address.rotate_left(32) ^ u64::from(std::process::id()))
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        if bound == 0 { 0 } else { self.state.wrapping_mul(0x2545_f491_4f6c_dd1d) % bound }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Jitter, MAX_RETRY_AFTER, RetryError, RetryPolicy};

    fn policy() -> RetryPolicy {
        RetryPolicy::new(4, Duration::from_millis(100), Duration::from_millis(1000)).unwrap()
    }

    #[test]
    fn a_policy_is_validated() {
        assert_eq!(
            RetryPolicy::new(0, Duration::from_millis(1), Duration::from_millis(2)),
            Err(RetryError::Attempts)
        );
        assert_eq!(
            RetryPolicy::new(6, Duration::from_millis(1), Duration::from_millis(2)),
            Err(RetryError::Attempts)
        );
        assert_eq!(
            RetryPolicy::new(2, Duration::ZERO, Duration::from_millis(2)),
            Err(RetryError::Backoff)
        );
        assert_eq!(
            RetryPolicy::new(2, Duration::from_millis(3), Duration::from_millis(2)),
            Err(RetryError::Backoff)
        );
        assert_eq!(
            RetryPolicy::new(2, Duration::from_secs(1), Duration::from_secs(301)),
            Err(RetryError::TooLong)
        );
        assert_eq!(RetryPolicy::none().max_attempts(), 1);
    }

    #[test]
    fn the_ceiling_doubles_and_stops_at_the_largest_backoff() {
        let policy = policy();
        let ceilings: Vec<u128> =
            (1..=6).map(|failure| policy.ceiling(failure).as_millis()).collect();
        assert_eq!(ceilings, [100, 200, 400, 800, 1000, 1000]);
        assert_eq!(policy.ceiling(u32::MAX), Duration::from_millis(1000));
    }

    #[test]
    fn the_delay_always_sits_between_half_the_ceiling_and_the_ceiling() {
        let policy = policy();
        let mut jitter = Jitter::seeded(42);
        for failure in 1..=8 {
            let ceiling = policy.ceiling(failure);
            for _ in 0..500 {
                let delay = policy.backoff(failure, &mut jitter, None);
                assert!(delay >= ceiling / 2 && delay <= ceiling, "{failure}: {delay:?}");
            }
        }
    }

    #[test]
    fn the_delay_is_actually_spread() {
        let policy = policy();
        let mut jitter = Jitter::seeded(7);
        let delays: std::collections::BTreeSet<u128> =
            (0..200).map(|_| policy.backoff(3, &mut jitter, None).as_nanos()).collect();
        assert!(delays.len() > 100, "{}", delays.len());
    }

    #[test]
    fn a_retry_after_from_the_endpoint_raises_the_delay_but_stays_bounded() {
        let policy = policy();
        let mut jitter = Jitter::seeded(1);
        let asked = policy.backoff(1, &mut jitter, Some(Duration::from_secs(7)));
        assert_eq!(asked, Duration::from_secs(7));
        let absurd = policy.backoff(1, &mut jitter, Some(Duration::from_secs(86_400)));
        assert_eq!(absurd, MAX_RETRY_AFTER);
        let small = policy.backoff(1, &mut jitter, Some(Duration::from_millis(1)));
        assert!(small >= Duration::from_millis(50));
    }

    #[test]
    fn the_worst_case_adds_every_timeout_and_every_wait() {
        let policy = policy();
        let worst = policy.worst_case(Duration::from_secs(10));
        assert_eq!(worst, Duration::from_secs(40) + Duration::from_secs(3));
        assert_eq!(
            RetryPolicy::none().worst_case(Duration::from_secs(10)),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn the_same_seed_gives_the_same_sequence_and_a_zero_bound_is_safe() {
        let mut one = Jitter::seeded(99);
        let mut two = Jitter::seeded(99);
        assert!((0..20).all(|_| one.below(1000) == two.below(1000)));
        assert_eq!(Jitter::seeded(0).below(0), 0);
        assert!(Jitter::from_clock().below(10) < 10);
    }
}
