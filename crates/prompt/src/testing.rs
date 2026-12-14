use std::collections::VecDeque;
use std::iter::Peekable;
use std::str::Chars;
use std::thread;
use std::time::Duration;

use crate::capabilities::Capabilities;
use crate::error::PromptError;
use crate::key::Key;
use crate::terminal::{Size, Terminal};
use crate::text::char_width;

const WIDE_FILLER: char = '\0';
const IDLE_PAUSE: Duration = Duration::from_millis(1);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    columns: usize,
    rows: Vec<Vec<char>>,
    row: usize,
    column: usize,
}

impl Screen {
    pub fn new(columns: usize) -> Self {
        Self { columns: columns.max(1), rows: Vec::new(), row: 0, column: 0 }
    }

    pub fn write(&mut self, text: &str) {
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            match character {
                '\u{1b}' => self.escape(&mut characters),
                '\r' => self.column = 0,
                '\n' => {
                    self.row += 1;
                    self.column = 0;
                }
                other if other.is_control() => {}
                other => self.put(other),
            }
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .rows
            .iter()
            .map(|row| {
                let text: String = row.iter().filter(|&&cell| cell != WIDE_FILLER).collect();
                text.trim_end().to_owned()
            })
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    pub fn text(&self) -> String {
        self.lines().join("\n")
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.column)
    }

    fn ensure_row(&mut self) {
        if self.rows.len() <= self.row {
            self.rows.resize_with(self.row + 1, Vec::new);
        }
    }

    fn put(&mut self, character: char) {
        let width = char_width(character);
        if width == 0 {
            return;
        }
        if self.column + width > self.columns {
            self.row += 1;
            self.column = 0;
        }
        self.ensure_row();
        let column = self.column;
        let row = &mut self.rows[self.row];
        if row.len() < column {
            row.resize(column, ' ');
        }
        for (offset, cell) in [character, WIDE_FILLER].into_iter().take(width).enumerate() {
            if column + offset < row.len() {
                row[column + offset] = cell;
            } else {
                row.push(cell);
            }
        }
        self.column += width;
    }

    fn escape(&mut self, characters: &mut Peekable<Chars<'_>>) {
        if characters.peek() != Some(&'[') {
            characters.next();
            return;
        }
        characters.next();
        let mut parameters = String::new();
        let mut last = None;
        for character in characters.by_ref() {
            if ('@'..='~').contains(&character) {
                last = Some(character);
                break;
            }
            parameters.push(character);
        }
        let Some(command) = last else { return };
        let count = parameters.trim_start_matches('?').parse::<usize>().unwrap_or(1).max(1);
        let mode = parameters.parse::<usize>().unwrap_or(0);
        match command {
            'A' => self.row = self.row.saturating_sub(count),
            'B' => self.row += count,
            'C' => self.column += count,
            'D' => self.column = self.column.saturating_sub(count),
            'G' => self.column = count - 1,
            'J' => self.erase_display(mode),
            'K' => self.erase_line(mode),
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: usize) {
        if mode == 2 {
            self.rows.clear();
            self.row = 0;
            self.column = 0;
            return;
        }
        self.erase_line(0);
        self.rows.truncate(self.row + 1);
    }

    fn erase_line(&mut self, mode: usize) {
        self.ensure_row();
        let column = self.column;
        let row = &mut self.rows[self.row];
        match mode {
            2 => row.clear(),
            _ => row.truncate(column),
        }
    }
}

#[derive(Debug)]
pub struct ScriptedTerminal {
    capabilities: Capabilities,
    size: Size,
    keys: VecDeque<Key>,
    screen: Screen,
    transcript: String,
    frames: Vec<Vec<String>>,
}

impl ScriptedTerminal {
    pub fn new(keys: impl IntoIterator<Item = Key>) -> Self {
        let size = Size::DEFAULT;
        Self {
            capabilities: Capabilities::plain(),
            size,
            keys: keys.into_iter().collect(),
            screen: Screen::new(size.columns()),
            transcript: String::new(),
            frames: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    #[must_use]
    pub fn with_size(mut self, columns: u16, rows: u16) -> Self {
        self.size = Size { columns, rows };
        self.screen = Screen::new(self.size.columns());
        self
    }

    pub fn push_keys(&mut self, keys: impl IntoIterator<Item = Key>) {
        self.keys.extend(keys);
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    pub fn transcript(&self) -> &str {
        &self.transcript
    }

    pub fn unread_keys(&self) -> usize {
        self.keys.len()
    }

    pub fn frames(&self) -> &[Vec<String>] {
        &self.frames
    }
}

pub fn typed(text: &str) -> Vec<Key> {
    text.chars().map(Key::Char).collect()
}

impl Terminal for ScriptedTerminal {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn size(&self) -> Size {
        self.size
    }

    fn write_str(&mut self, text: &str) -> Result<(), PromptError> {
        self.transcript.push_str(text);
        self.screen.write(text);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), PromptError> {
        Ok(())
    }

    fn read_key(&mut self, timeout: Option<Duration>) -> Result<Option<Key>, PromptError> {
        let lines = self.screen.lines();
        if self.frames.last() != Some(&lines) {
            self.frames.push(lines);
        }
        if let Some(key) = self.keys.pop_front() {
            return Ok(Some(key));
        }
        match timeout {
            Some(wait) => {
                thread::sleep(wait.min(IDLE_PAUSE));
                Ok(None)
            }
            None => Err(PromptError::EndOfInput),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Screen, ScriptedTerminal, typed};
    use crate::error::PromptError;
    use crate::key::Key;
    use crate::terminal::Terminal;

    #[test]
    fn text_lands_where_the_cursor_is() {
        let mut screen = Screen::new(20);
        screen.write("hello\nworld");
        assert_eq!(screen.lines(), ["hello", "world"]);
        assert_eq!(screen.cursor(), (1, 5));
    }

    #[test]
    fn carriage_return_overwrites_the_line() {
        let mut screen = Screen::new(20);
        screen.write("hello\rHE");
        assert_eq!(screen.lines(), ["HEllo"]);
    }

    #[test]
    fn style_sequences_are_invisible() {
        let mut screen = Screen::new(20);
        screen.write("\u{1b}[1;31mred\u{1b}[0m plain\u{1b}[?25l");
        assert_eq!(screen.lines(), ["red plain"]);
    }

    #[test]
    fn moving_up_and_clearing_removes_what_was_below() {
        let mut screen = Screen::new(20);
        screen.write("one\ntwo\nthree");
        screen.write("\r\u{1b}[2A\u{1b}[J");
        assert_eq!(screen.lines(), Vec::<String>::new());
        screen.write("new");
        assert_eq!(screen.lines(), ["new"]);
    }

    #[test]
    fn clearing_from_the_middle_of_a_line_keeps_the_start() {
        let mut screen = Screen::new(20);
        screen.write("abcdef\r\u{1b}[3C\u{1b}[K");
        assert_eq!(screen.lines(), ["abc"]);
        screen.write("\r\u{1b}[2K");
        assert_eq!(screen.lines(), Vec::<String>::new());
    }

    #[test]
    fn text_wraps_at_the_right_margin_like_a_terminal() {
        let mut screen = Screen::new(5);
        screen.write("abcdefgh");
        assert_eq!(screen.lines(), ["abcde", "fgh"]);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut screen = Screen::new(4);
        screen.write("世界x");
        assert_eq!(screen.lines(), ["世界", "x"]);
    }

    #[test]
    fn a_scripted_terminal_replays_its_keys_then_runs_dry() {
        let mut terminal = ScriptedTerminal::new([Key::Down, Key::Enter]);
        assert_eq!(terminal.read_key(None).unwrap(), Some(Key::Down));
        assert_eq!(terminal.read_key(Some(Duration::from_millis(1))).unwrap(), Some(Key::Enter));
        assert_eq!(terminal.read_key(Some(Duration::from_millis(1))).unwrap(), None);
        assert!(matches!(terminal.read_key(None), Err(PromptError::EndOfInput)));
    }

    #[test]
    fn the_frames_are_what_the_user_saw_each_time_a_key_was_awaited() {
        let mut terminal = ScriptedTerminal::new([Key::Enter]);
        terminal.write_str("one").unwrap();
        terminal.read_key(None).unwrap();
        terminal.write_str("\rtwo").unwrap();
        terminal.read_key(Some(Duration::from_millis(1))).unwrap();
        terminal.read_key(Some(Duration::from_millis(1))).unwrap();
        assert_eq!(terminal.frames(), [vec!["one".to_owned()], vec!["two".to_owned()]]);
    }

    #[test]
    fn typed_text_becomes_character_keys() {
        assert_eq!(typed("ab"), [Key::Char('a'), Key::Char('b')]);
    }

    #[test]
    fn the_transcript_keeps_the_raw_bytes_and_the_screen_the_result() {
        let mut terminal = ScriptedTerminal::new([]);
        terminal.write_str("\u{1b}[1mhi\u{1b}[0m").unwrap();
        assert_eq!(terminal.transcript(), "\u{1b}[1mhi\u{1b}[0m");
        assert_eq!(terminal.screen().text(), "hi");
    }
}
