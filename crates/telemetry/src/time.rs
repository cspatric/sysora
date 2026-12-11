use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Timestamp(u64);

impl Timestamp {
    pub const EPOCH: Self = Self(0);

    pub const fn from_unix_millis(millis: u64) -> Self {
        Self(millis)
    }

    pub const fn as_unix_millis(self) -> u64 {
        self.0
    }

    pub fn now() -> Self {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self(millis_of(elapsed))
    }

    #[must_use]
    pub fn saturating_add(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(millis_of(duration)))
    }

    #[must_use]
    pub fn saturating_sub(self, duration: Duration) -> Self {
        Self(self.0.saturating_sub(millis_of(duration)))
    }

    pub fn duration_since(self, earlier: Self) -> Duration {
        Duration::from_millis(self.0.saturating_sub(earlier.0))
    }

    pub fn seconds_since(self, earlier: Self) -> f64 {
        self.duration_since(earlier).as_secs_f64()
    }
}

fn millis_of(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Timestamp;

    #[test]
    fn round_trips_unix_millis() {
        assert_eq!(
            Timestamp::from_unix_millis(1_700_000_000_123).as_unix_millis(),
            1_700_000_000_123
        );
    }

    #[test]
    fn subtraction_saturates_at_the_epoch() {
        let early = Timestamp::from_unix_millis(500);
        assert_eq!(early.saturating_sub(Duration::from_secs(10)), Timestamp::EPOCH);
    }

    #[test]
    fn addition_saturates_at_the_maximum() {
        let late = Timestamp::from_unix_millis(u64::MAX - 1);
        assert_eq!(late.saturating_add(Duration::from_secs(10)).as_unix_millis(), u64::MAX);
    }

    #[test]
    fn duration_since_never_goes_negative() {
        let earlier = Timestamp::from_unix_millis(2_000);
        let later = Timestamp::from_unix_millis(5_500);
        assert_eq!(later.duration_since(earlier), Duration::from_millis(3_500));
        assert_eq!(earlier.duration_since(later), Duration::ZERO);
    }

    #[test]
    fn seconds_since_is_fractional() {
        let earlier = Timestamp::from_unix_millis(1_000);
        let later = Timestamp::from_unix_millis(1_250);
        assert!((later.seconds_since(earlier) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn now_is_after_the_year_2023() {
        assert!(Timestamp::now().as_unix_millis() > 1_700_000_000_000);
    }

    #[test]
    fn serializes_as_a_plain_number() {
        assert_eq!(serde_json::to_string(&Timestamp::from_unix_millis(7)).unwrap(), "7");
    }

    #[test]
    fn deserializes_from_a_plain_number() {
        let parsed: Timestamp = serde_json::from_str("1700000000123").unwrap();
        assert_eq!(parsed, Timestamp::from_unix_millis(1_700_000_000_123));
    }
}
