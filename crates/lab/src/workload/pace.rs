use std::thread;
use std::time::{Duration, Instant};

pub const MAXIMUM_SECONDS: u64 = 7200;

#[derive(Clone, Copy, Debug)]
pub struct Deadline {
    end: Instant,
}

impl Deadline {
    pub fn after(seconds: u64) -> Self {
        Self { end: Instant::now() + Duration::from_secs(seconds.min(MAXIMUM_SECONDS)) }
    }

    pub fn expired(self) -> bool {
        Instant::now() >= self.end
    }

    pub fn remaining(self) -> Duration {
        self.end.saturating_duration_since(Instant::now())
    }

    pub fn sleep(self, step: Duration) {
        thread::sleep(step.min(self.remaining()));
    }

    pub fn hold(self) {
        while !self.expired() {
            self.sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Deadline, MAXIMUM_SECONDS};

    #[test]
    fn a_deadline_expires_and_sleep_never_passes_it() {
        let deadline = Deadline::after(0);
        assert!(deadline.expired());
        deadline.sleep(Duration::from_secs(5));
        assert_eq!(deadline.remaining(), Duration::ZERO);
    }

    #[test]
    fn a_deadline_is_bounded() {
        let deadline = Deadline::after(u64::MAX);
        assert!(deadline.remaining() <= Duration::from_secs(MAXIMUM_SECONDS));
        assert!(!deadline.expired());
    }
}
