#[derive(Clone, Copy, Debug)]
pub(crate) struct Charset([bool; 256]);

impl Charset {
    pub(crate) const fn new(ranges: &[(u8, u8)]) -> Self {
        let mut table = [false; 256];
        let mut index = 0;
        while index < ranges.len() {
            let (low, high) = ranges[index];
            let mut byte = low as usize;
            while byte <= high as usize {
                table[byte] = true;
                byte += 1;
            }
            index += 1;
        }
        Self(table)
    }

    pub(crate) const fn contains(&self, byte: u8) -> bool {
        self.0[byte as usize]
    }
}

pub(crate) const ALPHANUMERIC: Charset = Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z')]);

pub(crate) const URL_SAFE: Charset =
    Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'-', b'-'), (b'_', b'_')]);

pub(crate) const ALPHANUMERIC_UNDERSCORE: Charset =
    Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'_', b'_')]);

pub(crate) const ALPHANUMERIC_DASH: Charset =
    Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'-', b'-')]);

pub(crate) const URL_SAFE_DOT: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'-', b'-'),
    (b'_', b'_'),
    (b'.', b'.'),
]);

pub(crate) const UPPER_DIGIT: Charset = Charset::new(&[(b'0', b'9'), (b'A', b'Z')]);

pub(crate) const HEX: Charset = Charset::new(&[(b'0', b'9'), (b'a', b'f'), (b'A', b'F')]);

pub(crate) const PATH_SAFE: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'-', b'-'),
    (b'_', b'_'),
    (b'/', b'/'),
]);

pub(crate) const TOKEN68: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'-', b'-'),
    (b'.', b'.'),
    (b'_', b'_'),
    (b'~', b'~'),
    (b'+', b'+'),
    (b'/', b'/'),
]);

pub(crate) const BASE64: Charset =
    Charset::new(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z'), (b'+', b'+'), (b'/', b'/')]);

pub(crate) const KEY_NAME: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'-', b'-'),
    (b'_', b'_'),
    (b'.', b'.'),
]);

pub(crate) const ENTROPY_ALPHABET: Charset = Charset::new(&[
    (b'0', b'9'),
    (b'A', b'Z'),
    (b'a', b'z'),
    (b'-', b'-'),
    (b'_', b'_'),
    (b'+', b'+'),
    (b'/', b'/'),
]);

pub(crate) const fn is_alphanumeric(byte: u8) -> bool {
    ALPHANUMERIC.contains(byte)
}

pub(crate) const fn is_horizontal_space(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

#[cfg(test)]
mod tests {
    use super::{ALPHANUMERIC, HEX, URL_SAFE, is_alphanumeric, is_horizontal_space};

    #[test]
    fn alphanumeric_covers_exactly_the_ascii_letters_and_digits() {
        for byte in 0..=u8::MAX {
            assert_eq!(ALPHANUMERIC.contains(byte), byte.is_ascii_alphanumeric(), "{byte}");
            assert_eq!(is_alphanumeric(byte), byte.is_ascii_alphanumeric(), "{byte}");
        }
    }

    #[test]
    fn hex_matches_the_ascii_hex_digits() {
        for byte in 0..=u8::MAX {
            assert_eq!(HEX.contains(byte), byte.is_ascii_hexdigit(), "{byte}");
        }
    }

    #[test]
    fn url_safe_adds_dash_and_underscore() {
        assert!(URL_SAFE.contains(b'-'));
        assert!(URL_SAFE.contains(b'_'));
        assert!(!URL_SAFE.contains(b'+'));
        assert!(!URL_SAFE.contains(b'/'));
    }

    #[test]
    fn horizontal_space_is_space_and_tab_only() {
        assert!(is_horizontal_space(b' '));
        assert!(is_horizontal_space(b'\t'));
        assert!(!is_horizontal_space(b'\n'));
    }
}
