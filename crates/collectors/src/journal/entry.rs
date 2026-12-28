use serde_json::{Map, Value};

pub(crate) const MAX_LINE_BYTES: usize = 64 * 1024;
pub(crate) const MAX_CURSOR_BYTES: usize = 512;
const MAX_FIELDS: usize = 64;
const MAX_UNIT_BYTES: usize = 256;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;

const UNIT_FAILED_ID: &str = "d9b373ed55a64feb8242e02dbe79a49c";
const JOB_FAILED_ID: &str = "be02cf6855d2428ba40df7e9d022f03d";
const RESTART_SCHEDULED_ID: &str = "5eb03494b6584870a536b337290809b3";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    UnitFailed,
    JobFailed,
    RestartScheduled,
}

impl Signal {
    fn from_id(id: &str) -> Option<Self> {
        [
            (UNIT_FAILED_ID, Self::UnitFailed),
            (JOB_FAILED_ID, Self::JobFailed),
            (RESTART_SCHEDULED_ID, Self::RestartScheduled),
        ]
        .into_iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(id))
        .map(|(_, signal)| signal)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) cursor: String,
    pub(crate) priority: Option<u8>,
    pub(crate) unit: Option<String>,
    pub(crate) signal: Option<Signal>,
    pub(crate) realtime_micros: Option<u64>,
    pub(crate) message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParseError {
    NotJson,
    NotAnObject,
    TooManyFields,
    MissingCursor,
    InvalidCursor,
}

pub(crate) fn valid_cursor(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_CURSOR_BYTES
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'=' | b';' | b'_'))
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    match map.get(key)? {
        Value::String(text) => Some(text),
        Value::Array(items) => match items.first() {
            Some(Value::String(text)) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

fn cut(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

pub(crate) fn parse_line(line: &[u8], keep_message: bool) -> Result<Entry, ParseError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(ParseError::NotJson);
    }
    let value: Value = serde_json::from_slice(line).map_err(|_| ParseError::NotJson)?;
    let Value::Object(map) = value else { return Err(ParseError::NotAnObject) };
    if map.len() > MAX_FIELDS {
        return Err(ParseError::TooManyFields);
    }
    let cursor = text(&map, "__CURSOR").ok_or(ParseError::MissingCursor)?;
    if !valid_cursor(cursor) {
        return Err(ParseError::InvalidCursor);
    }
    Ok(Entry {
        cursor: cursor.to_owned(),
        priority: text(&map, "PRIORITY")
            .and_then(|priority| priority.parse::<u8>().ok())
            .filter(|priority| *priority <= 7),
        unit: text(&map, "_SYSTEMD_UNIT")
            .filter(|unit| !unit.is_empty() && unit.len() <= MAX_UNIT_BYTES)
            .map(str::to_owned),
        signal: text(&map, "MESSAGE_ID").and_then(Signal::from_id),
        realtime_micros: text(&map, "__REALTIME_TIMESTAMP").and_then(|micros| micros.parse().ok()),
        message: keep_message
            .then(|| {
                text(&map, "MESSAGE").map(|message| cut(message, MAX_MESSAGE_BYTES).to_owned())
            })
            .flatten(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Entry, MAX_LINE_BYTES, ParseError, Signal, parse_line, valid_cursor};

    fn parse(line: &str) -> Result<Entry, ParseError> {
        parse_line(line.as_bytes(), true)
    }

    #[test]
    fn a_complete_entry_is_read_field_by_field() {
        let entry = parse(
            r#"{"__CURSOR":"s=a1;i=2f;b=c3","__REALTIME_TIMESTAMP":"1700000000123456","PRIORITY":"3","_SYSTEMD_UNIT":"app.service","MESSAGE_ID":"D9B373ED55A64FEB8242E02DBE79A49C","MESSAGE":"it failed","_BOOT_ID":"x"}"#,
        )
        .unwrap();
        assert_eq!(entry.cursor, "s=a1;i=2f;b=c3");
        assert_eq!(entry.priority, Some(3));
        assert_eq!(entry.unit.as_deref(), Some("app.service"));
        assert_eq!(entry.signal, Some(Signal::UnitFailed));
        assert_eq!(entry.realtime_micros, Some(1_700_000_000_123_456));
        assert_eq!(entry.message.as_deref(), Some("it failed"));
    }

    #[test]
    fn the_three_signals_have_their_catalog_ids() {
        let id = |id: &str| {
            parse(&format!(r#"{{"__CURSOR":"s=1","MESSAGE_ID":"{id}"}}"#)).unwrap().signal
        };
        assert_eq!(id("be02cf6855d2428ba40df7e9d022f03d"), Some(Signal::JobFailed));
        assert_eq!(id("5eb03494b6584870a536b337290809b3"), Some(Signal::RestartScheduled));
        assert_eq!(id("d9b373ed55a64feb8242e02dbe79a49c"), Some(Signal::UnitFailed));
        assert_eq!(id("98e322203f7a4ed290d09fe03c09fe15"), None);
        assert_eq!(id(""), None);
    }

    #[test]
    fn missing_or_odd_fields_are_absent_and_never_defaulted() {
        let entry =
            parse(r#"{"__CURSOR":"s=1","PRIORITY":"9","_SYSTEMD_UNIT":null,"MESSAGE":[1,2,3]}"#)
                .unwrap();
        assert_eq!(entry.priority, None);
        assert_eq!(entry.unit, None);
        assert_eq!(entry.message, None);
        assert_eq!(entry.realtime_micros, None);
        let words = parse(r#"{"__CURSOR":"s=1","PRIORITY":"six"}"#).unwrap();
        assert_eq!(words.priority, None);
    }

    #[test]
    fn a_repeated_field_uses_its_first_text_value() {
        let entry = parse(r#"{"__CURSOR":["s=1","s=2"],"PRIORITY":["4","6"]}"#).unwrap();
        assert_eq!(entry.cursor, "s=1");
        assert_eq!(entry.priority, Some(4));
    }

    #[test]
    fn the_message_is_only_kept_when_it_is_asked_for() {
        let line = br#"{"__CURSOR":"s=1","MESSAGE":"secret text"}"#;
        assert_eq!(parse_line(line, false).unwrap().message, None);
        assert_eq!(parse_line(line, true).unwrap().message.as_deref(), Some("secret text"));
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary() {
        let message = "é".repeat(20_000);
        let line = format!(r#"{{"__CURSOR":"s=1","MESSAGE":"{message}"}}"#);
        let entry = parse(&line).unwrap();
        assert_eq!(entry.message.unwrap().len(), 16 * 1024);
    }

    #[test]
    fn lines_that_are_not_entries_are_refused() {
        assert_eq!(parse("-- No entries --"), Err(ParseError::NotJson));
        assert_eq!(parse(""), Err(ParseError::NotJson));
        assert_eq!(parse("[1,2]"), Err(ParseError::NotAnObject));
        assert_eq!(parse("\"text\""), Err(ParseError::NotAnObject));
        assert_eq!(parse(r#"{"PRIORITY":"3"}"#), Err(ParseError::MissingCursor));
        assert_eq!(parse(r#"{"__CURSOR":7}"#), Err(ParseError::MissingCursor));
        assert_eq!(parse(r#"{"__CURSOR":"s=1 --other"}"#), Err(ParseError::InvalidCursor));
        assert_eq!(parse(r#"{"__CURSOR":"-s"}"#), Err(ParseError::InvalidCursor));
        assert_eq!(parse(r#"{"__CURSOR":""}"#), Err(ParseError::InvalidCursor));
        assert_eq!(parse(r#"{"__CURSOR":"s=1""#), Err(ParseError::NotJson));
        assert_eq!(parse(r#"{"__CURSOR":"s=1"} trailing"#), Err(ParseError::NotJson));
    }

    #[test]
    fn too_many_fields_and_oversized_lines_are_refused() {
        let fields: Vec<String> = (0..80).map(|index| format!("\"F{index}\":\"v\"")).collect();
        let many = format!("{{\"__CURSOR\":\"s=1\",{}}}", fields.join(","));
        assert_eq!(parse(&many), Err(ParseError::TooManyFields));
        let long = format!(r#"{{"__CURSOR":"s=1","MESSAGE":"{}"}}"#, "x".repeat(MAX_LINE_BYTES));
        assert_eq!(parse(&long), Err(ParseError::NotJson));
    }

    #[test]
    fn deep_nesting_is_an_error_and_not_a_crash() {
        let nested = format!("{}1{}", "[".repeat(5_000), "]".repeat(5_000));
        assert_eq!(parse(&nested), Err(ParseError::NotJson));
        let object = format!(r#"{{"__CURSOR":"s=1","X":{}1{}}}"#, "[".repeat(300), "]".repeat(300));
        assert_eq!(parse(&object), Err(ParseError::NotJson));
    }

    #[test]
    fn cursors_have_a_strict_alphabet_and_length() {
        assert!(valid_cursor("s=3d5c;i=4a1;b=9f;m=1a2;t=5e;x=7"));
        assert!(!valid_cursor(""));
        assert!(!valid_cursor("s=1\n"));
        assert!(!valid_cursor("s=1 s=2"));
        assert!(!valid_cursor("--help"));
        assert!(!valid_cursor(&"a".repeat(513)));
        assert!(valid_cursor(&"a".repeat(512)));
    }
}
