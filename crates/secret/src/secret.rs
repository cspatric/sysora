use std::fmt;
use std::io::Read;

use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::error::SecretError;

pub const MAX_SECRET_BYTES: usize = 8192;

pub struct Secret {
    bytes: Zeroizing<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueProblem {
    Empty,
    MultipleLines,
    InvalidCharacters,
}

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes: Zeroizing::new(bytes) }
    }

    pub fn from_text(text: &str) -> Self {
        Self::new(text.as_bytes().to_vec())
    }

    pub fn read_from(reader: impl Read, limit: usize) -> Result<Self, SecretError> {
        let mut buffer = Zeroizing::new(Vec::with_capacity(limit.saturating_add(1)));
        let wanted = u64::try_from(limit.saturating_add(1)).unwrap_or(u64::MAX);
        reader.take(wanted).read_to_end(&mut buffer).map_err(SecretError::Read)?;
        if buffer.len() > limit {
            return Err(SecretError::TooLongValue { limit });
        }
        Ok(Self::new(std::mem::take(&mut *buffer)))
    }

    pub fn expose_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn expose_text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok()
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn matches(&self, candidate: &[u8]) -> bool {
        bool::from(self.bytes.as_slice().ct_eq(candidate))
    }

    pub fn wipe(&mut self) {
        self.bytes.zeroize();
    }

    pub(crate) fn trim_final_newline(&mut self) {
        if self.bytes.last() == Some(&b'\n') {
            self.bytes.pop();
            if self.bytes.last() == Some(&b'\r') {
                self.bytes.pop();
            }
        }
    }

    pub(crate) fn problem(&self) -> Option<ValueProblem> {
        if self.bytes.is_empty() {
            return Some(ValueProblem::Empty);
        }
        if self.bytes.iter().any(|byte| matches!(byte, b'\n' | b'\r')) {
            return Some(ValueProblem::MultipleLines);
        }
        if self.bytes.iter().any(|byte| !(0x21..=0x7e).contains(byte)) {
            return Some(ValueProblem::InvalidCharacters);
        }
        None
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        self.matches(&other.bytes)
    }
}

impl Eq for Secret {}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{MAX_SECRET_BYTES, Secret, ValueProblem};
    use crate::SecretError;

    #[test]
    fn debug_never_shows_the_value() {
        let secret = Secret::from_text("sk-test-0123456789");
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        assert_eq!(format!("{secret:#?}"), "Secret(<redacted>)");
        assert!(!format!("{:?}", Some(&secret)).contains("0123456789"));
    }

    #[test]
    fn secrets_compare_by_content() {
        let one = Secret::from_text("alpha-bravo");
        assert_eq!(one, Secret::from_text("alpha-bravo"));
        assert_ne!(one, Secret::from_text("alpha-bravx"));
        assert_ne!(one, Secret::from_text("alpha-brav"));
        assert_ne!(one, Secret::from_text(""));
        assert!(one.matches(b"alpha-bravo"));
        assert!(!one.matches(b"alpha-brav0"));
    }

    #[test]
    fn wiping_empties_the_secret() {
        let mut secret = Secret::from_text("alpha-bravo");
        secret.wipe();
        assert!(secret.is_empty());
        assert_eq!(secret.len(), 0);
        assert_eq!(secret.expose_bytes(), b"");
    }

    #[test]
    fn reading_is_bounded_by_the_limit() {
        let within = Secret::read_from(Cursor::new(vec![b'a'; 16]), 16).unwrap();
        assert_eq!(within.len(), 16);
        let over = Secret::read_from(Cursor::new(vec![b'a'; 17]), 16);
        assert!(matches!(over, Err(SecretError::TooLongValue { limit: 16 })));
        let endless = Secret::read_from(std::io::repeat(b'a'), MAX_SECRET_BYTES);
        assert!(matches!(endless, Err(SecretError::TooLongValue { .. })));
    }

    #[test]
    fn a_final_newline_is_trimmed_once() {
        let mut secret = Secret::from_text("key\n");
        secret.trim_final_newline();
        assert_eq!(secret.expose_bytes(), b"key");
        let mut windows = Secret::from_text("key\r\n");
        windows.trim_final_newline();
        assert_eq!(windows.expose_bytes(), b"key");
        let mut twice = Secret::from_text("key\n\n");
        twice.trim_final_newline();
        assert_eq!(twice.expose_bytes(), b"key\n");
    }

    #[test]
    fn a_value_is_a_single_visible_token() {
        assert_eq!(Secret::from_text("sk-abc_123.XYZ").problem(), None);
        assert_eq!(Secret::from_text("").problem(), Some(ValueProblem::Empty));
        assert_eq!(Secret::from_text("a\nb").problem(), Some(ValueProblem::MultipleLines));
        assert_eq!(Secret::from_text("a b").problem(), Some(ValueProblem::InvalidCharacters));
        assert_eq!(Secret::from_text("a\u{7}b").problem(), Some(ValueProblem::InvalidCharacters));
        assert_eq!(Secret::from_text("caf\u{e9}").problem(), Some(ValueProblem::InvalidCharacters));
    }

    #[test]
    fn text_is_available_only_for_valid_utf8() {
        assert_eq!(Secret::from_text("abc").expose_text(), Some("abc"));
        assert_eq!(Secret::new(vec![0xff, 0xfe]).expose_text(), None);
    }
}
