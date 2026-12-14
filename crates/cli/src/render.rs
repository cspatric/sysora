use std::io::{self, Write};
use std::time::Duration;

use sysora_telemetry::Timestamp;

const KIB: f64 = 1024.0;
const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

pub(crate) fn bytes(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let mut scaled = value.abs();
    let mut unit = 0;
    while scaled >= KIB && unit + 1 < UNITS.len() {
        scaled /= KIB;
        unit += 1;
    }
    let sign = if value < 0.0 { "-" } else { "" };
    if unit == 0 {
        format!("{sign}{scaled:.0} {}", UNITS[unit])
    } else {
        format!("{sign}{scaled:.1} {}", UNITS[unit])
    }
}

pub(crate) fn number(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if (value - value.trunc()).abs() < f64::EPSILON && value.abs() < 1e15 {
        return format!("{value:.0}");
    }
    let text = format!("{value:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(crate) fn duration(value: Duration) -> String {
    let whole = if value.as_secs() == 0 {
        Duration::from_millis(u64::try_from(value.as_millis()).unwrap_or(u64::MAX))
    } else {
        Duration::from_secs(value.as_secs())
    };
    sysora_telemetry::duration::format(whole)
}

pub(crate) fn utc(at: Timestamp) -> String {
    let seconds = at.as_unix_millis() / 1_000;
    let (year, month, day) = civil_date(i64::try_from(seconds / 86_400).unwrap_or(i64::MAX));
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

fn civil_date(days_since_epoch: i64) -> (i64, u32, u32) {
    let shifted = days_since_epoch.saturating_add(719_468);
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, u32::try_from(month).unwrap_or(1), u32::try_from(day).unwrap_or(1))
}

pub(crate) fn micros(value: Duration) -> String {
    let micros = value.as_micros();
    if micros >= 1_000 {
        format!(
            "{} ms",
            number(
                sysora_telemetry::lossy_f64(u64::try_from(micros).unwrap_or(u64::MAX)) / 1_000.0
            )
        )
    } else {
        format!("{micros} us")
    }
}

#[derive(Debug)]
pub(crate) struct Table {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Table {
    pub(crate) fn new(headers: &[&str]) -> Self {
        Self {
            headers: headers.iter().map(|header| (*header).to_owned()).collect(),
            rows: Vec::new(),
        }
    }

    pub(crate) fn row(&mut self, cells: Vec<String>) {
        self.rows.push(cells);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn write(&self, out: &mut dyn Write, indent: usize) -> io::Result<()> {
        let widths: Vec<usize> = (0..self.headers.len())
            .map(|column| {
                let cells = self.rows.iter().filter_map(|row| row.get(column));
                cells
                    .map(|cell| cell.chars().count())
                    .chain([self.headers[column].chars().count()])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        write_line(out, indent, &widths, &self.headers)?;
        for row in &self.rows {
            write_line(out, indent, &widths, row)?;
        }
        Ok(())
    }
}

fn write_line(
    out: &mut dyn Write,
    indent: usize,
    widths: &[usize],
    cells: &[String],
) -> io::Result<()> {
    let mut line = " ".repeat(indent);
    for (column, width) in widths.iter().enumerate() {
        let cell = cells.get(column).map_or("", String::as_str);
        line.push_str(cell);
        if column + 1 < widths.len() {
            line.push_str(&" ".repeat(width.saturating_sub(cell.chars().count()) + 2));
        }
    }
    writeln!(out, "{}", line.trim_end())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{Table, bytes, duration, micros, number, utc};

    #[test]
    fn bytes_scale_to_binary_units() {
        assert_eq!(bytes(0.0), "0 B");
        assert_eq!(bytes(512.0), "512 B");
        assert_eq!(bytes(1536.0), "1.5 KiB");
        assert_eq!(bytes(1_073_741_824.0), "1.0 GiB");
        assert_eq!(bytes(-2048.0), "-2.0 KiB");
    }

    #[test]
    fn numbers_drop_noise_digits() {
        assert_eq!(number(3.0), "3");
        assert_eq!(number(1.23456), "1.235");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(0.0004), "0");
        assert_eq!(number(f64::NAN), "NaN");
    }

    #[test]
    fn durations_are_short_and_readable() {
        assert_eq!(duration(Duration::from_secs(3)), "3s");
        assert_eq!(duration(Duration::from_millis(1_800)), "1s");
        assert_eq!(duration(Duration::from_millis(40)), "40ms");
        assert_eq!(duration(Duration::from_secs(3_725)), "1h 2m 5s");
    }

    #[test]
    fn timestamps_print_as_utc_dates() {
        let at = |seconds: u64| utc(Timestamp::from_unix_millis(seconds * 1_000 + 999));
        assert_eq!(at(0), "1970-01-01 00:00:00Z");
        assert_eq!(at(1_700_000_000), "2023-11-14 22:13:20Z");
        assert_eq!(at(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(at(951_868_800), "2000-03-01 00:00:00Z");
        assert_eq!(at(4_102_444_799), "2099-12-31 23:59:59Z");
        assert_eq!(at(4_102_444_800), "2100-01-01 00:00:00Z");
        assert_eq!(at(1_709_164_800), "2024-02-29 00:00:00Z");
    }

    #[test]
    fn microseconds_switch_to_milliseconds() {
        assert_eq!(micros(Duration::from_micros(300)), "300 us");
        assert_eq!(micros(Duration::from_micros(1_500)), "1.5 ms");
    }

    #[test]
    fn tables_align_columns_and_trim_trailing_space() {
        let mut table = Table::new(&["NAME", "STATE"]);
        table.row(vec!["memory".to_owned(), "healthy".to_owned()]);
        table.row(vec!["cgroup".to_owned(), String::new()]);
        let mut out = Vec::new();
        table.write(&mut out, 2).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "  NAME    STATE\n  memory  healthy\n  cgroup\n"
        );
        assert!(!table.is_empty());
    }
}
