use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

const DIGITS: &[u8; 16] = b"0123456789abcdef";

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

pub fn valid_identifier(text: &str) -> bool {
    let mut characters = text.chars();
    matches!(characters.next(), Some(first) if first.is_ascii_lowercase())
        && text.len() <= 48
        && text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !text.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::{hex, sha256_hex, valid_identifier};

    #[test]
    fn hex_encodes_every_byte() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }

    #[test]
    fn a_digest_is_sixty_four_hex_characters() {
        let digest = sha256_hex(b"abc");
        assert_eq!(digest.len(), 64);
        assert!(digest.starts_with("ba7816bf"));
    }

    #[test]
    fn identifiers_are_lower_case_kebab() {
        assert!(valid_identifier("cpu-runaway"));
        assert!(valid_identifier("a1"));
        assert!(!valid_identifier("Cpu"));
        assert!(!valid_identifier("-x"));
        assert!(!valid_identifier("x-"));
        assert!(!valid_identifier(""));
        assert!(!valid_identifier("a_b"));
        assert!(!valid_identifier(&"a".repeat(49)));
    }
}
