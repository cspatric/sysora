use std::iter::Peekable;
use std::str::Chars;

const ESCAPE: char = '\u{1b}';
const RESET: &str = "\u{1b}[0m";

const COMBINING: [(u32, u32); 7] = [
    (0x0300, 0x036f),
    (0x1ab0, 0x1aff),
    (0x1dc0, 0x1dff),
    (0x200b, 0x200f),
    (0x20d0, 0x20ff),
    (0xfe00, 0xfe0f),
    (0xfe20, 0xfe2f),
];

const WIDE: [(u32, u32); 13] = [
    (0x1100, 0x115f),
    (0x2e80, 0x303e),
    (0x3041, 0x33ff),
    (0x3400, 0x4dbf),
    (0x4e00, 0x9fff),
    (0xa000, 0xa4cf),
    (0xac00, 0xd7a3),
    (0xf900, 0xfaff),
    (0xfe30, 0xfe6f),
    (0xff00, 0xff60),
    (0xffe0, 0xffe6),
    (0x1f300, 0x1f64f),
    (0x1f900, 0x1f9ff),
];

fn within(code: u32, ranges: &[(u32, u32)]) -> bool {
    ranges.iter().any(|&(first, last)| (first..=last).contains(&code))
}

pub fn char_width(character: char) -> usize {
    let code = u32::from(character);
    if code < 0x20 || (0x7f..0xa0).contains(&code) || within(code, &COMBINING) {
        0
    } else if within(code, &WIDE) || (0x20000..=0x3fffd).contains(&code) {
        2
    } else {
        1
    }
}

fn skip_escape(characters: &mut Peekable<Chars<'_>>, mut copy: Option<&mut String>) {
    let mut take = |character: char| {
        if let Some(buffer) = copy.as_deref_mut() {
            buffer.push(character);
        }
    };
    match characters.peek().copied() {
        Some('[') => {
            characters.next();
            take('[');
            for character in characters.by_ref() {
                take(character);
                if ('@'..='~').contains(&character) {
                    break;
                }
            }
        }
        Some(other) => {
            characters.next();
            take(other);
        }
        None => {}
    }
}

pub fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ESCAPE {
            skip_escape(&mut characters, None);
        } else {
            width += char_width(character);
        }
    }
    width
}

pub fn strip_ansi(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ESCAPE {
            skip_escape(&mut characters, None);
        } else {
            plain.push(character);
        }
    }
    plain
}

pub fn truncate(text: &str, columns: usize) -> String {
    if visible_width(text) <= columns {
        return text.to_owned();
    }
    let mut kept = String::with_capacity(text.len());
    let mut width = 0;
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == ESCAPE {
            kept.push(character);
            skip_escape(&mut characters, Some(&mut kept));
            continue;
        }
        let advance = char_width(character);
        if width + advance > columns {
            break;
        }
        kept.push(character);
        width += advance;
    }
    kept.push_str(RESET);
    kept
}

pub fn pad(text: &str, columns: usize) -> String {
    let width = visible_width(text);
    let mut padded = text.to_owned();
    padded.extend(std::iter::repeat_n(' ', columns.saturating_sub(width)));
    padded
}

pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut width = 0;
        for word in paragraph.split_whitespace() {
            let advance = visible_width(word);
            if width == 0 {
                line.push_str(word);
                width = advance;
            } else if width + 1 + advance <= columns {
                line.push(' ');
                line.push_str(word);
                width += 1 + advance;
            } else {
                lines.push(std::mem::take(&mut line));
                line.push_str(word);
                width = advance;
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{char_width, pad, strip_ansi, truncate, visible_width, wrap};

    #[test]
    fn ascii_letters_are_one_column() {
        assert_eq!(visible_width("sysora"), 6);
        assert_eq!(visible_width(""), 0);
    }

    #[test]
    fn wide_characters_take_two_columns_and_marks_take_none() {
        assert_eq!(char_width('世'), 2);
        assert_eq!(char_width('e'), 1);
        assert_eq!(char_width('\u{0301}'), 0);
        assert_eq!(visible_width("e\u{0301}"), 1);
        assert_eq!(visible_width("世界"), 4);
    }

    #[test]
    fn box_drawing_and_block_characters_are_one_column() {
        assert_eq!(visible_width("┌──╮ █ ╚"), 8);
    }

    #[test]
    fn escape_sequences_have_no_width() {
        assert_eq!(visible_width("\u{1b}[38;2;1;2;3mhi\u{1b}[0m"), 2);
        assert_eq!(strip_ansi("\u{1b}[1mbold\u{1b}[0m text"), "bold text");
    }

    #[test]
    fn a_short_text_is_not_truncated() {
        assert_eq!(truncate("abc", 3), "abc");
    }

    #[test]
    fn truncation_counts_columns_not_bytes_and_resets_the_style() {
        let cut = truncate("\u{1b}[31mabcdef\u{1b}[0m", 3);
        assert_eq!(strip_ansi(&cut), "abc");
        assert!(cut.starts_with("\u{1b}[31m"));
        assert!(cut.ends_with("\u{1b}[0m"));
        assert_eq!(visible_width(&truncate("世界世界", 5)), 4);
    }

    #[test]
    fn padding_reaches_the_width_of_the_visible_text() {
        assert_eq!(pad("ab", 5), "ab   ");
        assert_eq!(pad("\u{1b}[1mab\u{1b}[0m", 4), "\u{1b}[1mab\u{1b}[0m  ");
        assert_eq!(pad("abcdef", 3), "abcdef");
    }

    #[test]
    fn wrapping_breaks_at_spaces_and_keeps_paragraphs() {
        assert_eq!(wrap("one two three four", 9), ["one two", "three", "four"]);
        assert_eq!(wrap("a\n\nb", 10), ["a", "", "b"]);
        assert_eq!(wrap("unbroken", 3), ["unbroken"]);
        assert_eq!(wrap("", 10), [""]);
    }
}
