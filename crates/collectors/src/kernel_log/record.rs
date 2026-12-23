use std::str;

use thiserror::Error;

pub const MAX_RECORD_BYTES: usize = 8_192;
const MAX_HEADER_BYTES: usize = 96;
const MAX_MESSAGE_BYTES: usize = 1_024;
const MAX_CONTEXT_PAIRS: usize = 8;
const MAX_CONTEXT_BYTES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub facility: u8,
    pub level: u8,
    pub sequence: u64,
    pub micros: u64,
    pub fragment: bool,
    pub message: String,
    pub truncated: bool,
    pub context: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum RecordError {
    #[error("the record is empty")]
    Empty,
    #[error("the record has no ';' after its header")]
    NoSeparator,
    #[error("the record header is longer than {MAX_HEADER_BYTES} bytes")]
    HeaderTooLong,
    #[error("the record header is not priority, sequence, time and flags")]
    BadHeader,
    #[error("the record text is not valid UTF-8")]
    NotUtf8,
}

pub fn parse(bytes: &[u8]) -> Result<Record, RecordError> {
    if bytes.is_empty() {
        return Err(RecordError::Empty);
    }
    let window = &bytes[..bytes.len().min(MAX_HEADER_BYTES + 1)];
    let Some(separator) = window.iter().position(|byte| *byte == b';') else {
        return Err(if bytes.len() > MAX_HEADER_BYTES {
            RecordError::HeaderTooLong
        } else {
            RecordError::NoSeparator
        });
    };
    let header = str::from_utf8(&bytes[..separator]).map_err(|_| RecordError::BadHeader)?;
    let mut fields = header.split(',');
    let priority: u32 = number(fields.next())?;
    let sequence: u64 = number(fields.next())?;
    let micros: u64 = number(fields.next())?;
    let flags = fields.next().filter(|flags| !flags.is_empty()).ok_or(RecordError::BadHeader)?;
    let mut lines = bytes[separator + 1..].split(|byte| *byte == b'\n');
    let text = lines.next().unwrap_or_default();
    let (message, truncated) = bounded(text)?;
    let context = lines.filter_map(context_pair).take(MAX_CONTEXT_PAIRS).collect();
    Ok(Record {
        facility: u8::try_from(priority >> 3).unwrap_or(u8::MAX),
        level: u8::try_from(priority & 7).unwrap_or(u8::MAX),
        sequence,
        micros,
        fragment: flags.starts_with('c'),
        message,
        truncated,
        context,
    })
}

fn number<T: str::FromStr>(field: Option<&str>) -> Result<T, RecordError> {
    field
        .filter(|field| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|field| field.parse().ok())
        .ok_or(RecordError::BadHeader)
}

fn bounded(text: &[u8]) -> Result<(String, bool), RecordError> {
    let text = str::from_utf8(text).map_err(|_| RecordError::NotUtf8)?;
    let mut end = text.len().min(MAX_MESSAGE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok((clean(&text[..end]), end < text.len()))
}

fn clean(text: &str) -> String {
    text.chars().map(|character| if character.is_control() { '?' } else { character }).collect()
}

fn context_pair(line: &[u8]) -> Option<(String, String)> {
    let line = str::from_utf8(line.strip_prefix(b" ")?).ok()?;
    let (key, value) = line.split_once('=')?;
    let valid = !key.is_empty()
        && key.len() <= 32
        && key
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
    if !valid {
        return None;
    }
    let mut end = value.len().min(MAX_CONTEXT_BYTES);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Some((key.to_owned(), clean(&value[..end])))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use super::{MAX_HEADER_BYTES, MAX_MESSAGE_BYTES, Record, RecordError, parse};

    fn ok(text: &str) -> Record {
        parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn a_plain_record_gives_its_numbers_and_its_text() {
        let record = ok("6,339,5140900,-;NET: Registered protocol family 10\n");
        assert_eq!((record.facility, record.level), (0, 6));
        assert_eq!(record.sequence, 339);
        assert_eq!(record.micros, 5_140_900);
        assert!(!record.fragment && !record.truncated);
        assert_eq!(record.message, "NET: Registered protocol family 10");
        assert_eq!(record.context, Vec::new());
    }

    #[test]
    fn the_priority_splits_into_facility_and_level() {
        let record = ok("30,1,2,-;udevd[80]: starting version 181\n");
        assert_eq!((record.facility, record.level), (3, 6));
        let record = ok("191,1,2,-;x\n");
        assert_eq!((record.facility, record.level), (23, 7));
    }

    #[test]
    fn continuation_lines_become_context_pairs() {
        let record = ok(
            "7,160,424069,-;pci_root PNP0A03:00: host bridge window\n SUBSYSTEM=acpi\n DEVICE=+acpi:PNP0A03:00\n",
        );
        assert_eq!(record.message, "pci_root PNP0A03:00: host bridge window");
        assert_eq!(
            record.context,
            [
                ("SUBSYSTEM".to_owned(), "acpi".to_owned()),
                ("DEVICE".to_owned(), "+acpi:PNP0A03:00".to_owned()),
            ]
        );
    }

    #[test]
    fn a_fragment_flag_is_read_and_unknown_flags_and_fields_are_ignored() {
        assert!(ok("6,1,2,c;part\n").fragment);
        assert!(!ok("6,1,2,-;whole\n").fragment);
        let record = ok("6,1,2,-,future=1,more;text\n");
        assert_eq!(record.message, "text");
        assert!(!ok("6,1,2,z;text\n").fragment);
    }

    #[test]
    fn the_text_keeps_its_escapes_and_a_semicolon_inside_it() {
        let record = ok("6,1,2,-;a;b \\x08 c\\x5c\n");
        assert_eq!(record.message, "a;b \\x08 c\\x5c");
    }

    #[test]
    fn a_record_without_a_trailing_newline_still_parses() {
        assert_eq!(ok("6,1,2,-;no newline").message, "no newline");
        assert_eq!(ok("6,1,2,-;\n").message, "");
    }

    #[test]
    fn raw_control_characters_are_replaced_so_a_fake_device_cannot_inject_lines() {
        let record = parse(b"6,1,2,-;start \x1b[31mred\x07 end\r\n").unwrap();
        assert_eq!(record.message, "start ?[31mred? end?");
        let record = parse(b"6,1,2,-;x\n KEY=a\x1bb\n").unwrap();
        assert_eq!(record.context, [("KEY".to_owned(), "a?b".to_owned())]);
    }

    #[test]
    fn malformed_records_are_rejected_with_the_reason() {
        assert_eq!(parse(b""), Err(RecordError::Empty));
        assert_eq!(parse(b"6,1,2,-"), Err(RecordError::NoSeparator));
        assert_eq!(parse(b"6,1,2;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"a,1,2,-;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"6,-1,2,-;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"6,1,,-;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"6,1,2,;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"6,99999999999999999999999,2,-;x"), Err(RecordError::BadHeader));
        assert_eq!(parse(b"6,1,2,-;\xff\xfe"), Err(RecordError::NotUtf8));
        assert_eq!(parse(b"\xff,1,2,-;x"), Err(RecordError::BadHeader));
        let long = vec![b'1'; MAX_HEADER_BYTES + 10];
        assert_eq!(parse(&long), Err(RecordError::HeaderTooLong));
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary_and_marked() {
        let mut text = String::from("6,1,2,-;");
        text.push_str(&"é".repeat(MAX_MESSAGE_BYTES));
        let record = parse(text.as_bytes()).unwrap();
        assert!(record.truncated);
        assert!(record.message.len() <= MAX_MESSAGE_BYTES);
        assert!(record.message.chars().all(|character| character == 'é'));
    }

    #[test]
    fn context_is_bounded_in_count_key_shape_and_value_length() {
        let mut text = String::from("6,1,2,-;x\n");
        for index in 0..20 {
            writeln!(text, " KEY{index}=v").unwrap();
        }
        text.push_str(" lower=ignored\n =novalue\n NOEQUALS\n");
        writeln!(text, " LONG={}", "y".repeat(1_000)).unwrap();
        let record = parse(text.as_bytes()).unwrap();
        assert_eq!(record.context.len(), 8);
        let long = parse(format!("6,1,2,-;x\n LONG={}\n", "y".repeat(1_000)).as_bytes()).unwrap();
        assert_eq!(long.context[0].1.len(), 128);
    }

    #[test]
    fn random_bytes_and_damaged_records_never_panic() {
        let valid = b"3,1234,5678901,-;Out of memory: Killed process 42 (a) total-vm:1kB, anon-rss:1kB, file-rss:0kB, shmem-rss:0kB, UID:0 pgtables:4kB oom_score_adj:0\n SUBSYSTEM=x\n";
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for length in 0..valid.len() {
            let _ = parse(&valid[..length]);
        }
        for _ in 0..4_000 {
            let mut damaged = valid.to_vec();
            for _ in 0..=(next() % 6) {
                let at = usize::try_from(next() % u64::try_from(damaged.len()).unwrap()).unwrap();
                damaged[at] = u8::try_from(next() % 256).unwrap();
            }
            let _ = parse(&damaged);
            let cut = usize::try_from(next() % u64::try_from(damaged.len()).unwrap()).unwrap();
            let _ = parse(&damaged[..cut]);
        }
        for _ in 0..4_000 {
            let length = usize::try_from(next() % 300).unwrap();
            let bytes: Vec<u8> = (0..length).map(|_| u8::try_from(next() % 256).unwrap()).collect();
            let _ = parse(&bytes);
        }
        let _ = parse(&vec![b';'; 100_000]);
        let _ = parse(&vec![b' '; 100_000]);
    }
}
