use sysora_telemetry::lossy_f64;

pub(crate) fn percent_of(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| lossy_f64(part) / lossy_f64(whole) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::percent_of;
    use crate::testing::assert_close;

    #[test]
    fn computes_a_percentage() {
        assert_close(percent_of(1, 4).unwrap(), 25.0);
        assert_close(percent_of(0, 4).unwrap(), 0.0);
        assert_close(percent_of(8, 4).unwrap(), 200.0);
    }

    #[test]
    fn an_empty_whole_has_no_percentage() {
        assert_eq!(percent_of(5, 0), None);
    }
}
