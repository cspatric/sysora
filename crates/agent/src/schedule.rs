use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Schedule {
    interval: Duration,
    next: Instant,
}

impl Schedule {
    pub(crate) fn new(start: Instant, interval: Duration) -> Self {
        Self { interval, next: start }
    }

    pub(crate) fn due_in(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    pub(crate) fn advance(&mut self, now: Instant) -> bool {
        let following = self.next + self.interval;
        if following <= now {
            self.next = now + self.interval;
            true
        } else {
            self.next = following;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::Schedule;

    const INTERVAL: Duration = Duration::from_secs(10);

    #[test]
    fn the_first_round_is_due_immediately() {
        let start = Instant::now();
        let schedule = Schedule::new(start, INTERVAL);
        assert_eq!(schedule.due_in(start), Duration::ZERO);
    }

    #[test]
    fn rounds_keep_a_fixed_cadence_regardless_of_how_long_they_take() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start, INTERVAL);
        let finished = start + Duration::from_secs(3);
        assert!(!schedule.advance(finished));
        assert_eq!(schedule.due_in(finished), Duration::from_secs(7));
        let finished = start + Duration::from_secs(10) + Duration::from_millis(40);
        assert!(!schedule.advance(finished));
        assert_eq!(schedule.due_in(finished), Duration::from_millis(9_960));
    }

    #[test]
    fn an_overrun_skips_the_missed_rounds_instead_of_bursting() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start, INTERVAL);
        let finished = start + Duration::from_secs(35);
        assert!(schedule.advance(finished));
        assert_eq!(schedule.due_in(finished), INTERVAL);
    }

    #[test]
    fn finishing_exactly_on_the_next_deadline_counts_as_an_overrun() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start, INTERVAL);
        assert!(schedule.advance(start + INTERVAL));
    }
}
