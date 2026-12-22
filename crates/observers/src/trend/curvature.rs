use super::outcome::Curvature;
use super::robust::{Line, Thinned, theil_sen};

const MIN_HALF_POINTS: usize = 16;
const SLOWING_RATIO: f64 = 0.7;
const QUICKENING_RATIO: f64 = 1.4;

fn along(line: &Line, direction: f64) -> (f64, f64, f64) {
    let (a, b) = (line.slope_low * direction, line.slope_high * direction);
    (line.slope * direction, a.min(b), a.max(b))
}

pub(crate) fn of(thinned: &Thinned) -> Curvature {
    let count = thinned.len();
    if count < 2 * MIN_HALF_POINTS {
        return Curvature::None;
    }
    let half = count / 2;
    let (Some(earlier), Some(later)) =
        (theil_sen(&thinned.head(half)), theil_sen(&thinned.tail(half)))
    else {
        return Curvature::None;
    };
    let direction = (earlier.slope + later.slope).signum();
    if !direction.is_finite() || earlier.slope + later.slope == 0.0 {
        return Curvature::None;
    }
    let (earlier_mid, earlier_low, earlier_high) = along(&earlier, direction);
    let (later_mid, later_low, later_high) = along(&later, direction);
    if later_high < earlier_low && earlier_mid > 0.0 && later_mid < SLOWING_RATIO * earlier_mid {
        return Curvature::Decelerating;
    }
    if later_low > earlier_high && later_mid > QUICKENING_RATIO * earlier_mid.max(0.0) {
        return Curvature::Accelerating;
    }
    Curvature::None
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::of;
    use crate::trend::outcome::Curvature;
    use crate::trend::robust::thin;

    fn shape(value: &dyn Fn(f64) -> f64) -> Vec<Point> {
        (0..120_u32)
            .map(|index| Point {
                at: Timestamp::from_unix_millis(u64::from(index) * 60_000),
                value: value(f64::from(index)),
            })
            .collect()
    }

    #[test]
    fn a_straight_line_has_no_curvature() {
        assert_eq!(of(&thin(&shape(&|index| 10.0 + 2.0 * index))), Curvature::None);
    }

    #[test]
    fn a_series_that_flattens_is_decelerating() {
        let slowing = shape(&|index| 100.0 * (1.0 - (-index / 25.0).exp()));
        assert_eq!(of(&thin(&slowing)), Curvature::Decelerating);
    }

    #[test]
    fn a_falling_series_that_flattens_is_decelerating_too() {
        let slowing = shape(&|index| 100.0 * (-index / 25.0).exp());
        assert_eq!(of(&thin(&slowing)), Curvature::Decelerating);
    }

    #[test]
    fn a_series_that_speeds_up_is_accelerating() {
        let growing = shape(&|index| 5.0 * (index / 25.0).exp());
        assert_eq!(of(&thin(&growing)), Curvature::Accelerating);
    }

    #[test]
    fn a_short_window_is_never_judged() {
        let few: Vec<Point> = shape(&|index| index * index).into_iter().take(20).collect();
        assert_eq!(of(&thin(&few)), Curvature::None);
    }

    #[test]
    fn a_flat_series_has_no_direction_and_no_curvature() {
        assert_eq!(of(&thin(&shape(&|_| 5.0))), Curvature::None);
    }
}
