use super::robust::{Line, Z_EIGHTY_PERCENT};
use super::settings::Heading;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Crossing {
    pub median: f64,
    pub earliest: f64,
    pub latest: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LineReach {
    Away,
    Unclear,
    Toward(Crossing),
}

pub(crate) fn toward_of(gap: f64, heading: Option<Heading>) -> f64 {
    match heading {
        Some(Heading::Falling) => -1.0,
        None if gap < 0.0 => -1.0,
        Some(Heading::Rising) | None => 1.0,
    }
}

pub(crate) fn margin(line: &Line, observation_scale: f64) -> f64 {
    Z_EIGHTY_PERCENT * line.level_error().hypot(observation_scale)
}

pub(crate) fn line_reach(line: &Line, gap: f64, toward: f64, margin: f64) -> LineReach {
    let pace = line.slope * toward;
    if !pace.is_normal() || pace < 0.0 {
        return LineReach::Away;
    }
    let quickest = (line.slope_low * toward).max(line.slope_high * toward);
    let slowest = (line.slope_low * toward).min(line.slope_high * toward);
    if slowest <= 0.0 {
        return LineReach::Unclear;
    }
    let distance = (gap * toward).max(0.0);
    let median = distance / pace;
    LineReach::Toward(Crossing {
        median,
        earliest: ((distance - margin).max(0.0) / quickest).min(median),
        latest: Some(((distance + margin) / slowest).max(median)),
    })
}

#[cfg(test)]
mod tests {
    use super::{LineReach, line_reach, margin, toward_of};
    use crate::trend::robust::Line;
    use crate::trend::settings::Heading;

    fn line(slope: f64, low: f64, high: f64) -> Line {
        Line {
            slope,
            level_now: 0.0,
            slope_low: low,
            slope_high: high,
            residual_scale: 0.0,
            effective_points: 100.0,
            recent_offset: 0.0,
            points: 100,
        }
    }

    #[test]
    fn the_time_is_the_distance_over_the_pace_and_the_range_comes_from_the_slope_range() {
        let LineReach::Toward(crossing) = line_reach(&line(2.0, 1.0, 4.0), 100.0, 1.0, 0.0) else {
            panic!("expected a crossing");
        };
        assert_eq!(crossing.median, 50.0);
        assert_eq!(crossing.earliest, 25.0);
        assert_eq!(crossing.latest, Some(100.0));
    }

    #[test]
    fn the_level_margin_moves_the_nearest_edge_in_and_the_far_edge_out() {
        let LineReach::Toward(crossing) = line_reach(&line(2.0, 2.0, 2.0), 100.0, 1.0, 10.0) else {
            panic!("expected a crossing");
        };
        assert_eq!(crossing.median, 50.0);
        assert_eq!(crossing.earliest, 45.0);
        assert_eq!(crossing.latest, Some(55.0));
    }

    #[test]
    fn a_margin_larger_than_the_distance_puts_the_early_edge_at_now() {
        let LineReach::Toward(crossing) = line_reach(&line(1.0, 1.0, 1.0), 5.0, 1.0, 10.0) else {
            panic!("expected a crossing");
        };
        assert_eq!(crossing.earliest, 0.0);
    }

    #[test]
    fn a_falling_series_heads_for_a_limit_below_it() {
        let LineReach::Toward(crossing) = line_reach(&line(-2.0, -3.0, -1.0), -100.0, -1.0, 0.0)
        else {
            panic!("expected a crossing");
        };
        assert_eq!(crossing.median, 50.0);
        assert!(crossing.earliest < crossing.median);
        assert!(crossing.latest.unwrap() > crossing.median);
    }

    #[test]
    fn moving_away_flat_and_unclear_slopes_have_no_crossing() {
        assert_eq!(line_reach(&line(-1.0, -2.0, -0.5), 100.0, 1.0, 0.0), LineReach::Away);
        assert_eq!(line_reach(&line(0.0, 0.0, 0.0), 100.0, 1.0, 0.0), LineReach::Away);
        assert_eq!(line_reach(&line(1.0, -0.5, 2.0), 100.0, 1.0, 0.0), LineReach::Unclear);
    }

    #[test]
    fn the_heading_overrides_the_side_of_the_gap() {
        assert_eq!(toward_of(5.0, None), 1.0);
        assert_eq!(toward_of(-5.0, None), -1.0);
        assert_eq!(toward_of(5.0, Some(Heading::Falling)), -1.0);
        assert_eq!(toward_of(-5.0, Some(Heading::Rising)), 1.0);
    }

    #[test]
    fn the_margin_combines_the_level_error_and_the_noise_of_one_observation() {
        let mut noisy = line(1.0, 1.0, 1.0);
        noisy.residual_scale = 3.0;
        assert!(margin(&noisy, 0.0) > 0.0);
        assert!(margin(&noisy, 4.0) > margin(&noisy, 0.0));
        let quiet = line(1.0, 1.0, 1.0);
        assert_eq!(margin(&quiet, 0.0), 0.0);
    }
}
