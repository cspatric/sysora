use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::calendar::{Weekday, minute_of_day, weekday_of};

const MINUTES_PER_DAY: u16 = 1_440;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WindowError {
    #[error("`{0}` is not a time of day written as HH:MM")]
    Clock(String),
    #[error("a window has to start before it ends, and both stay inside one day")]
    Empty,
    #[error("a window lists the weekday `{0}` twice")]
    DuplicateDay(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    days: Vec<Weekday>,
    from: u16,
    to: u16,
}

fn parse_clock(text: &str, allow_end_of_day: bool) -> Result<u16, WindowError> {
    let bad = || WindowError::Clock(text.chars().take(16).collect());
    let bytes = text.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err(bad());
    }
    let digits = |pair: &str| {
        if pair.bytes().all(|byte| byte.is_ascii_digit()) {
            pair.parse::<u16>().map_err(|_| bad())
        } else {
            Err(bad())
        }
    };
    let hour = digits(&text[..2])?;
    let minute = digits(&text[3..])?;
    let valid = minute <= 59 && (hour <= 23 || (allow_end_of_day && hour == 24 && minute == 0));
    if valid { Ok(hour * 60 + minute) } else { Err(bad()) }
}

impl Window {
    pub fn new(days: &[Weekday], from: &str, to: &str) -> Result<Self, WindowError> {
        let from = parse_clock(from, false)?;
        let to = parse_clock(to, true)?;
        if from >= to || to > MINUTES_PER_DAY {
            return Err(WindowError::Empty);
        }
        let mut sorted = days.to_vec();
        sorted.sort();
        if let Some(pair) = sorted.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(WindowError::DuplicateDay(pair[0].name()));
        }
        Ok(Self { days: sorted, from, to })
    }

    pub fn days(&self) -> &[Weekday] {
        &self.days
    }

    pub fn from_minute(&self) -> u16 {
        self.from
    }

    pub fn to_minute(&self) -> u16 {
        self.to
    }

    pub fn contains(&self, at: Timestamp) -> bool {
        let day_matches = self.days.is_empty() || self.days.contains(&weekday_of(at));
        let minute = minute_of_day(at);
        day_matches && minute >= self.from && minute < self.to
    }

    pub fn describe(&self) -> String {
        let days = if self.days.is_empty() {
            "every day".to_owned()
        } else {
            self.days.iter().map(|day| day.name()).collect::<Vec<_>>().join(",")
        };
        format!(
            "{days} {:02}:{:02}-{:02}:{:02} UTC",
            self.from / 60,
            self.from % 60,
            self.to / 60,
            self.to % 60
        )
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{Window, WindowError};
    use crate::calendar::{Weekday, parse_utc};

    fn at(text: &str) -> Timestamp {
        parse_utc(text).unwrap()
    }

    #[test]
    fn a_window_holds_the_start_and_excludes_the_end() {
        let window = Window::new(&[], "08:00", "18:00").unwrap();
        assert!(window.contains(at("2026-12-18T08:00:00Z")));
        assert!(window.contains(at("2026-12-18T17:59:59Z")));
        assert!(!window.contains(at("2026-12-18T07:59:59Z")));
        assert!(!window.contains(at("2026-12-18T18:00:00Z")));
    }

    #[test]
    fn the_weekday_limits_the_window() {
        let window = Window::new(&[Weekday::Friday, Weekday::Monday], "00:00", "24:00").unwrap();
        assert!(window.contains(at("2026-12-18T12:00:00Z")));
        assert!(window.contains(at("2026-12-21T23:59:59Z")));
        assert!(!window.contains(at("2026-12-19T12:00:00Z")));
        assert!(!window.contains(at("2026-12-22T00:00:00Z")));
        assert_eq!(window.days(), [Weekday::Monday, Weekday::Friday]);
    }

    #[test]
    fn end_of_day_is_written_as_24_00_and_only_there() {
        assert!(Window::new(&[], "23:00", "24:00").is_ok());
        assert!(matches!(Window::new(&[], "24:00", "24:00"), Err(WindowError::Clock(_))));
        assert!(matches!(Window::new(&[], "00:00", "24:01"), Err(WindowError::Clock(_))));
        assert!(matches!(Window::new(&[], "00:00", "25:00"), Err(WindowError::Clock(_))));
    }

    #[test]
    fn malformed_clocks_are_refused_without_echoing_long_input() {
        for text in ["8:00", "08:0", "0800", "08-00", "08:60", "aa:bb", "+8:00", "08:00:00", ""] {
            assert!(
                matches!(Window::new(&[], text, "18:00"), Err(WindowError::Clock(_))),
                "{text:?}"
            );
        }
        let long = "9".repeat(400);
        let error = Window::new(&[], &long, "18:00").unwrap_err().to_string();
        assert!(error.len() < 100);
    }

    #[test]
    fn an_empty_or_reversed_window_and_repeated_days_are_refused() {
        assert_eq!(Window::new(&[], "10:00", "10:00"), Err(WindowError::Empty));
        assert_eq!(Window::new(&[], "18:00", "08:00"), Err(WindowError::Empty));
        assert_eq!(
            Window::new(&[Weekday::Monday, Weekday::Monday], "08:00", "18:00"),
            Err(WindowError::DuplicateDay("mon"))
        );
    }

    #[test]
    fn a_window_describes_itself_in_utc() {
        let window = Window::new(&[Weekday::Tuesday, Weekday::Monday], "08:05", "18:00").unwrap();
        assert_eq!(window.describe(), "mon,tue 08:05-18:00 UTC");
        assert_eq!(
            Window::new(&[], "00:00", "24:00").unwrap().describe(),
            "every day 00:00-24:00 UTC"
        );
    }
}
