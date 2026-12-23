use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub(crate) const WINDOW: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(crate) struct RateWindow {
    limit: usize,
    span: Duration,
    admitted: VecDeque<Instant>,
}

impl RateWindow {
    pub(crate) fn new(limit: u32, span: Duration) -> Self {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        Self { limit, span, admitted: VecDeque::new() }
    }

    pub(crate) fn admit(&mut self, now: Instant) -> bool {
        while self
            .admitted
            .front()
            .is_some_and(|oldest| now.saturating_duration_since(*oldest) >= self.span)
        {
            self.admitted.pop_front();
        }
        if self.admitted.len() >= self.limit {
            return false;
        }
        self.admitted.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::RateWindow;

    #[test]
    fn a_window_admits_its_limit_and_refuses_the_rest() {
        let start = Instant::now();
        let mut window = RateWindow::new(3, Duration::from_secs(60));
        assert!((0..3).all(|offset| window.admit(start + Duration::from_secs(offset))));
        assert!(!window.admit(start + Duration::from_secs(3)));
        assert!(!window.admit(start + Duration::from_secs(59)));
    }

    #[test]
    fn the_window_slides_so_old_admissions_stop_counting() {
        let start = Instant::now();
        let mut window = RateWindow::new(2, Duration::from_secs(60));
        assert!(window.admit(start));
        assert!(window.admit(start + Duration::from_secs(30)));
        assert!(!window.admit(start + Duration::from_secs(59)));
        assert!(window.admit(start + Duration::from_secs(60)));
        assert!(!window.admit(start + Duration::from_secs(61)));
        assert!(window.admit(start + Duration::from_secs(90)));
    }

    #[test]
    fn a_refused_attempt_does_not_extend_the_window() {
        let start = Instant::now();
        let mut window = RateWindow::new(1, Duration::from_secs(10));
        assert!(window.admit(start));
        for second in 1..10 {
            assert!(!window.admit(start + Duration::from_secs(second)));
        }
        assert!(window.admit(start + Duration::from_secs(10)));
    }
}
