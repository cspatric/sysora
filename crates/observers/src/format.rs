pub(crate) fn number(value: f64) -> String {
    rounded(value, 2)
}

pub(crate) fn score(value: f64) -> String {
    rounded(value, 3)
}

fn rounded(value: f64, places: usize) -> String {
    let fixed = format!("{value:.places$}");
    let trimmed = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        fixed.as_str()
    };
    if trimmed == "-0" { "0".to_owned() } else { trimmed.to_owned() }
}

pub(crate) fn duration(seconds: f64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    let whole = whole_seconds(seconds);
    if whole >= DAY {
        pair(whole / DAY, "d", (whole % DAY) / HOUR, "h")
    } else if whole >= HOUR {
        pair(whole / HOUR, "h", (whole % HOUR) / MINUTE, "m")
    } else if whole >= MINUTE {
        format!("{}m", whole / MINUTE)
    } else {
        format!("{whole}s")
    }
}

fn pair(major: u64, major_unit: &str, minor: u64, minor_unit: &str) -> String {
    if minor == 0 {
        format!("{major}{major_unit}")
    } else {
        format!("{major}{major_unit} {minor}{minor_unit}")
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole_seconds(seconds: f64) -> u64 {
    seconds.max(0.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::{duration, number, score};

    #[test]
    fn numbers_drop_insignificant_zeros() {
        assert_eq!(number(93.4), "93.4");
        assert_eq!(number(90.0), "90");
        assert_eq!(number(8_589_934_592.0), "8589934592");
        assert_eq!(number(0.126), "0.13");
        assert_eq!(number(-0.001), "0");
    }

    #[test]
    fn scores_keep_three_decimals() {
        assert_eq!(score(0.99), "0.99");
        assert_eq!(score(0.995), "0.995");
        assert_eq!(score(0.9972), "0.997");
        assert_eq!(score(0.9996), "1");
        assert_eq!(score(0.0026), "0.003");
        assert_eq!(score(0.0004), "0");
        assert_eq!(score(-0.0001), "0");
    }

    #[test]
    fn durations_use_the_two_largest_units() {
        assert_eq!(duration(0.4), "0s");
        assert_eq!(duration(45.0), "45s");
        assert_eq!(duration(125.0), "2m");
        assert_eq!(duration(3_600.0), "1h");
        assert_eq!(duration(12_000.0), "3h 20m");
        assert_eq!(duration(2.0 * 86_400.0 + 4.0 * 3_600.0), "2d 4h");
        assert_eq!(duration(-5.0), "0s");
    }
}
