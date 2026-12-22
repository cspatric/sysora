use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::banner;
use crate::capabilities::ColorSupport;
use crate::error::PromptError;
use crate::live::LiveRegion;
use crate::style::Style;
use crate::terminal::Terminal;
use crate::text::{pad, truncate, visible_width, wrap};
use crate::theme::Theme;
use crate::widgets::{
    Confirm, ConfirmWidget, Flow, Hidden, HiddenWidget, Input, InputWidget, MultiSelect,
    MultiSelectWidget, Select, SelectWidget, View, Widget,
};

const FRAME: Duration = Duration::from_millis(80);
const REVEAL: Duration = Duration::from_millis(45);
const SHINE: Duration = Duration::from_millis(14);
const SPINNER_UNICODE: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const SPINNER_ASCII: [&str; 4] = ["|", "/", "-", "\\"];
const INDENT: &str = "  ";
const MINIMUM_COLUMNS: usize = 20;

enum Pause {
    Elapsed,
    Skipped,
}

struct FinishedSignal<'a>(&'a AtomicBool);

impl Drop for FinishedSignal<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Debug)]
pub struct Prompter<T: Terminal> {
    terminal: T,
    theme: Theme,
    live: LiveRegion,
}

impl<T: Terminal> Prompter<T> {
    pub fn new(terminal: T) -> Self {
        let theme = Theme::new(terminal.capabilities());
        Self { terminal, theme, live: LiveRegion::default() }
    }

    pub fn terminal(&self) -> &T {
        &self.terminal
    }

    pub fn terminal_mut(&mut self) -> &mut T {
        &mut self.terminal
    }

    pub fn into_terminal(self) -> T {
        self.terminal
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    fn columns(&self) -> usize {
        self.terminal.size().columns().max(MINIMUM_COLUMNS)
    }

    fn emit(&mut self, lines: &[String]) -> Result<(), PromptError> {
        let limit = self.columns() - 1;
        let lines: Vec<String> = lines.iter().map(|line| truncate(line, limit)).collect();
        self.live.finish(&mut self.terminal, &lines)
    }

    fn message(&mut self, marker: &str, text: &str) -> Result<(), PromptError> {
        let width = self.columns().saturating_sub(5);
        let rail = self.theme.rail();
        let mut lines: Vec<String> = wrap(text, width)
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                let lead = if index == 0 { marker } else { rail.as_str() };
                format!("{lead}  {line}")
            })
            .collect();
        lines.push(rail.clone());
        self.emit(&lines)
    }

    pub fn intro(&mut self, title: &str) -> Result<(), PromptError> {
        let symbols = *self.theme.symbols();
        let lines = [
            format!("{}  {}", self.theme.muted(symbols.intro), self.theme.strong(title)),
            self.theme.rail(),
        ];
        self.emit(&lines)
    }

    pub fn outro(&mut self, message: &str) -> Result<(), PromptError> {
        let symbols = *self.theme.symbols();
        let line = format!("{}  {message}", self.theme.muted(symbols.end));
        self.emit(&[line])
    }

    pub fn cancelled(&mut self, message: &str) -> Result<(), PromptError> {
        let symbols = *self.theme.symbols();
        let line = format!("{}  {}", self.theme.danger(symbols.end), self.theme.muted(message));
        self.emit(&[line])
    }

    pub fn info(&mut self, text: &str) -> Result<(), PromptError> {
        let marker = self.theme.accent(self.theme.symbols().info);
        self.message(&marker, text)
    }

    pub fn success(&mut self, text: &str) -> Result<(), PromptError> {
        let marker = self.theme.success(self.theme.symbols().done);
        self.message(&marker, text)
    }

    pub fn warning(&mut self, text: &str) -> Result<(), PromptError> {
        let marker = self.theme.warning(self.theme.symbols().warning);
        self.message(&marker, text)
    }

    pub fn failure(&mut self, text: &str) -> Result<(), PromptError> {
        let marker = self.theme.danger(self.theme.symbols().failure);
        self.message(&marker, text)
    }

    pub fn note(&mut self, title: &str, body: &str) -> Result<(), PromptError> {
        let symbols = *self.theme.symbols();
        let columns = self.columns();
        let ceiling = columns.saturating_sub(8).max(10);
        let mut rows: Vec<String> = Vec::new();
        for line in body.split('\n') {
            if visible_width(line) <= ceiling {
                rows.push(line.to_owned());
            } else {
                rows.extend(wrap(line, ceiling));
            }
        }
        let inner = rows
            .iter()
            .map(|row| visible_width(row))
            .chain([visible_width(title)])
            .max()
            .unwrap_or(0)
            .min(ceiling.max(visible_width(title)));
        let dashes = |count: usize| symbols.horizontal.repeat(count);
        let side = self.theme.muted(symbols.rail);
        let mut lines = vec![format!(
            "{}  {} {}{}",
            self.theme.success(symbols.done),
            title,
            self.theme.muted(&dashes(inner + 1 - visible_width(title))),
            self.theme.muted(symbols.top_right)
        )];
        let blank = format!("{side}{}{side}", " ".repeat(inner + 4));
        lines.push(blank.clone());
        for row in &rows {
            lines.push(format!("{side}  {}  {side}", pad(row, inner)));
        }
        lines.push(blank);
        lines.push(self.theme.muted(&format!(
            "{}{}{}",
            symbols.branch,
            dashes(inner + 4),
            symbols.bottom_right
        )));
        self.emit(&lines)
    }

    pub fn select(&mut self, prompt: Select<'_>) -> Result<usize, PromptError> {
        self.ask(SelectWidget::new(prompt))
    }

    pub fn multiselect(&mut self, prompt: MultiSelect<'_>) -> Result<Vec<usize>, PromptError> {
        self.ask(MultiSelectWidget::new(prompt))
    }

    pub fn confirm(&mut self, prompt: Confirm<'_>) -> Result<bool, PromptError> {
        self.ask(ConfirmWidget::new(prompt))
    }

    pub fn input(&mut self, prompt: Input<'_>) -> Result<String, PromptError> {
        self.ask(InputWidget::new(prompt))
    }

    pub fn hidden(&mut self, prompt: Hidden<'_>) -> Result<Zeroizing<String>, PromptError> {
        self.ask(HiddenWidget::new(prompt))
    }

    fn view(&self) -> View<'_> {
        View { theme: &self.theme, rows: self.terminal.size().rows() }
    }

    fn ask<W: Widget>(&mut self, mut widget: W) -> Result<W::Output, PromptError> {
        loop {
            let lines = {
                let view = self.view();
                active_lines(&widget, &view)
            };
            self.render(&lines)?;
            let key = match self.terminal.read_key(None) {
                Ok(Some(key)) => key,
                Ok(None) => continue,
                Err(error) => {
                    self.settle_after_failure(widget.title());
                    return Err(error);
                }
            };
            match widget.handle(key) {
                Flow::Continue => {}
                Flow::Submit(output) => {
                    let answer = widget.answer(&output);
                    let marker = self.theme.success(self.theme.symbols().done);
                    let lines = self.settled(&marker, widget.title(), &answer);
                    self.emit(&lines)?;
                    return Ok(output);
                }
                Flow::Cancel => {
                    self.settle_after_failure(widget.title());
                    return Err(PromptError::Cancelled);
                }
            }
        }
    }

    fn render(&mut self, lines: &[String]) -> Result<(), PromptError> {
        let limit = self.columns() - 1;
        let lines: Vec<String> = lines.iter().map(|line| truncate(line, limit)).collect();
        self.live.render(&mut self.terminal, &lines)
    }

    fn settle_after_failure(&mut self, title: &str) {
        let marker = self.theme.danger(self.theme.symbols().cancelled);
        let lines = self.settled(&marker, title, "cancelled");
        let _ = self.emit(&lines);
    }

    fn settled(&self, marker: &str, title: &str, answer: &str) -> Vec<String> {
        let width = self.columns().saturating_sub(5);
        let mut lines = vec![format!("{marker}  {title}")];
        for line in wrap(answer, width).into_iter().filter(|line| !line.is_empty()) {
            lines.push(format!("{}  {}", self.theme.rail(), self.theme.muted(&line)));
        }
        lines.push(self.theme.rail());
        lines
    }

    pub fn task<R, F>(&mut self, label: &str, work: F) -> Result<R, PromptError>
    where
        R: Send,
        F: FnOnce() -> R + Send,
    {
        if !self.terminal.capabilities().animation {
            let result = work();
            self.finish_task(label)?;
            return Ok(result);
        }
        let finished = AtomicBool::new(false);
        let flag = &finished;
        let mut failure: Option<PromptError> = None;
        let outcome = thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let _signal = FinishedSignal(flag);
                work()
            });
            let mut frame = 0usize;
            while !finished.load(Ordering::Acquire) {
                let line = self.spinner_line(frame, label);
                if let Err(error) = self.render(&[line]) {
                    failure = Some(error);
                    break;
                }
                match self.terminal.read_key(Some(FRAME)) {
                    Ok(Some(key)) if key.is_cancel() => failure = Some(PromptError::Cancelled),
                    Err(error) => failure = Some(error),
                    Ok(_) => {}
                }
                if failure.is_some() {
                    break;
                }
                frame += 1;
            }
            worker.join()
        });
        self.terminal.discard_input();
        let result = outcome.map_err(|_| io::Error::other("the background task panicked"))?;
        if let Some(error) = failure {
            self.settle_after_failure(label);
            Err(error)
        } else {
            self.finish_task(label)?;
            Ok(result)
        }
    }

    fn finish_task(&mut self, label: &str) -> Result<(), PromptError> {
        let marker = self.theme.success(self.theme.symbols().done);
        let lines = [format!("{marker}  {label}"), self.theme.rail()];
        self.emit(&lines)
    }

    fn spinner_line(&self, frame: usize, label: &str) -> String {
        let glyphs: &[&str] =
            if self.terminal.capabilities().unicode { &SPINNER_UNICODE } else { &SPINNER_ASCII };
        let glyph = glyphs[frame % glyphs.len()];
        format!("{}  {}", self.theme.accent(glyph), self.shimmer(label, frame))
    }

    fn shimmer(&self, label: &str, frame: usize) -> String {
        let painter = self.theme.painter();
        if painter.support() < ColorSupport::Ansi256 {
            return label.to_owned();
        }
        let length = label.chars().count();
        let center = (frame / 2) % (length + 8);
        label
            .chars()
            .enumerate()
            .map(|(index, character)| {
                let style = match (index + 4).abs_diff(center) {
                    0 => Style::new().rgb(255, 255, 255).bold(),
                    1 => Style::new().rgb(190, 235, 255),
                    2 => Style::new().rgb(130, 200, 235),
                    _ => Style::new().rgb(150, 160, 175),
                };
                painter.paint(style, &character.to_string())
            })
            .collect()
    }

    fn wait(&mut self, duration: Duration) -> Result<Pause, PromptError> {
        match self.terminal.read_key(Some(duration))? {
            Some(key) if key.is_cancel() => Err(PromptError::Cancelled),
            Some(_) => Ok(Pause::Skipped),
            None => Ok(Pause::Elapsed),
        }
    }

    pub fn banner(&mut self, tagline: &str) -> Result<(), PromptError> {
        let columns = self.terminal.size().columns();
        let capabilities = self.terminal.capabilities().clone();
        let fits = capabilities.unicode && columns >= banner::width() + INDENT.len() + 2;
        if !fits {
            let title =
                format!("{INDENT}{}  {}", self.theme.selected("SYSORA"), self.theme.muted(tagline));
            return self.emit(&[String::new(), title, String::new()]);
        }
        let rows = banner::rows();
        let tagline_line = format!("{INDENT}{}", self.theme.muted(tagline));
        let painted = |theme: &Theme, shown: usize, shine: Option<usize>| -> Vec<String> {
            let mut lines = vec![String::new()];
            for (index, row) in rows.iter().enumerate().take(shown) {
                lines.push(format!("{INDENT}{}", banner::paint_row(theme, row, index, shine)));
            }
            lines
        };
        let settled = |theme: &Theme| -> Vec<String> {
            let mut lines = painted(theme, banner::HEIGHT, None);
            lines.push(String::new());
            lines.push(tagline_line.clone());
            lines.push(String::new());
            lines
        };
        if !capabilities.animation {
            let lines = settled(&self.theme);
            return self.emit(&lines);
        }
        let mut skipped = false;
        for shown in 1..=banner::HEIGHT {
            let lines = painted(&self.theme, shown, None);
            self.render(&lines)?;
            if matches!(self.wait(REVEAL)?, Pause::Skipped) {
                skipped = true;
                break;
            }
        }
        if !skipped {
            for position in banner::shine_positions() {
                let lines = painted(&self.theme, banner::HEIGHT, Some(position));
                self.render(&lines)?;
                if matches!(self.wait(SHINE)?, Pause::Skipped) {
                    break;
                }
            }
        }
        let lines = settled(&self.theme);
        self.emit(&lines)?;
        self.terminal.discard_input();
        Ok(())
    }
}

fn active_lines<W: Widget>(widget: &W, view: &View<'_>) -> Vec<String> {
    let theme = view.theme;
    let symbols = theme.symbols();
    let rail = theme.accent(symbols.rail);
    let mut lines =
        vec![format!("{}  {}", theme.accent(symbols.active), theme.strong(widget.title()))];
    for line in widget.body(view) {
        lines.push(format!("{rail}  {line}"));
    }
    lines.push(theme.accent(symbols.end));
    lines
}
