use std::num::NonZeroUsize;

use serde::Serialize;
use sysora_telemetry::Timestamp;

use crate::{RingBuffer, Window};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Point {
    pub at: Timestamp,
    pub value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Accepted,
    NotFinite,
    OutOfOrder,
}

#[derive(Clone, Debug)]
pub struct Series {
    points: RingBuffer<Point>,
}

impl Series {
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self { points: RingBuffer::new(capacity) }
    }

    pub fn push(&mut self, point: Point) -> PushOutcome {
        if !point.value.is_finite() {
            return PushOutcome::NotFinite;
        }
        if self.points.latest().is_some_and(|latest| point.at < latest.at) {
            return PushOutcome::OutOfOrder;
        }
        self.points.push(point);
        PushOutcome::Accepted
    }

    pub fn latest(&self) -> Option<Point> {
        self.points.latest().copied()
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn dropped(&self) -> u64 {
        self.points.dropped()
    }

    pub fn points(&self) -> impl DoubleEndedIterator<Item = Point> + '_ {
        self.points.iter().copied()
    }

    pub fn window_last(&self, count: usize) -> Window {
        let skip = self.points.len().saturating_sub(count);
        Window::new(self.points.iter().skip(skip).copied().collect())
    }

    pub fn window_since(&self, since: Timestamp) -> Window {
        Window::new(self.points.iter().filter(|point| point.at >= since).copied().collect())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use sysora_telemetry::Timestamp;

    use super::{Point, PushOutcome, Series};

    fn point(seconds: u64, value: f64) -> Point {
        Point { at: Timestamp::from_unix_millis(seconds * 1_000), value }
    }

    fn series(capacity: usize) -> Series {
        Series::new(NonZeroUsize::new(capacity).unwrap())
    }

    #[test]
    fn accepts_points_in_time_order() {
        let mut series = series(8);
        assert_eq!(series.push(point(1, 1.0)), PushOutcome::Accepted);
        assert_eq!(series.push(point(2, 2.0)), PushOutcome::Accepted);
        assert_eq!(series.latest(), Some(point(2, 2.0)));
    }

    #[test]
    fn accepts_a_repeated_timestamp() {
        let mut series = series(8);
        series.push(point(1, 1.0));
        assert_eq!(series.push(point(1, 2.0)), PushOutcome::Accepted);
        assert_eq!(series.len(), 2);
    }

    #[test]
    fn rejects_points_that_go_back_in_time() {
        let mut series = series(8);
        series.push(point(5, 1.0));
        assert_eq!(series.push(point(4, 2.0)), PushOutcome::OutOfOrder);
        assert_eq!(series.len(), 1);
    }

    #[test]
    fn rejects_non_finite_values() {
        let mut series = series(8);
        assert_eq!(series.push(point(1, f64::NAN)), PushOutcome::NotFinite);
        assert_eq!(series.push(point(2, f64::INFINITY)), PushOutcome::NotFinite);
        assert!(series.is_empty());
    }

    #[test]
    fn window_last_returns_the_newest_points() {
        let mut series = series(8);
        for second in 1..=5 {
            series.push(point(second, f64::from(u32::try_from(second).unwrap())));
        }
        let window = series.window_last(3);
        let values: Vec<f64> = window.values().collect();
        assert_eq!(values, [3.0, 4.0, 5.0]);
    }

    #[test]
    fn window_last_is_capped_by_the_available_points() {
        let mut series = series(8);
        series.push(point(1, 1.0));
        assert_eq!(series.window_last(100).len(), 1);
    }

    #[test]
    fn window_since_filters_by_timestamp() {
        let mut series = series(8);
        for second in 1..=5 {
            series.push(point(second, 0.0));
        }
        assert_eq!(series.window_since(Timestamp::from_unix_millis(3_000)).len(), 3);
    }

    #[test]
    fn evicted_points_are_counted() {
        let mut series = series(2);
        for second in 1..=5 {
            series.push(point(second, 0.0));
        }
        assert_eq!(series.len(), 2);
        assert_eq!(series.dropped(), 3);
    }
}
