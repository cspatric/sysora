use std::fmt;
use std::time::Duration;

use sysora_telemetry::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freshness {
    pub now: Timestamp,
    pub max_age: Duration,
}

impl Freshness {
    pub const fn new(now: Timestamp, max_age: Duration) -> Self {
        Self { now, max_age }
    }

    pub fn is_stale(&self, latest: Timestamp) -> bool {
        self.now.duration_since(latest) > self.max_age
    }

    #[must_use]
    pub fn allowing(self, period: Duration) -> Self {
        let allowed = period + period / 2;
        Self { now: self.now, max_age: self.max_age.max(allowed) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Stale { since: Timestamp },
    NoTimeSpan,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stale { since } => {
                write!(formatter, "no new point since {} ms", since.as_unix_millis())
            }
            Self::NoTimeSpan => formatter.write_str("the points do not span any time"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Observed<T> {
    Ready(T),
    Insufficient { have: usize, need: usize },
    Unavailable(Unavailable),
}

impl<T> Observed<T> {
    pub fn ready(self) -> Option<T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    pub fn map<U>(self, convert: impl FnOnce(T) -> U) -> Observed<U> {
        match self {
            Self::Ready(value) => Observed::Ready(convert(value)),
            Self::Insufficient { have, need } => Observed::Insufficient { have, need },
            Self::Unavailable(reason) => Observed::Unavailable(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{Freshness, Observed, Unavailable};

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    #[test]
    fn a_point_is_stale_only_beyond_the_maximum_age() {
        let freshness = Freshness::new(at(100), Duration::from_secs(30));
        assert!(!freshness.is_stale(at(70)));
        assert!(freshness.is_stale(at(69)));
    }

    #[test]
    fn a_period_widens_the_age_a_point_may_have_to_one_and_a_half_periods() {
        let freshness =
            Freshness::new(at(100), Duration::from_secs(15)).allowing(Duration::from_secs(60));
        assert!(!freshness.is_stale(at(10)));
        assert!(freshness.is_stale(at(9)));
    }

    #[test]
    fn a_period_never_narrows_the_age_a_point_may_have() {
        let freshness =
            Freshness::new(at(100), Duration::from_secs(30)).allowing(Duration::from_secs(10));
        assert_eq!(freshness.max_age, Duration::from_secs(30));
        let unchanged = Freshness::new(at(100), Duration::from_secs(30)).allowing(Duration::ZERO);
        assert_eq!(unchanged.max_age, Duration::from_secs(30));
    }

    #[test]
    fn a_point_from_the_future_is_not_stale() {
        let freshness = Freshness::new(at(100), Duration::from_secs(30));
        assert!(!freshness.is_stale(at(150)));
    }

    #[test]
    fn mapping_keeps_the_state_of_an_input_that_is_not_ready() {
        let ready: Observed<u32> = Observed::Ready(2);
        assert_eq!(ready.map(|value| value * 2), Observed::Ready(4));
        let short: Observed<u32> = Observed::Insufficient { have: 1, need: 3 };
        assert_eq!(short.map(|value| value * 2), Observed::Insufficient { have: 1, need: 3 });
        let gone: Observed<u32> = Observed::Unavailable(Unavailable::NoTimeSpan);
        assert!(!gone.map(|value| value * 2).is_ready());
    }

    #[test]
    fn only_a_ready_value_can_be_taken() {
        assert_eq!(Observed::Ready(7).ready(), Some(7));
        assert_eq!(Observed::<u32>::Insufficient { have: 0, need: 1 }.ready(), None);
    }

    #[test]
    fn reasons_read_as_sentences() {
        assert_eq!(Unavailable::NoTimeSpan.to_string(), "the points do not span any time");
        assert_eq!(Unavailable::Stale { since: at(3) }.to_string(), "no new point since 3000 ms");
    }
}
