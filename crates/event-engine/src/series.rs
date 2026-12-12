use std::num::NonZeroUsize;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use crate::{Freshness, Observed, RingBuffer, Unavailable, Window};

pub const CLOCK_STEP_TOLERANCE: Duration = Duration::from_secs(1);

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    CounterReset,
    ClockStep,
}

impl GapReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CounterReset => "counter_reset",
            Self::ClockStep => "clock_step",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interruption {
    pub at: Timestamp,
    pub reason: GapReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesState {
    Warming { have: usize, need: usize },
    Live,
    Stale { since: Timestamp },
    Interrupted { at: Timestamp, reason: GapReason },
}

#[derive(Clone, Debug)]
pub struct Series {
    points: RingBuffer<Point>,
    segment: usize,
    interruptions: u64,
    last_interruption: Option<Interruption>,
}

impl Series {
    pub fn new(capacity: NonZeroUsize) -> Self {
        Self {
            points: RingBuffer::new(capacity),
            segment: 0,
            interruptions: 0,
            last_interruption: None,
        }
    }

    pub fn push(&mut self, point: Point) -> PushOutcome {
        if !point.value.is_finite() {
            return PushOutcome::NotFinite;
        }
        if let Some(latest) = self.points.latest().copied().filter(|latest| point.at < latest.at) {
            if latest.at.duration_since(point.at) <= CLOCK_STEP_TOLERANCE {
                return PushOutcome::OutOfOrder;
            }
            self.interrupt(point.at, GapReason::ClockStep);
        }
        self.points.push(point);
        self.segment = (self.segment + 1).min(self.points.len());
        PushOutcome::Accepted
    }

    pub fn interrupt(&mut self, at: Timestamp, reason: GapReason) {
        self.segment = 0;
        self.interruptions += 1;
        self.last_interruption = Some(Interruption { at, reason });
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

    pub fn interruptions(&self) -> u64 {
        self.interruptions
    }

    pub fn last_interruption(&self) -> Option<Interruption> {
        self.last_interruption
    }

    pub fn segment_len(&self) -> usize {
        self.segment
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

    pub fn state(&self, need: usize, freshness: Freshness) -> SeriesState {
        let Some(latest) = self.latest() else {
            return SeriesState::Warming { have: 0, need };
        };
        if freshness.is_stale(latest.at) {
            return SeriesState::Stale { since: latest.at };
        }
        if self.segment >= need {
            return SeriesState::Live;
        }
        match self.last_interruption {
            Some(Interruption { at, reason }) => SeriesState::Interrupted { at, reason },
            None => SeriesState::Warming { have: self.segment, need },
        }
    }

    pub fn observe_last(
        &self,
        count: usize,
        min_points: usize,
        freshness: Freshness,
    ) -> Observed<Window> {
        let Some(latest) = self.latest() else {
            return Observed::Insufficient { have: 0, need: min_points };
        };
        if freshness.is_stale(latest.at) {
            return Observed::Unavailable(Unavailable::Stale { since: latest.at });
        }
        let usable = count.min(self.segment);
        if usable < min_points {
            return Observed::Insufficient { have: usable, need: min_points };
        }
        Observed::Ready(self.window_last(usable))
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{GapReason, Point, PushOutcome, Series, SeriesState};
    use crate::{Freshness, Observed, Unavailable};

    fn fresh(now_seconds: u64) -> Freshness {
        Freshness::new(Timestamp::from_unix_millis(now_seconds * 1_000), Duration::from_secs(30))
    }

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

    fn filled(capacity: usize, seconds: std::ops::RangeInclusive<u64>) -> Series {
        let mut series = series(capacity);
        for second in seconds {
            series.push(point(second, 1.0));
        }
        series
    }

    #[test]
    fn an_empty_series_is_warming_and_has_no_window() {
        let series = series(8);
        assert_eq!(series.state(3, fresh(10)), SeriesState::Warming { have: 0, need: 3 });
        assert_eq!(
            series.observe_last(5, 3, fresh(10)),
            Observed::Insufficient { have: 0, need: 3 }
        );
    }

    #[test]
    fn a_short_series_reports_how_many_points_it_has_and_needs() {
        let series = filled(8, 1..=2);
        assert_eq!(series.state(3, fresh(3)), SeriesState::Warming { have: 2, need: 3 });
        assert_eq!(
            series.observe_last(5, 3, fresh(3)),
            Observed::Insufficient { have: 2, need: 3 }
        );
    }

    #[test]
    fn a_series_with_enough_points_is_live_and_yields_a_window() {
        let series = filled(8, 1..=6);
        assert_eq!(series.state(3, fresh(7)), SeriesState::Live);
        let window = series.observe_last(4, 3, fresh(7)).ready().unwrap();
        assert_eq!(window.len(), 4);
    }

    #[test]
    fn a_series_that_stopped_updating_is_stale_and_unavailable() {
        let series = filled(8, 1..=6);
        assert_eq!(series.state(3, fresh(100)), SeriesState::Stale { since: point(6, 0.0).at });
        assert_eq!(
            series.observe_last(4, 3, fresh(100)),
            Observed::Unavailable(Unavailable::Stale { since: point(6, 0.0).at })
        );
    }

    #[test]
    fn an_interruption_starts_a_new_segment_and_hides_older_points() {
        let mut series = filled(8, 1..=6);
        series.interrupt(point(7, 0.0).at, GapReason::CounterReset);
        series.push(point(8, 1.0));
        series.push(point(9, 1.0));
        assert_eq!(series.interruptions(), 1);
        assert_eq!(series.segment_len(), 2);
        assert_eq!(series.len(), 8);
        assert_eq!(
            series.observe_last(8, 3, fresh(10)),
            Observed::Insufficient { have: 2, need: 3 }
        );
        assert_eq!(
            series.state(3, fresh(10)),
            SeriesState::Interrupted { at: point(7, 0.0).at, reason: GapReason::CounterReset }
        );
    }

    #[test]
    fn a_series_recovers_once_the_new_segment_is_long_enough() {
        let mut series = filled(8, 1..=6);
        series.interrupt(point(7, 0.0).at, GapReason::CounterReset);
        for second in 8..=10 {
            series.push(point(second, 1.0));
        }
        assert_eq!(series.state(3, fresh(11)), SeriesState::Live);
        assert_eq!(series.observe_last(8, 3, fresh(11)).ready().unwrap().len(), 3);
    }

    #[test]
    fn a_large_step_back_in_time_starts_a_new_segment_instead_of_blinding_the_series() {
        let mut series = filled(8, 7_200..=7_204);
        assert_eq!(series.push(point(3_600, 5.0)), PushOutcome::Accepted);
        assert_eq!(series.push(point(3_601, 5.0)), PushOutcome::Accepted);
        assert_eq!(series.interruptions(), 1);
        assert_eq!(series.last_interruption().unwrap().reason, GapReason::ClockStep);
        assert_eq!(series.segment_len(), 2);
        assert_eq!(series.latest(), Some(point(3_601, 5.0)));
    }

    #[test]
    fn a_small_step_back_in_time_is_still_out_of_order() {
        let mut series = filled(8, 100..=104);
        assert_eq!(series.push(point(103, 5.0)), PushOutcome::OutOfOrder);
        assert_eq!(series.interruptions(), 0);
    }

    #[test]
    fn the_segment_never_exceeds_what_the_ring_holds() {
        let series = filled(4, 1..=20);
        assert_eq!(series.segment_len(), 4);
        assert_eq!(series.observe_last(100, 2, fresh(21)).ready().unwrap().len(), 4);
    }
}
