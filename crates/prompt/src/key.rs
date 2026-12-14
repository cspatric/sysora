use std::collections::VecDeque;

const ESCAPE: u8 = 0x1b;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Tab,
    BackTab,
    Escape,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

impl Key {
    pub fn is_cancel(self) -> bool {
        matches!(self, Self::Escape | Self::Ctrl('c'))
    }
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Csi(Vec<u8>),
    Ss3,
    Utf8 {
        bytes: Vec<u8>,
        expected: usize,
    },
}

#[derive(Debug, Default)]
pub struct KeyDecoder {
    state: State,
}

impl KeyDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_pending(&self) -> bool {
        !matches!(self.state, State::Ground)
    }

    pub fn feed(&mut self, bytes: &[u8], keys: &mut VecDeque<Key>) {
        for &byte in bytes {
            self.advance(byte, keys);
        }
    }

    pub fn flush(&mut self, keys: &mut VecDeque<Key>) {
        if matches!(self.state, State::Escape) {
            keys.push_back(Key::Escape);
        }
        self.state = State::Ground;
    }

    fn advance(&mut self, byte: u8, keys: &mut VecDeque<Key>) {
        match std::mem::take(&mut self.state) {
            State::Ground => self.ground(byte, keys),
            State::Escape => self.after_escape(byte, keys),
            State::Csi(mut parameters) => {
                if (0x40..=0x7e).contains(&byte) {
                    keys.extend(csi_key(&parameters, byte));
                } else {
                    parameters.push(byte);
                    self.state = State::Csi(parameters);
                }
            }
            State::Ss3 => keys.extend(ss3_key(byte)),
            State::Utf8 { mut bytes, expected } => {
                if byte & 0xc0 == 0x80 {
                    bytes.push(byte);
                    if bytes.len() == expected {
                        keys.extend(decode_utf8(&bytes));
                    } else {
                        self.state = State::Utf8 { bytes, expected };
                    }
                } else {
                    self.ground(byte, keys);
                }
            }
        }
    }

    fn after_escape(&mut self, byte: u8, keys: &mut VecDeque<Key>) {
        self.state = match byte {
            b'[' => State::Csi(Vec::new()),
            b'O' => State::Ss3,
            ESCAPE => {
                keys.push_back(Key::Escape);
                State::Escape
            }
            _ => State::Ground,
        };
    }

    fn ground(&mut self, byte: u8, keys: &mut VecDeque<Key>) {
        match byte {
            ESCAPE => self.state = State::Escape,
            b'\r' | b'\n' => keys.push_back(Key::Enter),
            b'\t' => keys.push_back(Key::Tab),
            0x7f | 0x08 => keys.push_back(Key::Backspace),
            0x01..=0x1a => keys.push_back(Key::Ctrl(char::from(byte + 0x60))),
            0x20..=0x7e => keys.push_back(Key::Char(char::from(byte))),
            0xc0..=0xdf => self.state = State::Utf8 { bytes: vec![byte], expected: 2 },
            0xe0..=0xef => self.state = State::Utf8 { bytes: vec![byte], expected: 3 },
            0xf0..=0xf7 => self.state = State::Utf8 { bytes: vec![byte], expected: 4 },
            _ => {}
        }
    }
}

fn decode_utf8(bytes: &[u8]) -> Option<Key> {
    std::str::from_utf8(bytes).ok()?.chars().next().map(Key::Char)
}

fn csi_key(parameters: &[u8], final_byte: u8) -> Option<Key> {
    let leading = parameters
        .split(|&byte| byte == b';')
        .next()
        .and_then(|digits| std::str::from_utf8(digits).ok())
        .and_then(|digits| digits.parse::<u32>().ok());
    match final_byte {
        b'A' => Some(Key::Up),
        b'B' => Some(Key::Down),
        b'C' => Some(Key::Right),
        b'D' => Some(Key::Left),
        b'H' => Some(Key::Home),
        b'F' => Some(Key::End),
        b'Z' => Some(Key::BackTab),
        b'~' => match leading? {
            1 | 7 => Some(Key::Home),
            3 => Some(Key::Delete),
            4 | 8 => Some(Key::End),
            5 => Some(Key::PageUp),
            6 => Some(Key::PageDown),
            _ => None,
        },
        _ => None,
    }
}

fn ss3_key(byte: u8) -> Option<Key> {
    match byte {
        b'A' => Some(Key::Up),
        b'B' => Some(Key::Down),
        b'C' => Some(Key::Right),
        b'D' => Some(Key::Left),
        b'H' => Some(Key::Home),
        b'F' => Some(Key::End),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{Key, KeyDecoder};

    fn decode(chunks: &[&[u8]]) -> Vec<Key> {
        let mut decoder = KeyDecoder::new();
        let mut keys = VecDeque::new();
        for chunk in chunks {
            decoder.feed(chunk, &mut keys);
        }
        decoder.flush(&mut keys);
        keys.into_iter().collect()
    }

    #[test]
    fn printable_characters_and_enter() {
        assert_eq!(decode(&[b"ab\r"]), [Key::Char('a'), Key::Char('b'), Key::Enter]);
        assert_eq!(decode(&[b"\n"]), [Key::Enter]);
        assert_eq!(decode(&[b"a b"]), [Key::Char('a'), Key::Char(' '), Key::Char('b')]);
    }

    #[test]
    fn control_keys_are_named_by_their_letter() {
        assert_eq!(decode(&[&[0x03]]), [Key::Ctrl('c')]);
        assert_eq!(decode(&[&[0x15]]), [Key::Ctrl('u')]);
        assert_eq!(decode(&[&[0x09]]), [Key::Tab]);
        assert_eq!(decode(&[&[0x7f]]), [Key::Backspace]);
        assert_eq!(decode(&[&[0x08]]), [Key::Backspace]);
    }

    #[test]
    fn arrows_in_both_encodings() {
        assert_eq!(
            decode(&[b"\x1b[A\x1b[B\x1b[C\x1b[D"]),
            [Key::Up, Key::Down, Key::Right, Key::Left]
        );
        assert_eq!(
            decode(&[b"\x1bOA\x1bOB\x1bOC\x1bOD"]),
            [Key::Up, Key::Down, Key::Right, Key::Left]
        );
    }

    #[test]
    fn navigation_keys() {
        assert_eq!(
            decode(&[b"\x1b[H\x1b[F\x1b[1~\x1b[4~\x1b[7~\x1b[8~\x1bOH\x1bOF"]),
            [Key::Home, Key::End, Key::Home, Key::End, Key::Home, Key::End, Key::Home, Key::End]
        );
        assert_eq!(
            decode(&[b"\x1b[5~\x1b[6~\x1b[3~\x1b[Z"]),
            [Key::PageUp, Key::PageDown, Key::Delete, Key::BackTab]
        );
    }

    #[test]
    fn modifiers_on_arrows_are_ignored_not_misread() {
        assert_eq!(decode(&[b"\x1b[1;5C"]), [Key::Right]);
        assert_eq!(decode(&[b"\x1b[3;2~"]), [Key::Delete]);
    }

    #[test]
    fn a_lone_escape_is_delivered_when_flushed() {
        assert_eq!(decode(&[b"\x1b"]), [Key::Escape]);
        assert_eq!(decode(&[b"a\x1b"]), [Key::Char('a'), Key::Escape]);
    }

    #[test]
    fn two_escapes_in_a_row_are_two_keys() {
        assert_eq!(decode(&[b"\x1b\x1b"]), [Key::Escape, Key::Escape]);
    }

    #[test]
    fn a_sequence_split_across_reads_is_decoded_once() {
        assert_eq!(decode(&[b"\x1b", b"[", b"A"]), [Key::Up]);
        assert_eq!(decode(&[b"\x1b[1", b";5", b"C"]), [Key::Right]);
    }

    #[test]
    fn unknown_sequences_and_alt_combinations_are_dropped() {
        assert_eq!(decode(&[b"\x1b[99X"]), Vec::<Key>::new());
        assert_eq!(decode(&[b"\x1bx"]), Vec::<Key>::new());
        assert_eq!(decode(&[b"\x1b[200~a"]), [Key::Char('a')]);
        assert_eq!(decode(&[b"\x1bOZ"]), Vec::<Key>::new());
    }

    #[test]
    fn utf8_characters_are_decoded_even_when_split() {
        assert_eq!(decode(&["é".as_bytes()]), [Key::Char('é')]);
        assert_eq!(decode(&[&"世".as_bytes()[..1], &"世".as_bytes()[1..]]), [Key::Char('世')]);
        assert_eq!(decode(&["😀".as_bytes()]), [Key::Char('😀')]);
    }

    #[test]
    fn invalid_utf8_is_dropped_without_losing_the_next_key() {
        assert_eq!(decode(&[&[0xc3, b'a']]), [Key::Char('a')]);
        assert_eq!(decode(&[&[0xff, b'b']]), [Key::Char('b')]);
    }

    #[test]
    fn pending_state_is_reported_until_the_sequence_ends() {
        let mut decoder = KeyDecoder::new();
        let mut keys = VecDeque::new();
        assert!(!decoder.is_pending());
        decoder.feed(b"\x1b", &mut keys);
        assert!(decoder.is_pending());
        decoder.feed(b"[A", &mut keys);
        assert!(!decoder.is_pending());
        assert_eq!(keys, [Key::Up]);
    }

    #[test]
    fn cancel_keys_are_escape_and_control_c() {
        assert!(Key::Escape.is_cancel());
        assert!(Key::Ctrl('c').is_cancel());
        assert!(!Key::Ctrl('d').is_cancel());
        assert!(!Key::Char('c').is_cancel());
    }
}
