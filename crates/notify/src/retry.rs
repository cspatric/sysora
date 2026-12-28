use std::hash::{BuildHasher, RandomState};
use std::time::Duration;

pub(crate) const MAX_BACKOFF: Duration = Duration::from_secs(60);
const MAX_DOUBLINGS: u32 = 10;

pub(crate) fn unit_random() -> f64 {
    let bits = RandomState::new().hash_one(0_u8);
    let high = u32::try_from(bits >> 32).unwrap_or(u32::MAX);
    f64::from(high) / f64::from(u32::MAX)
}

pub(crate) fn backoff(
    initial: Duration,
    attempt: u32,
    jitter: f64,
    server_hint: Option<Duration>,
) -> Duration {
    let base = initial.saturating_mul(1_u32 << attempt.min(MAX_DOUBLINGS)).min(MAX_BACKOFF);
    let factor = if jitter.is_finite() { 0.5 + jitter.clamp(0.0, 1.0) } else { 1.0 };
    let spread = Duration::try_from_secs_f64(base.as_secs_f64() * factor).unwrap_or(base);
    server_hint.map_or(spread, |hint| spread.max(hint.min(MAX_BACKOFF)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{MAX_BACKOFF, backoff, unit_random};

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn the_wait_doubles_with_each_attempt_inside_the_jitter_band() {
        for attempt in 0..5 {
            let nominal = SECOND * (1 << attempt);
            let low = backoff(SECOND, attempt, 0.0, None);
            let high = backoff(SECOND, attempt, 1.0, None);
            assert_eq!(low, nominal / 2, "attempt {attempt}");
            assert_eq!(high, nominal + nominal / 2, "attempt {attempt}");
            let middle = backoff(SECOND, attempt, 0.5, None);
            assert_eq!(middle, nominal);
        }
    }

    #[test]
    fn the_wait_is_capped_whatever_the_attempt_or_the_initial_value() {
        assert!(backoff(SECOND, 40, 1.0, None) <= MAX_BACKOFF + MAX_BACKOFF / 2);
        assert!(backoff(Duration::from_secs(30), 10, 1.0, None) <= MAX_BACKOFF + MAX_BACKOFF / 2);
        assert_eq!(backoff(Duration::ZERO, 3, 0.5, None), Duration::ZERO);
    }

    #[test]
    fn a_server_hint_raises_the_wait_but_is_capped_too() {
        assert_eq!(backoff(SECOND, 0, 0.5, Some(Duration::from_secs(7))), Duration::from_secs(7));
        assert_eq!(backoff(SECOND, 0, 0.5, Some(Duration::from_secs(900))), MAX_BACKOFF);
        assert_eq!(backoff(SECOND, 2, 0.5, Some(Duration::from_secs(1))), Duration::from_secs(4));
    }

    #[test]
    fn a_bad_jitter_value_falls_back_to_the_nominal_wait() {
        assert_eq!(backoff(SECOND, 1, f64::NAN, None), SECOND * 2);
        assert_eq!(backoff(SECOND, 1, f64::INFINITY, None), SECOND * 2);
        assert_eq!(backoff(SECOND, 1, -5.0, None), SECOND);
        assert_eq!(backoff(SECOND, 1, 9.0, None), SECOND * 3);
    }

    #[test]
    fn the_random_unit_stays_in_range_and_varies() {
        let samples: Vec<f64> = (0..64).map(|_| unit_random()).collect();
        assert!(samples.iter().all(|value| (0.0..=1.0).contains(value)));
        assert!(samples.iter().any(|value| (value - samples[0]).abs() > f64::EPSILON));
    }
}
