use std::borrow::Cow;
use std::fmt;

use zeroize::Zeroizing;

use crate::secret::Secret;

pub const REDACTED: &str = "[redacted]";

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const LOWER_HEX: &[u8; 16] = b"0123456789abcdef";
const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";

#[derive(Default)]
pub struct Redactor {
    needles: Vec<Zeroizing<String>>,
}

impl Redactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn watch(&mut self, secret: &Secret) -> bool {
        if secret.is_empty() {
            return false;
        }
        let bytes = secret.expose_bytes();
        let mut forms: Vec<String> = Vec::with_capacity(5);
        if let Some(text) = secret.expose_text() {
            forms.push(text.to_owned());
            let escaped = json_escaped(text);
            if escaped != text {
                forms.push(escaped);
            }
        }
        forms.push(percent_encoded(bytes));
        forms.push(base64_encoded(bytes));
        forms.push(hex_encoded(bytes));
        for form in forms {
            if !form.is_empty() && !self.needles.iter().any(|known| known.as_str() == form) {
                self.needles.push(Zeroizing::new(form));
            }
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.needles.is_empty()
    }

    pub fn contains(&self, text: &str) -> bool {
        self.needles.iter().any(|needle| text.contains(needle.as_str()))
    }

    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut ranges: Vec<(usize, usize)> = self
            .needles
            .iter()
            .flat_map(|needle| {
                text.match_indices(needle.as_str())
                    .map(|(start, found)| (start, start + found.len()))
            })
            .collect();
        if ranges.is_empty() {
            return Cow::Borrowed(text);
        }
        ranges.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        let mut output = String::with_capacity(text.len());
        let mut cursor = 0;
        for (start, end) in merged {
            output.push_str(&text[cursor..start]);
            output.push_str(REDACTED);
            cursor = end;
        }
        output.push_str(&text[cursor..]);
        Cow::Owned(output)
    }
}

impl fmt::Debug for Redactor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Redactor").field("watching", &!self.needles.is_empty()).finish()
    }
}

fn json_escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn push_hex(output: &mut String, byte: u8, digits: &[u8; 16]) {
    output.push(char::from(digits[usize::from(byte >> 4)]));
    output.push(char::from(digits[usize::from(byte & 0x0f)]));
}

fn percent_encoded(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len());
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(*byte));
        } else {
            encoded.push('%');
            push_hex(&mut encoded, *byte, UPPER_HEX);
        }
    }
    encoded
}

fn hex_encoded(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        push_hex(&mut encoded, *byte, LOWER_HEX);
    }
    encoded
}

fn base64_encoded(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        let value = (u32::from(first) << 16)
            | (u32::from(second.unwrap_or(0)) << 8)
            | u32::from(third.unwrap_or(0));
        let sextet =
            |shift: u32| char::from(BASE64[usize::try_from((value >> shift) & 0x3f).unwrap_or(0)]);
        encoded.push(sextet(18));
        encoded.push(sextet(12));
        encoded.push(if second.is_some() { sextet(6) } else { '=' });
        encoded.push(if third.is_some() { sextet(0) } else { '=' });
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{REDACTED, Redactor, base64_encoded, hex_encoded, percent_encoded};
    use crate::Secret;

    fn watching(value: &str) -> Redactor {
        let mut redactor = Redactor::new();
        assert!(redactor.watch(&Secret::from_text(value)));
        redactor
    }

    #[test]
    fn the_value_is_replaced_wherever_it_appears() {
        let redactor = watching("sk-test-0123456789");
        let text = "Authorization: Bearer sk-test-0123456789 and again sk-test-0123456789.";
        let redacted = redactor.redact(text);
        assert_eq!(redacted, format!("Authorization: Bearer {REDACTED} and again {REDACTED}."));
        assert!(redactor.contains(text));
        assert!(!redactor.contains(&redacted));
    }

    #[test]
    fn text_without_the_value_is_returned_as_it_is() {
        let redactor = watching("sk-test-0123456789");
        assert!(matches!(redactor.redact("nothing here"), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn common_encodings_of_the_value_are_redacted_too() {
        let secret = "sk/test+0123456789=ab";
        let redactor = watching(secret);
        for form in [
            secret.to_owned(),
            percent_encoded(secret.as_bytes()),
            base64_encoded(secret.as_bytes()),
            hex_encoded(secret.as_bytes()),
        ] {
            let text = format!("echo: {form} end");
            assert_eq!(redactor.redact(&text), format!("echo: {REDACTED} end"), "{form}");
        }
    }

    #[test]
    fn the_json_escaped_form_is_redacted() {
        let redactor = watching("pa\"ss\\word-0123");
        let body = r#"{"error":"bad key pa\"ss\\word-0123"}"#;
        assert!(!redactor.redact(body).contains("word-0123"));
    }

    #[test]
    fn several_secrets_and_overlaps_are_redacted_in_one_pass() {
        let mut redactor = Redactor::new();
        redactor.watch(&Secret::from_text("abcdefgh-one"));
        redactor.watch(&Secret::from_text("fgh-one-and-two"));
        let redacted = redactor.redact("x abcdefgh-one-and-two y");
        assert_eq!(redacted, format!("x {REDACTED} y"));
    }

    #[test]
    fn an_empty_secret_is_not_watched() {
        let mut redactor = Redactor::new();
        assert!(!redactor.watch(&Secret::from_text("")));
        assert!(redactor.is_empty());
        assert_eq!(redactor.redact("anything"), "anything");
    }

    #[test]
    fn the_placeholder_is_not_matched_again() {
        let redactor = watching("redacted");
        let redacted = redactor.redact("a redacted b");
        assert_eq!(redacted, format!("a {REDACTED} b"));
    }

    #[test]
    fn debug_shows_nothing_about_the_values() {
        let redactor = watching("sk-test-0123456789");
        let shown = format!("{redactor:?}");
        assert!(!shown.contains("0123456789"));
        assert!(!shown.contains("c2stdGVzdC"));
    }

    #[test]
    fn base64_matches_the_standard_alphabet_with_padding() {
        assert_eq!(base64_encoded(b""), "");
        assert_eq!(base64_encoded(b"f"), "Zg==");
        assert_eq!(base64_encoded(b"fo"), "Zm8=");
        assert_eq!(base64_encoded(b"foo"), "Zm9v");
        assert_eq!(base64_encoded(b"foobar"), "Zm9vYmFy");
    }
}
