use sysora_event_engine::Point;

use super::outcome::GapNote;
use super::robust::median;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment {
    pub start: usize,
    pub gap: Option<GapNote>,
}

pub(crate) fn median_step_seconds(points: &[Point]) -> Option<f64> {
    let mut steps: Vec<f64> = points
        .windows(2)
        .map(|pair| pair[1].at.seconds_since(pair[0].at))
        .filter(|step| *step > 0.0)
        .collect();
    (!steps.is_empty()).then(|| median(&mut steps))
}

pub(crate) fn last(points: &[Point], gap_factor: Option<f64>) -> Segment {
    let whole = Segment { start: 0, gap: None };
    let Some(factor) = gap_factor else { return whole };
    let Some(typical) = median_step_seconds(points) else { return whole };
    let steps: Vec<f64> =
        points.windows(2).map(|pair| pair[1].at.seconds_since(pair[0].at)).collect();
    let allowed = typical * factor;
    match steps.iter().rposition(|step| *step > allowed) {
        Some(index) => Segment {
            start: index + 1,
            gap: Some(GapNote {
                at: points[index + 1].at,
                seconds: steps[index],
                allowed_seconds: allowed,
                set_aside_points: index + 1,
            }),
        },
        None => whole,
    }
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::last;

    fn points(seconds: &[u64]) -> Vec<Point> {
        seconds
            .iter()
            .map(|second| Point { at: Timestamp::from_unix_millis(second * 1_000), value: 1.0 })
            .collect()
    }

    #[test]
    fn a_regular_series_is_one_segment() {
        let regular = points(&(0..50).map(|index| index * 10).collect::<Vec<_>>());
        let segment = last(&regular, Some(6.0));
        assert_eq!((segment.start, segment.gap), (0, None));
    }

    #[test]
    fn the_newest_gap_larger_than_the_factor_times_the_usual_step_starts_a_new_segment() {
        let mut seconds: Vec<u64> = (0..30).map(|index| index * 10).collect();
        seconds.extend((0..20).map(|index| 1_000 + index * 10));
        let segment = last(&points(&seconds), Some(6.0));
        assert_eq!(segment.start, 30);
        let gap = segment.gap.unwrap();
        assert_eq!(gap.set_aside_points, 30);
        assert_eq!(gap.at, Timestamp::from_unix_millis(1_000_000));
        assert!((gap.seconds - 710.0).abs() < 1e-9);
        assert!((gap.allowed_seconds - 60.0).abs() < 1e-9);
    }

    #[test]
    fn only_the_newest_gap_counts_when_there_are_several() {
        let mut seconds: Vec<u64> = (0..20).map(|index| index * 10).collect();
        seconds.extend((0..20).map(|index| 1_000 + index * 10));
        seconds.extend((0..20).map(|index| 5_000 + index * 10));
        assert_eq!(last(&points(&seconds), Some(6.0)).start, 40);
    }

    #[test]
    fn a_gap_exactly_at_the_allowance_is_not_a_gap() {
        let mut seconds: Vec<u64> = (0..20).map(|index| index * 10).collect();
        seconds.extend((0..20).map(|index| 250 + index * 10));
        assert_eq!(last(&points(&seconds), Some(6.0)).start, 0);
        let mut wider: Vec<u64> = (0..20).map(|index| index * 10).collect();
        wider.extend((0..20).map(|index| 251 + index * 10));
        assert_eq!(last(&points(&wider), Some(6.0)).start, 20);
    }

    #[test]
    fn turning_the_check_off_or_having_no_steps_keeps_everything() {
        let mut seconds: Vec<u64> = (0..20).map(|index| index * 10).collect();
        seconds.extend((0..20).map(|index| 5_000 + index * 10));
        assert_eq!(last(&points(&seconds), None).start, 0);
        assert_eq!(last(&points(&[5, 5, 5]), Some(6.0)).start, 0);
        assert_eq!(last(&[], Some(6.0)).start, 0);
    }
}
