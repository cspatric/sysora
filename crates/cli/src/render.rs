use std::io::{self, Write};
use std::time::Duration;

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
    humantime::format_duration(whole).to_string()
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

    use super::{Table, bytes, duration, micros, number};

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
