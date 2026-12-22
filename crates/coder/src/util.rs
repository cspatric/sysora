use std::fmt::Write as _;

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub fn clean(text: &str, limit: usize) -> String {
    let mut cleaned = String::with_capacity(text.len().min(limit + 4));
    for character in text.chars() {
        if cleaned.len() >= limit {
            cleaned.push_str("...");
            break;
        }
        match character {
            '\n' | '\t' => cleaned.push(character),
            '\r' => {}
            other if other.is_control() => cleaned.push(' '),
            other => cleaned.push(other),
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::{clean, hex};

    #[test]
    fn hex_prints_two_digits_per_byte() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn clean_drops_carriage_returns_and_masks_controls() {
        assert_eq!(clean("a\r\nb\u{7}c\td", 100), "a\nb c\td");
        assert!(clean(&"y".repeat(100), 10).ends_with("..."));
    }
}
