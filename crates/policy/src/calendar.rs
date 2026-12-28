use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;
use thiserror::Error;
use toml::value::{Datetime, Offset};

const MILLIS_PER_DAY: u64 = 86_400_000;
const MILLIS_PER_MINUTE: u64 = 60_000;
const SECONDS_PER_DAY: i64 = 86_400;
const MONDAY_INDEX_OF_THE_EPOCH: u64 = 3;
const FIRST_YEAR: i64 = 1970;
const LAST_YEAR: i64 = 9999;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Weekday {
    #[serde(rename = "mon")]
    Monday,
    #[serde(rename = "tue")]
    Tuesday,
    #[serde(rename = "wed")]
    Wednesday,
    #[serde(rename = "thu")]
    Thursday,
    #[serde(rename = "fri")]
    Friday,
    #[serde(rename = "sat")]
    Saturday,
    #[serde(rename = "sun")]
    Sunday,
}

impl Weekday {
    pub const ALL: [Self; 7] = [
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
        Self::Sunday,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Monday => "mon",
            Self::Tuesday => "tue",
            Self::Wednesday => "wed",
            Self::Thursday => "thu",
            Self::Friday => "fri",
            Self::Saturday => "sat",
            Self::Sunday => "sun",
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DateError {
    #[error("write the date, the time and the offset, for example 2027-06-30T00:00:00Z")]
    NotAnOffsetDateTime,
    #[error("the date or the time does not exist")]
    Invalid,
    #[error("the year has to be between 1970 and 9999")]
    OutOfRange,
}

pub fn weekday_of(at: Timestamp) -> Weekday {
    let days = at.as_unix_millis() / MILLIS_PER_DAY;
    let index = (days + MONDAY_INDEX_OF_THE_EPOCH) % 7;
    Weekday::ALL[usize::try_from(index).unwrap_or(0)]
}

pub fn minute_of_day(at: Timestamp) -> u16 {
    u16::try_from(at.as_unix_millis() % MILLIS_PER_DAY / MILLIS_PER_MINUTE).unwrap_or(0)
}

pub fn days_in_month(year: i64, month: u32) -> u32 {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted.rem_euclid(400);
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days.saturating_add(719_468);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

pub fn timestamp_from_civil(civil: Civil, offset_minutes: i32) -> Result<Timestamp, DateError> {
    let valid = (1..=12).contains(&civil.month)
        && civil.day >= 1
        && civil.day <= days_in_month(civil.year, civil.month)
        && civil.hour <= 23
        && civil.minute <= 59
        && civil.second <= 59;
    if !valid {
        return Err(DateError::Invalid);
    }
    if !(FIRST_YEAR..=LAST_YEAR).contains(&civil.year) {
        return Err(DateError::OutOfRange);
    }
    let days = days_from_civil(civil.year, i64::from(civil.month), i64::from(civil.day));
    let seconds = days
        .checked_mul(SECONDS_PER_DAY)
        .and_then(|base| {
            base.checked_add(
                i64::from(civil.hour) * 3_600
                    + i64::from(civil.minute) * 60
                    + i64::from(civil.second)
                    - i64::from(offset_minutes) * 60,
            )
        })
        .ok_or(DateError::OutOfRange)?;
    let millis = seconds.checked_mul(1_000).ok_or(DateError::OutOfRange)?;
    u64::try_from(millis).map(Timestamp::from_unix_millis).map_err(|_| DateError::OutOfRange)
}

pub fn timestamp_from_toml(datetime: &Datetime) -> Result<Timestamp, DateError> {
    let (Some(date), Some(time), Some(offset)) = (datetime.date, datetime.time, datetime.offset)
    else {
        return Err(DateError::NotAnOffsetDateTime);
    };
    let offset_minutes = match offset {
        Offset::Z => 0,
        Offset::Custom { minutes } => i32::from(minutes),
    };
    timestamp_from_civil(
        Civil {
            year: i64::from(date.year),
            month: u32::from(date.month),
            day: u32::from(date.day),
            hour: u32::from(time.hour),
            minute: u32::from(time.minute),
            second: u32::from(time.second.unwrap_or(0)),
        },
        offset_minutes,
    )
}

pub fn format_utc(at: Timestamp) -> String {
    let seconds = at.as_unix_millis() / 1_000;
    let (year, month, day) = civil_from_days(i64::try_from(seconds / 86_400).unwrap_or(i64::MAX));
    let rest = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

pub fn parse_utc(text: &str) -> Result<Timestamp, DateError> {
    let bytes = text.as_bytes();
    let shape_is_right = bytes.len() == 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && bytes[19] == b'Z';
    if !shape_is_right {
        return Err(DateError::NotAnOffsetDateTime);
    }
    let number = |range: std::ops::Range<usize>| -> Result<u32, DateError> {
        let digits = &text[range];
        if digits.bytes().all(|byte| byte.is_ascii_digit()) {
            digits.parse().map_err(|_| DateError::Invalid)
        } else {
            Err(DateError::Invalid)
        }
    };
    timestamp_from_civil(
        Civil {
            year: i64::from(number(0..4)?),
            month: number(5..7)?,
            day: number(8..10)?,
            hour: number(11..13)?,
            minute: number(14..16)?,
            second: number(17..19)?,
        },
        0,
    )
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;
    use toml::value::Datetime;

    use super::{
        Civil, DateError, Weekday, days_in_month, format_utc, minute_of_day, parse_utc,
        timestamp_from_civil, timestamp_from_toml, weekday_of,
    };

    fn civil(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Civil {
        Civil { year, month, day, hour, minute, second }
    }

    #[test]
    fn known_instants_convert_both_ways() {
        let cases = [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600_000),
            ("2024-12-31T23:59:59Z", 1_735_689_599_000),
            ("2026-12-18T10:30:00Z", 1_797_589_800_000),
            ("2100-03-01T00:00:00Z", 4_107_542_400_000),
        ];
        for (text, millis) in cases {
            assert_eq!(parse_utc(text).unwrap().as_unix_millis(), millis, "{text}");
            assert_eq!(format_utc(Timestamp::from_unix_millis(millis)), text);
        }
    }

    #[test]
    fn weekdays_follow_the_calendar() {
        let cases = [
            ("1970-01-01T00:00:00Z", Weekday::Thursday),
            ("2000-01-01T00:00:00Z", Weekday::Saturday),
            ("2026-12-18T10:30:00Z", Weekday::Friday),
            ("2026-12-21T00:00:00Z", Weekday::Monday),
            ("2026-12-20T23:59:59Z", Weekday::Sunday),
        ];
        for (text, day) in cases {
            assert_eq!(weekday_of(parse_utc(text).unwrap()), day, "{text}");
        }
    }

    #[test]
    fn the_minute_of_the_day_counts_from_midnight() {
        assert_eq!(minute_of_day(parse_utc("2026-12-18T00:00:00Z").unwrap()), 0);
        assert_eq!(minute_of_day(parse_utc("2026-12-18T10:30:59Z").unwrap()), 630);
        assert_eq!(minute_of_day(parse_utc("2026-12-18T23:59:59Z").unwrap()), 1_439);
    }

    #[test]
    fn leap_years_follow_the_gregorian_rule() {
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 13), 0);
        assert!(parse_utc("2024-02-29T00:00:00Z").is_ok());
        assert_eq!(parse_utc("2026-02-29T00:00:00Z"), Err(DateError::Invalid));
    }

    #[test]
    fn offsets_shift_the_instant() {
        let utc = timestamp_from_civil(civil(2026, 12, 18, 12, 0, 0), 0).unwrap();
        let east = timestamp_from_civil(civil(2026, 12, 18, 15, 0, 0), 180).unwrap();
        let west = timestamp_from_civil(civil(2026, 12, 18, 9, 0, 0), -180).unwrap();
        assert_eq!(utc, east);
        assert_eq!(utc, west);
    }

    #[test]
    fn impossible_or_unrepresentable_dates_are_refused() {
        assert_eq!(timestamp_from_civil(civil(2026, 13, 1, 0, 0, 0), 0), Err(DateError::Invalid));
        assert_eq!(timestamp_from_civil(civil(2026, 0, 1, 0, 0, 0), 0), Err(DateError::Invalid));
        assert_eq!(timestamp_from_civil(civil(2026, 4, 31, 0, 0, 0), 0), Err(DateError::Invalid));
        assert_eq!(timestamp_from_civil(civil(2026, 1, 1, 24, 0, 0), 0), Err(DateError::Invalid));
        assert_eq!(timestamp_from_civil(civil(2026, 1, 1, 0, 60, 0), 0), Err(DateError::Invalid));
        assert_eq!(timestamp_from_civil(civil(2026, 1, 1, 0, 0, 60), 0), Err(DateError::Invalid));
        assert_eq!(
            timestamp_from_civil(civil(1969, 12, 31, 23, 59, 59), 0),
            Err(DateError::OutOfRange)
        );
        assert_eq!(
            timestamp_from_civil(civil(i64::MAX / 2, 1, 1, 0, 0, 0), 0),
            Err(DateError::OutOfRange)
        );
    }

    #[test]
    fn toml_datetimes_need_a_date_a_time_and_an_offset() {
        let full: Datetime = "2027-06-30T00:00:00Z".parse().unwrap();
        assert_eq!(timestamp_from_toml(&full), Ok(parse_utc("2027-06-30T00:00:00Z").unwrap()));
        let offset: Datetime = "2027-06-30T03:00:00+03:00".parse().unwrap();
        assert_eq!(timestamp_from_toml(&offset), timestamp_from_toml(&full));
        for text in ["2027-06-30", "2027-06-30T00:00:00", "12:00:00"] {
            let datetime: Datetime = text.parse().unwrap();
            assert_eq!(timestamp_from_toml(&datetime), Err(DateError::NotAnOffsetDateTime));
        }
    }

    #[test]
    fn utc_text_must_have_exactly_the_documented_shape() {
        for text in [
            "",
            "2026-12-18",
            "2026-12-18 10:30:00Z",
            "2026-12-18T10:30:00",
            "2026-12-18T10:30:00+00:00",
            "2026-12-18t10:30:00Z",
            "2026-12-18T10:30:0aZ",
            "+026-12-18T10:30:00Z",
        ] {
            assert!(parse_utc(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn formatting_and_parsing_agree_over_many_instants() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..2_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let seconds = state % 4_102_444_800;
            let at = Timestamp::from_unix_millis(seconds * 1_000);
            assert_eq!(parse_utc(&format_utc(at)).unwrap(), at);
        }
    }
}
