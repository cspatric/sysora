use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync + fmt::Debug {
    fn now_ms(&self) -> u64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OffsetClock {
    offset_ms: i64,
}

impl OffsetClock {
    #[must_use]
    pub fn new(offset_ms: i64) -> Self {
        Self { offset_ms }
    }
}

impl Clock for OffsetClock {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms().saturating_add_signed(self.offset_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, OffsetClock, SystemClock};

    #[test]
    fn the_system_clock_is_after_2020() {
        assert!(SystemClock.now_ms() > 1_577_836_800_000);
    }

    #[test]
    fn an_offset_clock_shifts_in_both_directions() {
        let base = SystemClock.now_ms();
        let ahead = OffsetClock::new(3_600_000).now_ms();
        let behind = OffsetClock::new(-3_600_000).now_ms();
        assert!(ahead >= base + 3_599_000);
        assert!(behind + 3_599_000 <= base + 1_000);
    }

    #[test]
    fn a_large_negative_offset_saturates_at_zero() {
        assert_eq!(OffsetClock::new(i64::MIN).now_ms(), 0);
    }
}
