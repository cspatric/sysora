use zeroize::{Zeroize, Zeroizing};

use crate::key::Key;
use crate::text::{pad, visible_width};
use crate::theme::Theme;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub hint: Option<String>,
    pub checked: bool,
}

impl Choice {
    pub fn new(label: impl Into<String>) -> Self {
        Self { label: label.into(), hint: None, checked: false }
    }

    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Select<'a> {
    pub(crate) title: &'a str,
    pub(crate) choices: &'a [Choice],
    pub(crate) initial: usize,
}

impl<'a> Select<'a> {
    pub fn new(title: &'a str, choices: &'a [Choice]) -> Self {
        Self { title, choices, initial: 0 }
    }

    #[must_use]
    pub fn initial(mut self, index: usize) -> Self {
        self.initial = index;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MultiSelect<'a> {
    pub(crate) title: &'a str,
    pub(crate) choices: &'a [Choice],
    pub(crate) required: bool,
}

impl<'a> MultiSelect<'a> {
    pub fn new(title: &'a str, choices: &'a [Choice]) -> Self {
        Self { title, choices, required: false }
    }

    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Confirm<'a> {
    pub(crate) title: &'a str,
    pub(crate) initial: bool,
}

impl<'a> Confirm<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, initial: true }
    }

    #[must_use]
    pub fn initial(mut self, value: bool) -> Self {
        self.initial = value;
        self
    }
}

pub type Validator<'a> = &'a dyn Fn(&str) -> Result<(), String>;

#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub(crate) title: &'a str,
    pub(crate) initial: &'a str,
    pub(crate) placeholder: &'a str,
    pub(crate) validate: Option<Validator<'a>>,
}

impl std::fmt::Debug for Input<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Input")
            .field("title", &self.title)
            .field("initial", &self.initial)
            .field("placeholder", &self.placeholder)
            .finish_non_exhaustive()
    }
}

impl<'a> Input<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, initial: "", placeholder: "", validate: None }
    }

    #[must_use]
    pub fn initial(mut self, value: &'a str) -> Self {
        self.initial = value;
        self
    }

    #[must_use]
    pub fn placeholder(mut self, value: &'a str) -> Self {
        self.placeholder = value;
        self
    }

    #[must_use]
    pub fn validate(mut self, validator: Validator<'a>) -> Self {
        self.validate = Some(validator);
        self
    }
}

#[derive(Clone, Copy)]
pub struct Hidden<'a> {
    pub(crate) title: &'a str,
    pub(crate) validate: Option<Validator<'a>>,
}

impl std::fmt::Debug for Hidden<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Hidden").field("title", &self.title).finish_non_exhaustive()
    }
}

impl<'a> Hidden<'a> {
    pub fn new(title: &'a str) -> Self {
        Self { title, validate: None }
    }

    #[must_use]
    pub fn validate(mut self, validator: Validator<'a>) -> Self {
        self.validate = Some(validator);
        self
    }
}

pub(crate) enum Flow<T> {
    Continue,
    Submit(T),
    Cancel,
}

pub(crate) struct View<'a> {
    pub(crate) theme: &'a Theme,
    pub(crate) rows: usize,
}

pub(crate) trait Widget {
    type Output;

    fn title(&self) -> &str;

    fn body(&self, view: &View<'_>) -> Vec<String>;

    fn handle(&mut self, key: Key) -> Flow<Self::Output>;

    fn answer(&self, output: &Self::Output) -> String;
}

fn window(total: usize, cursor: usize, capacity: usize) -> (usize, usize) {
    if total <= capacity {
        return (0, total);
    }
    let start = cursor.saturating_sub(capacity / 2).min(total - capacity);
    (start, start + capacity)
}

fn capacity(view: &View<'_>, total: usize) -> usize {
    view.rows.saturating_sub(8).max(3).min(total.max(1))
}

fn label_width(choices: &[Choice]) -> usize {
    choices.iter().map(|choice| visible_width(&choice.label)).max().unwrap_or(0)
}

fn row_text(view: &View<'_>, choice: &Choice, width: usize, emphasised: bool) -> String {
    let label = if emphasised { view.theme.selected(&choice.label) } else { choice.label.clone() };
    match &choice.hint {
        Some(hint) => format!("{}  {}", pad(&label, width), view.theme.muted(hint)),
        None => label,
    }
}

fn scroll_hints(
    view: &View<'_>,
    start: usize,
    end: usize,
    total: usize,
) -> (Option<String>, Option<String>) {
    let symbols = view.theme.symbols();
    let above = (start > 0).then(|| view.theme.muted(&format!("{} {start} more", symbols.up)));
    let below =
        (end < total).then(|| view.theme.muted(&format!("{} {} more", symbols.down, total - end)));
    (above, below)
}

fn step_cyclic(cursor: usize, total: usize, forward: bool) -> usize {
    if total == 0 {
        0
    } else if forward {
        (cursor + 1) % total
    } else {
        (cursor + total - 1) % total
    }
}

pub(crate) struct SelectWidget<'a> {
    prompt: Select<'a>,
    cursor: usize,
}

impl<'a> SelectWidget<'a> {
    pub(crate) fn new(prompt: Select<'a>) -> Self {
        let last = prompt.choices.len().saturating_sub(1);
        Self { cursor: prompt.initial.min(last), prompt }
    }
}

impl Widget for SelectWidget<'_> {
    type Output = usize;

    fn title(&self) -> &str {
        self.prompt.title
    }

    fn body(&self, view: &View<'_>) -> Vec<String> {
        let choices = self.prompt.choices;
        let symbols = view.theme.symbols();
        let width = label_width(choices);
        let (start, end) = window(choices.len(), self.cursor, capacity(view, choices.len()));
        let (above, below) = scroll_hints(view, start, end, choices.len());
        let mut lines: Vec<String> = above.into_iter().collect();
        for (index, choice) in choices.iter().enumerate().take(end).skip(start) {
            let chosen = index == self.cursor;
            let marker = if chosen {
                view.theme.accent(symbols.radio_on)
            } else {
                view.theme.muted(symbols.radio_off)
            };
            lines.push(format!("{marker} {}", row_text(view, choice, width, chosen)));
        }
        lines.extend(below);
        lines.push(
            view.theme.muted(&format!("{}/{} to move, enter to choose", symbols.up, symbols.down)),
        );
        lines
    }

    fn handle(&mut self, key: Key) -> Flow<usize> {
        let total = self.prompt.choices.len();
        match key {
            Key::Up | Key::BackTab | Key::Char('k') => {
                self.cursor = step_cyclic(self.cursor, total, false);
            }
            Key::Down | Key::Tab | Key::Char('j') => {
                self.cursor = step_cyclic(self.cursor, total, true);
            }
            Key::Home | Key::Char('g') => self.cursor = 0,
            Key::End | Key::Char('G') => self.cursor = total.saturating_sub(1),
            Key::PageUp => self.cursor = self.cursor.saturating_sub(5),
            Key::PageDown => self.cursor = (self.cursor + 5).min(total.saturating_sub(1)),
            Key::Char(digit @ '1'..='9') => {
                let target = usize::from(u8::try_from(digit).unwrap_or(b'1') - b'1');
                if target < total {
                    self.cursor = target;
                }
            }
            Key::Enter if total > 0 => return Flow::Submit(self.cursor),
            other if other.is_cancel() => return Flow::Cancel,
            _ => {}
        }
        Flow::Continue
    }

    fn answer(&self, output: &usize) -> String {
        self.prompt.choices.get(*output).map(|choice| choice.label.clone()).unwrap_or_default()
    }
}

pub(crate) struct MultiSelectWidget<'a> {
    prompt: MultiSelect<'a>,
    cursor: usize,
    checked: Vec<bool>,
    error: Option<&'static str>,
}

impl<'a> MultiSelectWidget<'a> {
    pub(crate) fn new(prompt: MultiSelect<'a>) -> Self {
        let checked = prompt.choices.iter().map(|choice| choice.checked).collect();
        Self { prompt, cursor: 0, checked, error: None }
    }
}

impl Widget for MultiSelectWidget<'_> {
    type Output = Vec<usize>;

    fn title(&self) -> &str {
        self.prompt.title
    }

    fn body(&self, view: &View<'_>) -> Vec<String> {
        let choices = self.prompt.choices;
        let symbols = view.theme.symbols();
        let width = label_width(choices);
        let (start, end) = window(choices.len(), self.cursor, capacity(view, choices.len()));
        let (above, below) = scroll_hints(view, start, end, choices.len());
        let mut lines: Vec<String> = above.into_iter().collect();
        for (index, choice) in choices.iter().enumerate().take(end).skip(start) {
            let under_cursor = index == self.cursor;
            let pointer = if under_cursor {
                view.theme.accent(symbols.pointer)
            } else {
                " ".repeat(visible_width(symbols.pointer))
            };
            let mark = if self.checked[index] {
                view.theme.success(symbols.check_on)
            } else {
                view.theme.muted(symbols.check_off)
            };
            lines.push(format!("{pointer} {mark} {}", row_text(view, choice, width, under_cursor)));
        }
        lines.extend(below);
        match self.error {
            Some(error) => lines.push(view.theme.danger(error)),
            None => lines.push(view.theme.muted("space to toggle, a for all, enter to continue")),
        }
        lines
    }

    fn handle(&mut self, key: Key) -> Flow<Vec<usize>> {
        let total = self.prompt.choices.len();
        self.error = None;
        match key {
            Key::Up | Key::BackTab | Key::Char('k') => {
                self.cursor = step_cyclic(self.cursor, total, false);
            }
            Key::Down | Key::Tab | Key::Char('j') => {
                self.cursor = step_cyclic(self.cursor, total, true);
            }
            Key::Home | Key::Char('g') => self.cursor = 0,
            Key::End | Key::Char('G') => self.cursor = total.saturating_sub(1),
            Key::Char(' ') => {
                if let Some(mark) = self.checked.get_mut(self.cursor) {
                    *mark = !*mark;
                }
            }
            Key::Char('a') => {
                let everything = !self.checked.iter().all(|mark| *mark);
                self.checked.iter_mut().for_each(|mark| *mark = everything);
            }
            Key::Enter => {
                let selected: Vec<usize> = self
                    .checked
                    .iter()
                    .enumerate()
                    .filter_map(|(index, mark)| mark.then_some(index))
                    .collect();
                if self.prompt.required && selected.is_empty() {
                    self.error = Some("Select at least one option");
                } else {
                    return Flow::Submit(selected);
                }
            }
            other if other.is_cancel() => return Flow::Cancel,
            _ => {}
        }
        Flow::Continue
    }

    fn answer(&self, output: &Vec<usize>) -> String {
        if output.is_empty() {
            return "none".to_owned();
        }
        let labels: Vec<&str> = output
            .iter()
            .filter_map(|index| self.prompt.choices.get(*index))
            .map(|choice| choice.label.as_str())
            .collect();
        labels.join(", ")
    }
}

pub(crate) struct ConfirmWidget<'a> {
    prompt: Confirm<'a>,
    value: bool,
}

impl<'a> ConfirmWidget<'a> {
    pub(crate) fn new(prompt: Confirm<'a>) -> Self {
        Self { value: prompt.initial, prompt }
    }
}

impl Widget for ConfirmWidget<'_> {
    type Output = bool;

    fn title(&self) -> &str {
        self.prompt.title
    }

    fn body(&self, view: &View<'_>) -> Vec<String> {
        let symbols = view.theme.symbols();
        let option = |label: &str, chosen: bool| {
            if chosen {
                format!("{} {}", view.theme.accent(symbols.radio_on), view.theme.selected(label))
            } else {
                format!("{} {}", view.theme.muted(symbols.radio_off), label)
            }
        };
        vec![format!(
            "{}  {}  {}",
            option("Yes", self.value),
            view.theme.muted("/"),
            option("No", !self.value)
        )]
    }

    fn handle(&mut self, key: Key) -> Flow<bool> {
        match key {
            Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::Tab
            | Key::BackTab
            | Key::Char('h' | 'l' | 'j' | 'k') => self.value = !self.value,
            Key::Char('y' | 'Y') => return Flow::Submit(true),
            Key::Char('n' | 'N') => return Flow::Submit(false),
            Key::Enter => return Flow::Submit(self.value),
            other if other.is_cancel() => return Flow::Cancel,
            _ => {}
        }
        Flow::Continue
    }

    fn answer(&self, output: &bool) -> String {
        if *output { "Yes" } else { "No" }.to_owned()
    }
}

pub(crate) struct InputWidget<'a> {
    prompt: Input<'a>,
    value: Vec<char>,
    cursor: usize,
    error: Option<String>,
}

impl<'a> InputWidget<'a> {
    pub(crate) fn new(prompt: Input<'a>) -> Self {
        let value: Vec<char> = prompt.initial.chars().collect();
        Self { cursor: value.len(), value, prompt, error: None }
    }

    fn text(&self) -> String {
        self.value.iter().collect()
    }

    fn delete_word_back(&mut self) {
        let mut start = self.cursor;
        while start > 0 && self.value[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !self.value[start - 1].is_whitespace() {
            start -= 1;
        }
        self.value.drain(start..self.cursor);
        self.cursor = start;
    }

    fn render_value(&self, view: &View<'_>) -> String {
        let before: String = self.value[..self.cursor].iter().collect();
        let under = self.value.get(self.cursor).copied();
        let after: String = self.value.iter().skip(self.cursor + 1).collect();
        let colored = view.theme.painter().support() != crate::capabilities::ColorSupport::None;
        if colored {
            let glyph = under.map_or_else(|| " ".to_owned(), |character| character.to_string());
            let hint = if self.value.is_empty() && !self.prompt.placeholder.is_empty() {
                view.theme.muted(self.prompt.placeholder)
            } else {
                String::new()
            };
            format!("{before}{}{after}{hint}", view.theme.cursor(&glyph))
        } else {
            let tail: String = self.value.iter().skip(self.cursor).collect();
            let hint = if self.value.is_empty() { self.prompt.placeholder } else { "" };
            format!("{before}|{tail}{hint}")
        }
    }
}

impl Widget for InputWidget<'_> {
    type Output = String;

    fn title(&self) -> &str {
        self.prompt.title
    }

    fn body(&self, view: &View<'_>) -> Vec<String> {
        let mut lines = vec![self.render_value(view)];
        match &self.error {
            Some(error) => lines.push(view.theme.danger(error)),
            None => lines.push(view.theme.muted("enter to confirm")),
        }
        lines
    }

    fn handle(&mut self, key: Key) -> Flow<String> {
        self.error = None;
        match key {
            Key::Char(character) => {
                self.value.insert(self.cursor, character);
                self.cursor += 1;
            }
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.value.remove(self.cursor);
            }
            Key::Delete if self.cursor < self.value.len() => {
                self.value.remove(self.cursor);
            }
            Key::Left | Key::Ctrl('b') => self.cursor = self.cursor.saturating_sub(1),
            Key::Right | Key::Ctrl('f') => self.cursor = (self.cursor + 1).min(self.value.len()),
            Key::Home | Key::Ctrl('a') => self.cursor = 0,
            Key::End | Key::Ctrl('e') => self.cursor = self.value.len(),
            Key::Ctrl('u') => {
                self.value.drain(..self.cursor);
                self.cursor = 0;
            }
            Key::Ctrl('k') => self.value.truncate(self.cursor),
            Key::Ctrl('w') => self.delete_word_back(),
            Key::Enter => {
                let text = self.text();
                match self.prompt.validate.map_or(Ok(()), |validate| validate(&text)) {
                    Ok(()) => return Flow::Submit(text),
                    Err(message) => self.error = Some(message),
                }
            }
            other if other.is_cancel() => return Flow::Cancel,
            _ => {}
        }
        Flow::Continue
    }

    fn answer(&self, output: &String) -> String {
        if output.is_empty() { "(empty)".to_owned() } else { output.clone() }
    }
}

pub const HIDDEN_LIMIT: usize = 4096;

pub(crate) struct HiddenWidget<'a> {
    prompt: Hidden<'a>,
    value: Zeroizing<Vec<char>>,
    error: Option<String>,
}

impl<'a> HiddenWidget<'a> {
    pub(crate) fn new(prompt: Hidden<'a>) -> Self {
        Self { prompt, value: Zeroizing::new(Vec::new()), error: None }
    }

    fn text(&self) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::with_capacity(self.value.len().saturating_mul(4)));
        for character in self.value.iter() {
            text.push(*character);
        }
        text
    }
}

impl Widget for HiddenWidget<'_> {
    type Output = Zeroizing<String>;

    fn title(&self) -> &str {
        self.prompt.title
    }

    fn body(&self, view: &View<'_>) -> Vec<String> {
        let typed = match self.value.len() {
            0 => "nothing typed".to_owned(),
            1 => "1 character".to_owned(),
            count => format!("{count} characters"),
        };
        let mut lines = vec![view.theme.muted(&format!("hidden, {typed}"))];
        match &self.error {
            Some(error) => lines.push(view.theme.danger(error)),
            None => lines.push(view.theme.muted("enter to confirm")),
        }
        lines
    }

    fn handle(&mut self, key: Key) -> Flow<Zeroizing<String>> {
        self.error = None;
        match key {
            Key::Char(character) if self.value.len() < HIDDEN_LIMIT => self.value.push(character),
            Key::Char(_) => self.error = Some(format!("At most {HIDDEN_LIMIT} characters")),
            Key::Backspace => {
                if let Some(last) = self.value.last_mut() {
                    last.zeroize();
                }
                self.value.pop();
            }
            Key::Ctrl('u' | 'w') => self.value.zeroize(),
            Key::Enter => {
                let text = self.text();
                match self.prompt.validate.map_or(Ok(()), |validate| validate(&text)) {
                    Ok(()) => return Flow::Submit(text),
                    Err(message) => self.error = Some(message),
                }
            }
            other if other.is_cancel() => return Flow::Cancel,
            _ => {}
        }
        Flow::Continue
    }

    fn answer(&self, _output: &Zeroizing<String>) -> String {
        "(hidden)".to_owned()
    }
}
