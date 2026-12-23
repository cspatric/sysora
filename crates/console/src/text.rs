use std::fmt::Write as _;

pub(crate) const ID_CHARS: usize = 128;
pub(crate) const NAME_CHARS: usize = 128;
pub(crate) const LABEL_CHARS: usize = 96;
pub(crate) const TEXT_CHARS: usize = 400;
pub(crate) const LATEST_YEAR_MS: u64 = 253_402_300_799_999;

fn invisible(character: char) -> bool {
    matches!(
        u32::from(character),
        0x00AD
            | 0x034F
            | 0x061C
            | 0x115F
            | 0x1160
            | 0x17B4
            | 0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFEFF
            | 0xFFA0
            | 0xFFF9..=0xFFFB
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

pub(crate) fn clean(text: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max_chars.saturating_mul(2)));
    let mut count = 0_usize;
    let mut marker = String::new();
    for character in text.chars() {
        let piece: &str = match character {
            '\n' | '\r' | '\t' => " ",
            other if other.is_control() || invisible(other) => {
                marker.clear();
                let _ = write!(marker, "[U+{:04X}]", u32::from(other));
                &marker
            }
            _ => {
                if count >= max_chars {
                    out.push('…');
                    return out;
                }
                out.push(character);
                count += 1;
                continue;
            }
        };
        let length = piece.chars().count();
        if count + length > max_chars {
            out.push('…');
            return out;
        }
        out.push_str(piece);
        count += length;
    }
    out
}

pub(crate) fn escape_into(out: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
}

pub(crate) fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn decode_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let high = hex_value(*bytes.get(index + 1)?)?;
                let low = hex_value(*bytes.get(index + 2)?)?;
                out.push(high * 16 + low);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.chars().any(char::is_control) {
        return None;
    }
    Some(decoded)
}

fn civil(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub(crate) fn utc(ms: u64) -> String {
    if ms > LATEST_YEAR_MS {
        return "invalid time".to_owned();
    }
    let seconds = i64::try_from(ms / 1000).unwrap_or(0);
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let in_day = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    )
}

fn span(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s"),
        120..=7199 => format!("{} min", seconds / 60),
        7200..=172_799 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86_400),
    }
}

pub(crate) fn age(now_ms: u64, then_ms: u64) -> String {
    if then_ms == 0 {
        return "no data".to_owned();
    }
    if then_ms > now_ms {
        let seconds = (then_ms - now_ms) / 1000;
        return if seconds < 2 {
            "just now".to_owned()
        } else {
            format!("{} in the future", span(seconds))
        };
    }
    let seconds = (now_ms - then_ms) / 1000;
    if seconds < 2 { "just now".to_owned() } else { format!("{} ago", span(seconds)) }
}

#[cfg(test)]
mod tests {
    use super::{age, clean, decode_component, encode_component, escape_into, utc};

    #[test]
    fn markup_characters_are_escaped_in_every_context() {
        let mut out = String::new();
        escape_into(&mut out, r#"<script>alert("x")</script> & 'y' </title>"#);
        assert_eq!(
            out,
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;y&#39; &lt;/title&gt;"
        );
        assert!(!out.contains(['<', '>', '"', '\'']));
    }

    #[test]
    fn control_and_direction_characters_become_visible_markers() {
        assert_eq!(clean("a\u{202e}b", 50), "a[U+202E]b");
        assert_eq!(clean("a\0b", 50), "a[U+0000]b");
        assert_eq!(clean("\u{1b}[31m", 50), "[U+001B][31m");
        assert_eq!(clean("x\u{2066}y\u{2069}", 50), "x[U+2066]y[U+2069]");
        assert_eq!(clean("tag\u{e0041}", 50), "tag[U+E0041]");
        assert_eq!(clean("zero\u{200b}width\u{feff}", 50), "zero[U+200B]width[U+FEFF]");
        assert_eq!(clean("two\nlines\tand\rmore", 50), "two lines and more");
        assert_eq!(clean("plain ünïcode ✓", 50), "plain ünïcode ✓");
    }

    #[test]
    fn text_is_cut_by_what_is_shown_and_says_so() {
        assert_eq!(clean("abcdef", 6), "abcdef");
        assert_eq!(clean("abcdefg", 6), "abcdef…");
        assert_eq!(clean("\0\0\0\0", 20), "[U+0000][U+0000]…");
        assert_eq!(clean(&"é".repeat(1_000_000), 10).chars().count(), 11);
        assert!(clean(&"\u{202e}".repeat(1_000_000), 100).chars().count() <= 101);
    }

    #[test]
    fn a_component_round_trips_and_only_unreserved_characters_stay() {
        for text in ["h_abc123", "a/b", "a b", "../../x", "é✓", "javascript:alert(1)", "a?b#c&d=e"]
        {
            let encoded = encode_component(text);
            assert!(
                encoded
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~%".contains(&byte)),
                "{encoded}"
            );
            assert_eq!(decode_component(&encoded).as_deref(), Some(text));
        }
        assert_eq!(encode_component("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn decoding_refuses_what_it_cannot_trust() {
        for text in ["%", "%2", "%zz", "%00", "%0a", "%1b", "%ff", "%c3", "a%0Db"] {
            assert!(decode_component(text).is_none(), "{text}");
        }
        assert_eq!(decode_component("a+b").as_deref(), Some("a+b"));
        assert_eq!(decode_component("%C3%A9").as_deref(), Some("é"));
    }

    #[test]
    fn times_are_utc_and_ages_are_plain() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(1_766_412_187_000), "2025-12-22 14:03:07 UTC");
        assert_eq!(utc(951_782_400_000), "2000-02-29 00:00:00 UTC");
        assert_eq!(utc(253_402_300_799_999), "9999-12-31 23:59:59 UTC");
        assert_eq!(utc(253_402_300_800_000), "invalid time");
        assert_eq!(utc(u64::MAX), "invalid time");
        assert_eq!(age(10_000, 0), "no data");
        assert_eq!(age(10_000, 9_500), "just now");
        assert_eq!(age(70_000, 10_000), "60 s ago");
        assert_eq!(age(1_000_000, 10_000), "16 min ago");
        assert_eq!(age(20_000_000, 1_000), "5 h ago");
        assert_eq!(age(900_000_000, 1_000), "10 d ago");
        assert_eq!(age(1_000, 61_000), "60 s in the future");
        assert_eq!(age(1_000, 1_500), "just now");
    }
}
