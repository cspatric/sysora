use super::outcome::{Assurance, Confidence, Curvature, Downgrade};

pub(crate) const NARROW_WIDTH: f64 = 0.5;
pub(crate) const WIDE_WIDTH: f64 = 1.5;
pub(crate) const MANY_SAMPLES: f64 = 30.0;
pub(crate) const SOME_SAMPLES: f64 = 12.0;

fn grade_of_width(width: Option<f64>) -> u8 {
    match width {
        Some(width) if width <= NARROW_WIDTH => 2,
        Some(width) if width <= WIDE_WIDTH => 1,
        _ => 0,
    }
}

fn grade_of_samples(effective: f64) -> u8 {
    if effective >= MANY_SAMPLES { 2 } else { u8::from(effective >= SOME_SAMPLES) }
}

pub(crate) fn assess(
    relative_width: Option<f64>,
    effective_samples: f64,
    curvature: Curvature,
    misfit: bool,
) -> Assurance {
    let mut downgrades = Vec::new();
    if curvature == Curvature::Accelerating {
        downgrades.push(Downgrade::Accelerating);
    }
    if misfit {
        downgrades.push(Downgrade::LevelMisfit);
    }
    let base = grade_of_width(relative_width).min(grade_of_samples(effective_samples));
    let lost = u8::try_from(downgrades.len()).unwrap_or(u8::MAX);
    let confidence = match base.saturating_sub(lost) {
        2 => Confidence::High,
        1 => Confidence::Medium,
        _ => Confidence::Low,
    };
    Assurance { confidence, relative_width, effective_samples, downgrades }
}

pub(crate) fn relative_width(median: f64, earliest: f64, latest: Option<f64>) -> Option<f64> {
    let latest = latest?;
    if median <= 0.0 {
        return None;
    }
    Some(((latest - earliest) / median).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::{assess, relative_width};
    use crate::trend::outcome::{Confidence, Curvature, Downgrade};

    #[test]
    fn a_narrow_range_over_many_samples_is_high_confidence() {
        let assurance = assess(Some(0.3), 80.0, Curvature::None, false);
        assert_eq!(assurance.confidence, Confidence::High);
        assert_eq!(assurance.downgrades, Vec::<Downgrade>::new());
    }

    #[test]
    fn the_weaker_of_the_width_and_the_sample_count_decides() {
        assert_eq!(assess(Some(0.3), 15.0, Curvature::None, false).confidence, Confidence::Medium);
        assert_eq!(assess(Some(1.0), 80.0, Curvature::None, false).confidence, Confidence::Medium);
        assert_eq!(assess(Some(0.3), 5.0, Curvature::None, false).confidence, Confidence::Low);
        assert_eq!(assess(Some(2.5), 80.0, Curvature::None, false).confidence, Confidence::Low);
    }

    #[test]
    fn an_unbounded_range_is_low_confidence_whatever_the_samples() {
        assert_eq!(assess(None, 500.0, Curvature::None, false).confidence, Confidence::Low);
    }

    #[test]
    fn acceleration_and_a_level_that_misses_the_newest_points_each_cost_one_step() {
        let accelerating = assess(Some(0.3), 80.0, Curvature::Accelerating, false);
        assert_eq!(accelerating.confidence, Confidence::Medium);
        assert_eq!(accelerating.downgrades, [Downgrade::Accelerating]);
        let both = assess(Some(0.3), 80.0, Curvature::Accelerating, true);
        assert_eq!(both.confidence, Confidence::Low);
        assert_eq!(both.downgrades, [Downgrade::Accelerating, Downgrade::LevelMisfit]);
        assert_eq!(assess(Some(1.0), 80.0, Curvature::None, true).confidence, Confidence::Low);
    }

    #[test]
    fn the_width_is_relative_to_the_median_and_open_ranges_have_none() {
        assert_eq!(relative_width(100.0, 80.0, Some(130.0)), Some(0.5));
        assert_eq!(relative_width(100.0, 80.0, None), None);
        assert_eq!(relative_width(0.0, 0.0, Some(10.0)), None);
    }

    #[test]
    fn the_boundaries_belong_to_the_better_grade() {
        assert_eq!(assess(Some(0.5), 30.0, Curvature::None, false).confidence, Confidence::High);
        assert_eq!(assess(Some(1.5), 12.0, Curvature::None, false).confidence, Confidence::Medium);
    }
}
