use std::fmt::Write as _;

use crate::error::HubError;

const MAX_PART_BYTES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) ms: u64,
    pub(crate) host: String,
    pub(crate) id: String,
}

fn malformed() -> HubError {
    HubError::Request("the cursor is not one this Hub issued".to_owned())
}

fn hex(text: &str) -> String {
    text.bytes().fold(String::with_capacity(text.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<String> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) || text.len() > MAX_PART_BYTES * 2 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

impl Cursor {
    pub(crate) fn start() -> Self {
        Self { ms: 0, host: String::new(), id: String::new() }
    }

    pub(crate) fn encode(&self) -> String {
        format!("{}.{}.{}", self.ms, hex(&self.host), hex(&self.id))
    }

    pub(crate) fn decode(text: &str) -> Result<Self, HubError> {
        let mut parts = text.split('.');
        let (Some(ms), Some(host), Some(id), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(malformed());
        };
        if ms.is_empty() || ms.len() > 20 || !ms.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(malformed());
        }
        Ok(Self {
            ms: ms.parse().map_err(|_| malformed())?,
            host: unhex(host).ok_or_else(malformed)?,
            id: unhex(id).ok_or_else(malformed)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Cursor;

    #[test]
    fn a_cursor_round_trips_text_with_dots_and_non_ascii_letters() {
        for (host, id) in [("h-1", "memory-1"), ("a.b", "c.d.e"), ("", ""), ("é", "日本")] {
            let cursor = Cursor { ms: 1_700_000_000_123, host: host.to_owned(), id: id.to_owned() };
            assert_eq!(Cursor::decode(&cursor.encode()).unwrap(), cursor);
        }
        assert_eq!(Cursor::decode(&Cursor::start().encode()).unwrap(), Cursor::start());
    }

    #[test]
    fn text_that_is_not_a_cursor_is_refused() {
        let long = format!("5.{}.00", "aa".repeat(129));
        for text in [
            "",
            "x",
            "1.2",
            "1.2.3.4",
            ".00.00",
            "-1.00.00",
            "1.0.00",
            "1.zz.00",
            "1.0g.00",
            "99999999999999999999999.00.00",
            "1.ff.00",
            "1.é.00",
            long.as_str(),
        ] {
            assert!(Cursor::decode(text).is_err(), "{text}");
        }
    }

    #[test]
    fn random_text_never_panics() {
        let alphabet: Vec<char> = "0123456789abcdef.-zZ é".chars().collect();
        let mut state = 7_u64;
        for _ in 0..3000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = usize::try_from(state % 40).unwrap();
            let text: String = (0..length)
                .map(|index| {
                    let pick = (state >> (index % 9 * 6)) & 0x3F;
                    alphabet[usize::try_from(pick).unwrap() % alphabet.len()]
                })
                .collect();
            let _ = Cursor::decode(&text);
        }
    }
}
