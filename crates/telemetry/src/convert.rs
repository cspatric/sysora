#[allow(clippy::cast_precision_loss)]
pub fn lossy_f64(value: u64) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests {
    use super::lossy_f64;

    #[test]
    fn converts_small_values_exactly() {
        assert!((lossy_f64(1024) - 1024.0).abs() < f64::EPSILON);
    }

    #[test]
    fn converts_the_largest_value_without_panicking() {
        assert!(lossy_f64(u64::MAX) > 1.8e19);
    }
}
