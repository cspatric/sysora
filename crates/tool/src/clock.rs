use std::sync::atomic::{AtomicU64, Ordering};

use sysora_telemetry::Timestamp;

pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
}

#[derive(Debug, Default)]
pub struct ManualClock {
    millis: AtomicU64,
}

impl ManualClock {
    pub const fn new(millis: u64) -> Self {
        Self { millis: AtomicU64::new(millis) }
    }

    pub fn set(&self, millis: u64) {
        self.millis.store(millis, Ordering::SeqCst);
    }

    pub fn advance(&self, millis: u64) {
        self.millis.fetch_add(millis, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_millis(self.millis.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, ManualClock, SystemClock};

    #[test]
    fn a_manual_clock_moves_only_when_told_to() {
        let clock = ManualClock::new(1_000);
        assert_eq!(clock.now().as_unix_millis(), 1_000);
        clock.advance(250);
        assert_eq!(clock.now().as_unix_millis(), 1_250);
        clock.set(5);
        assert_eq!(clock.now().as_unix_millis(), 5);
    }

    #[test]
    fn the_system_clock_reports_a_recent_time() {
        assert!(SystemClock.now().as_unix_millis() > 1_600_000_000_000);
    }
}
