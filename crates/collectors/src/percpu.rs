use std::path::Path;
use std::time::Duration;

use sysora_telemetry::lossy_f64;

use crate::{CollectError, Step};

pub(crate) const MAX_ROWS: usize = 4_096;

pub(crate) fn hex_rows(
    path: &Path,
    text: &str,
    header_lines: usize,
    columns: usize,
) -> Result<Vec<Vec<u32>>, CollectError> {
    let mut rows = Vec::new();
    for line in text.lines().skip(header_lines).filter(|line| !line.trim().is_empty()) {
        if rows.len() >= MAX_ROWS {
            return Err(CollectError::parse(path, format!("more than {MAX_ROWS} rows")));
        }
        let row: Option<Vec<u32>> = line
            .split_whitespace()
            .take(columns)
            .map(|token| u32::from_str_radix(token, 16).ok())
            .collect();
        match row {
            Some(row) if row.len() == columns => rows.push(row),
            _ => {
                return Err(CollectError::parse(
                    path,
                    format!("a row is not {columns} hex numbers"),
                ));
            }
        }
    }
    if rows.is_empty() {
        return Err(CollectError::parse(path, "there are no rows"));
    }
    Ok(rows)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PerCpuRates {
    previous: Option<(Duration, Vec<Vec<u32>>)>,
}

impl PerCpuRates {
    pub(crate) fn rates(&mut self, rows: &[Vec<u32>], elapsed: Duration) -> Step<Vec<f64>> {
        let Some((before, last)) = self.previous.replace((elapsed, rows.to_vec())) else {
            return Step::Warming;
        };
        if last.len() != rows.len() || last.iter().zip(rows).any(|(a, b)| a.len() != b.len()) {
            return Step::Warming;
        }
        let seconds = elapsed.saturating_sub(before).as_secs_f64();
        if seconds <= 0.0 {
            return Step::Stalled;
        }
        let columns = rows.first().map_or(0, Vec::len);
        let mut totals = vec![0_u64; columns];
        for (old, new) in last.iter().zip(rows) {
            for (total, (old, new)) in totals.iter_mut().zip(old.iter().zip(new)) {
                *total += u64::from(new.wrapping_sub(*old));
            }
        }
        Step::Value(totals.into_iter().map(|total| lossy_f64(total) / seconds).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::{MAX_ROWS, PerCpuRates, hex_rows};
    use crate::Step;

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn values(step: Step<Vec<f64>>) -> Vec<f64> {
        step.value().unwrap_or_else(|| panic!("no value"))
    }

    #[test]
    fn rows_are_hex_numbers_after_the_header() {
        let text = "head\n0000000a 000000ff 00000001\n00000010 00000000 00000002\n";
        let rows = hex_rows(Path::new("x"), text, 1, 2).unwrap();
        assert_eq!(rows, [vec![10, 255], vec![16, 0]]);
    }

    #[test]
    fn a_short_row_or_a_bad_digit_or_no_rows_is_a_parse_error() {
        let path = Path::new("x");
        assert!(hex_rows(path, "1\n", 0, 2).is_err());
        assert!(hex_rows(path, "1 zz\n", 0, 2).is_err());
        assert!(hex_rows(path, "header\n", 1, 2).is_err());
        assert!(hex_rows(path, "", 0, 1).is_err());
    }

    #[test]
    fn a_row_may_carry_more_columns_than_are_read() {
        let rows = hex_rows(Path::new("x"), "1 2 3 4\n", 0, 2).unwrap();
        assert_eq!(rows, [vec![1, 2]]);
    }

    #[test]
    fn too_many_rows_are_refused() {
        let text = "1\n".repeat(MAX_ROWS + 1);
        assert!(hex_rows(Path::new("x"), &text, 0, 1).is_err());
        let text = "1\n".repeat(MAX_ROWS);
        assert_eq!(hex_rows(Path::new("x"), &text, 0, 1).unwrap().len(), MAX_ROWS);
    }

    #[test]
    fn the_first_reading_warms_up_and_the_next_gives_the_summed_rate() {
        let mut rates = PerCpuRates::default();
        assert_eq!(rates.rates(&[vec![0, 5], vec![0, 5]], at(0)), Step::Warming);
        let found = values(rates.rates(&[vec![10, 5], vec![30, 25]], at(10)));
        assert_eq!(found, [4.0, 2.0]);
    }

    #[test]
    fn a_counter_that_wraps_on_one_cpu_still_counts_the_increase() {
        let mut rates = PerCpuRates::default();
        rates.rates(&[vec![u32::MAX - 4], vec![0]], at(0));
        let found = values(rates.rates(&[vec![5], vec![0]], at(5)));
        assert_eq!(found, [2.0]);
    }

    #[test]
    fn a_change_in_the_number_of_cpus_rebases_without_a_value() {
        let mut rates = PerCpuRates::default();
        rates.rates(&[vec![1], vec![1]], at(0));
        assert_eq!(rates.rates(&[vec![9]], at(10)), Step::Warming);
        assert_eq!(values(rates.rates(&[vec![19]], at(20))), [1.0]);
    }

    #[test]
    fn no_time_between_readings_is_stalled() {
        let mut rates = PerCpuRates::default();
        rates.rates(&[vec![1]], at(5));
        assert_eq!(rates.rates(&[vec![2]], at(5)), Step::Stalled);
    }
}
