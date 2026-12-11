use std::error::Error;
use std::fmt;
use std::time::Duration;

const NANOS_PER_SECOND: u128 = 1_000_000_000;

const UNITS: [(&[&str], u128); 8] = [
    (&["ns", "nsec"], 1),
    (&["us", "usec", "µs"], 1_000),
    (&["ms", "msec"], 1_000_000),
    (&["s", "sec", "secs", "second", "seconds"], NANOS_PER_SECOND),
    (&["m", "min", "mins", "minute", "minutes"], 60 * NANOS_PER_SECOND),
    (&["h", "hr", "hrs", "hour", "hours"], 3_600 * NANOS_PER_SECOND),
    (&["d", "day", "days"], 86_400 * NANOS_PER_SECOND),
    (&["w", "week", "weeks"], 604_800 * NANOS_PER_SECOND),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseDurationError {
    Empty,
    MissingUnit(String),
    UnexpectedCharacter(char),
    UnknownUnit(String),
    Overflow,
}

impl fmt::Display for ParseDurationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the duration is empty"),
            Self::MissingUnit(number) => {
                write!(formatter, "the number {number} has no unit, write for example {number}s")
            }
            Self::UnexpectedCharacter(character) => {
                write!(formatter, "unexpected character {character:?} in the duration")
            }
            Self::UnknownUnit(unit) => {
                write!(formatter, "unknown unit {unit:?}, use ns, us, ms, s, m, h, d or w")
            }
            Self::Overflow => formatter.write_str("the duration is too large"),
        }
    }
}

impl Error for ParseDurationError {}

pub fn parse(text: &str) -> Result<Duration, ParseDurationError> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return Err(ParseDurationError::Empty);
    }
    let mut total: u128 = 0;
    while !rest.is_empty() {
        let (number, after_number) = split_number(rest)?;
        let (unit, remainder) = split_unit(number, after_number)?;
        let nanos =
            unit_nanos(unit).ok_or_else(|| ParseDurationError::UnknownUnit(unit.to_owned()))?;
        let value: u64 = number.parse().map_err(|_| ParseDurationError::Overflow)?;
        total = u128::from(value)
            .checked_mul(nanos)
            .and_then(|part| total.checked_add(part))
            .ok_or(ParseDurationError::Overflow)?;
        rest = remainder.trim_start();
    }
    let seconds =
        u64::try_from(total / NANOS_PER_SECOND).map_err(|_| ParseDurationError::Overflow)?;
    let nanos =
        u32::try_from(total % NANOS_PER_SECOND).map_err(|_| ParseDurationError::Overflow)?;
    Ok(Duration::new(seconds, nanos))
}

fn split_number(text: &str) -> Result<(&str, &str), ParseDurationError> {
    let end = text.find(|character: char| !character.is_ascii_digit()).unwrap_or(text.len());
    if end == 0 {
        let first = text.chars().next().unwrap_or(' ');
        return Err(ParseDurationError::UnexpectedCharacter(first));
    }
    Ok(text.split_at(end))
}

fn split_unit<'a>(number: &str, text: &'a str) -> Result<(&'a str, &'a str), ParseDurationError> {
    let Some(first) = text.chars().next() else {
        return Err(ParseDurationError::MissingUnit(number.to_owned()));
    };
    if !first.is_alphabetic() {
        return Err(ParseDurationError::UnexpectedCharacter(first));
    }
    let end = text.find(|character: char| !character.is_alphabetic()).unwrap_or(text.len());
    Ok(text.split_at(end))
}

fn unit_nanos(unit: &str) -> Option<u128> {
    UNITS.iter().find(|(names, _)| names.contains(&unit)).map(|(_, nanos)| *nanos)
}

pub fn format(duration: Duration) -> String {
    if duration.is_zero() {
        return "0s".to_owned();
    }
    let seconds = duration.as_secs();
    let nanos = u64::from(duration.subsec_nanos());
    let parts = [
        (seconds / 86_400, "d"),
        (seconds % 86_400 / 3_600, "h"),
        (seconds % 3_600 / 60, "m"),
        (seconds % 60, "s"),
        (nanos / 1_000_000, "ms"),
        (nanos / 1_000 % 1_000, "us"),
        (nanos % 1_000, "ns"),
    ];
    parts
        .iter()
        .filter(|(value, _)| *value > 0)
        .map(|(value, unit)| format!("{value}{unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub mod text {
    use std::fmt;
    use std::time::Duration;

    use serde::de::{self, Visitor};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::format(*value))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        struct DurationVisitor;

        impl Visitor<'_> for DurationVisitor {
            type Value = Duration;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a duration string such as \"10s\" or \"1m 30s\"")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Duration, E> {
                super::parse(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(DurationVisitor)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde::{Deserialize, Serialize};

    use super::{ParseDurationError, format, parse};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Holder {
        #[serde(with = "super::text")]
        wait: Duration,
    }

    #[test]
    fn parses_single_units() {
        assert_eq!(parse("10s"), Ok(Duration::from_secs(10)));
        assert_eq!(parse("500ms"), Ok(Duration::from_millis(500)));
        assert_eq!(parse("2m"), Ok(Duration::from_secs(120)));
        assert_eq!(parse("2h"), Ok(Duration::from_secs(7_200)));
        assert_eq!(parse("3d"), Ok(Duration::from_secs(259_200)));
        assert_eq!(parse("1w"), Ok(Duration::from_secs(604_800)));
        assert_eq!(parse("250us"), Ok(Duration::from_micros(250)));
        assert_eq!(parse("250µs"), Ok(Duration::from_micros(250)));
        assert_eq!(parse("7ns"), Ok(Duration::from_nanos(7)));
        assert_eq!(parse("0s"), Ok(Duration::ZERO));
    }

    #[test]
    fn parses_long_unit_names() {
        assert_eq!(parse("1second"), Ok(Duration::from_secs(1)));
        assert_eq!(parse("2minutes"), Ok(Duration::from_secs(120)));
        assert_eq!(parse("3hours"), Ok(Duration::from_secs(10_800)));
        assert_eq!(parse("4days"), Ok(Duration::from_secs(345_600)));
        assert_eq!(parse("2weeks"), Ok(Duration::from_secs(1_209_600)));
    }

    #[test]
    fn sums_components_with_or_without_spaces() {
        assert_eq!(parse("1m 30s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse("1m30s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse("  2d   4h  "), Ok(Duration::from_secs(2 * 86_400 + 4 * 3_600)));
        assert_eq!(parse("1s 1s"), Ok(Duration::from_secs(2)));
        assert_eq!(parse("1s 500ms"), Ok(Duration::from_millis(1_500)));
    }

    #[test]
    fn rejects_what_is_not_a_duration() {
        assert_eq!(parse(""), Err(ParseDurationError::Empty));
        assert_eq!(parse("   "), Err(ParseDurationError::Empty));
        assert_eq!(parse("10"), Err(ParseDurationError::MissingUnit("10".to_owned())));
        assert_eq!(parse("s"), Err(ParseDurationError::UnexpectedCharacter('s')));
        assert_eq!(parse("-5s"), Err(ParseDurationError::UnexpectedCharacter('-')));
        assert_eq!(parse("1.5s"), Err(ParseDurationError::UnexpectedCharacter('.')));
        assert_eq!(parse("5 s"), Err(ParseDurationError::UnexpectedCharacter(' ')));
        assert_eq!(parse("5x"), Err(ParseDurationError::UnknownUnit("x".to_owned())));
        assert_eq!(parse("5M"), Err(ParseDurationError::UnknownUnit("M".to_owned())));
        assert_eq!(parse("1s,2s"), Err(ParseDurationError::UnexpectedCharacter(',')));
    }

    #[test]
    fn rejects_values_that_do_not_fit() {
        assert_eq!(parse("18446744073709551616s"), Err(ParseDurationError::Overflow));
        assert_eq!(parse("18446744073709551615w"), Err(ParseDurationError::Overflow));
        assert_eq!(parse("18446744073709551615s"), Ok(Duration::from_secs(u64::MAX)));
    }

    #[test]
    fn formats_with_the_largest_units_first() {
        assert_eq!(format(Duration::ZERO), "0s");
        assert_eq!(format(Duration::from_secs(10)), "10s");
        assert_eq!(format(Duration::from_secs(90)), "1m 30s");
        assert_eq!(format(Duration::from_secs(3_725)), "1h 2m 5s");
        assert_eq!(format(Duration::from_secs(2 * 86_400 + 4 * 3_600)), "2d 4h");
        assert_eq!(format(Duration::from_secs(86_400)), "1d");
        assert_eq!(format(Duration::from_millis(1_500)), "1s 500ms");
        assert_eq!(format(Duration::new(0, 1_002_003)), "1ms 2us 3ns");
        assert_eq!(format(Duration::from_secs(7 * 86_400)), "7d");
    }

    #[test]
    fn formatting_and_parsing_round_trip() {
        let samples = [
            Duration::ZERO,
            Duration::from_nanos(1),
            Duration::from_micros(999),
            Duration::from_millis(1),
            Duration::from_secs(59),
            Duration::from_secs(61),
            Duration::from_secs(86_399),
            Duration::from_secs(86_400),
            Duration::new(123_456, 789_012_345),
            Duration::new(u64::MAX, 999_999_999),
        ];
        for sample in samples {
            assert_eq!(parse(&format(sample)), Ok(sample), "{sample:?}");
        }
    }

    #[test]
    fn errors_name_the_problem() {
        assert_eq!(
            parse("10").unwrap_err().to_string(),
            "the number 10 has no unit, write for example 10s"
        );
        assert_eq!(
            parse("5x").unwrap_err().to_string(),
            "unknown unit \"x\", use ns, us, ms, s, m, h, d or w"
        );
    }

    #[test]
    fn serde_uses_the_text_form() {
        let holder = Holder { wait: Duration::from_secs(90) };
        assert_eq!(serde_json::to_string(&holder).unwrap(), r#"{"wait":"1m 30s"}"#);
        assert_eq!(
            serde_json::from_str::<Holder>(r#"{"wait":"2h"}"#).unwrap().wait,
            Duration::from_secs(7_200)
        );
    }

    #[test]
    fn serde_rejects_numbers_and_bad_strings() {
        assert!(serde_json::from_str::<Holder>(r#"{"wait":10}"#).is_err());
        let error = serde_json::from_str::<Holder>(r#"{"wait":"10"}"#).unwrap_err().to_string();
        assert!(error.contains("has no unit"), "{error}");
    }
}
