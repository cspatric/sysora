#[allow(clippy::cast_precision_loss)]
pub fn count_to_f64(count: usize) -> f64 {
    count as f64
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn floor_to_index(value: f64) -> usize {
    if value.is_nan() || value <= 0.0 { 0 } else { value.floor() as usize }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn ceil_to_index(value: f64) -> usize {
    if value.is_nan() || value <= 0.0 { 0 } else { value.ceil() as usize }
}

#[cfg(test)]
mod tests {
    use super::{ceil_to_index, count_to_f64, floor_to_index};

    #[test]
    fn counts_convert_exactly() {
        assert!((count_to_f64(12) - 12.0).abs() < f64::EPSILON);
    }

    #[test]
    fn indexes_round_the_expected_way_and_never_go_negative() {
        assert_eq!(floor_to_index(2.9), 2);
        assert_eq!(ceil_to_index(2.1), 3);
        assert_eq!(floor_to_index(-4.0), 0);
        assert_eq!(ceil_to_index(f64::NAN), 0);
    }
}
