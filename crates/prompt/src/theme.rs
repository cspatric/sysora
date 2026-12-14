use crate::capabilities::Capabilities;
use crate::style::{Painter, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Symbols {
    pub intro: &'static str,
    pub rail: &'static str,
    pub end: &'static str,
    pub active: &'static str,
    pub done: &'static str,
    pub cancelled: &'static str,
    pub warning: &'static str,
    pub failure: &'static str,
    pub info: &'static str,
    pub radio_on: &'static str,
    pub radio_off: &'static str,
    pub check_on: &'static str,
    pub check_off: &'static str,
    pub pointer: &'static str,
    pub horizontal: &'static str,
    pub top_right: &'static str,
    pub bottom_right: &'static str,
    pub branch: &'static str,
    pub up: &'static str,
    pub down: &'static str,
    pub ellipsis: &'static str,
}

impl Symbols {
    pub const UNICODE: Self = Self {
        intro: "┌",
        rail: "│",
        end: "└",
        active: "◆",
        done: "◇",
        cancelled: "■",
        warning: "▲",
        failure: "✖",
        info: "●",
        radio_on: "●",
        radio_off: "○",
        check_on: "◼",
        check_off: "◻",
        pointer: "›",
        horizontal: "─",
        top_right: "╮",
        bottom_right: "╯",
        branch: "├",
        up: "↑",
        down: "↓",
        ellipsis: "…",
    };

    pub const ASCII: Self = Self {
        intro: "+",
        rail: "|",
        end: "+",
        active: "*",
        done: "o",
        cancelled: "x",
        warning: "!",
        failure: "x",
        info: "i",
        radio_on: "(*)",
        radio_off: "( )",
        check_on: "[x]",
        check_off: "[ ]",
        pointer: ">",
        horizontal: "-",
        top_right: "+",
        bottom_right: "+",
        branch: "+",
        up: "^",
        down: "v",
        ellipsis: "...",
    };
}

const ACCENT: Style = Style::new().rgb(0, 190, 255);
const SUCCESS: Style = Style::new().rgb(80, 220, 120);
const WARNING: Style = Style::new().rgb(255, 200, 60);
const DANGER: Style = Style::new().rgb(255, 90, 90);
const MUTED: Style = Style::new().rgb(125, 135, 150);
const STRONG: Style = Style::new().bold();
const SELECTED: Style = Style::new().rgb(0, 190, 255).bold();
const CURSOR: Style = Style::new().reverse();

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    symbols: Symbols,
    painter: Painter,
}

impl Theme {
    pub fn new(capabilities: &Capabilities) -> Self {
        let symbols = if capabilities.unicode { Symbols::UNICODE } else { Symbols::ASCII };
        Self { symbols, painter: Painter::new(capabilities.color) }
    }

    pub const fn symbols(&self) -> &Symbols {
        &self.symbols
    }

    pub const fn painter(&self) -> Painter {
        self.painter
    }

    pub fn accent(&self, text: &str) -> String {
        self.painter.paint(ACCENT, text)
    }

    pub fn success(&self, text: &str) -> String {
        self.painter.paint(SUCCESS, text)
    }

    pub fn warning(&self, text: &str) -> String {
        self.painter.paint(WARNING, text)
    }

    pub fn danger(&self, text: &str) -> String {
        self.painter.paint(DANGER, text)
    }

    pub fn muted(&self, text: &str) -> String {
        self.painter.paint(MUTED, text)
    }

    pub fn strong(&self, text: &str) -> String {
        self.painter.paint(STRONG, text)
    }

    pub fn selected(&self, text: &str) -> String {
        self.painter.paint(SELECTED, text)
    }

    pub fn cursor(&self, text: &str) -> String {
        self.painter.paint(CURSOR, text)
    }

    pub fn rail(&self) -> String {
        self.muted(self.symbols.rail)
    }
}

#[cfg(test)]
mod tests {
    use super::{Symbols, Theme};
    use crate::capabilities::Capabilities;

    #[test]
    fn unicode_support_chooses_the_symbol_set() {
        assert_eq!(*Theme::new(&Capabilities::rich()).symbols(), Symbols::UNICODE);
        assert_eq!(*Theme::new(&Capabilities::plain()).symbols(), Symbols::ASCII);
    }

    #[test]
    fn every_ascii_symbol_is_ascii_and_every_unicode_symbol_is_one_column() {
        let ascii = Symbols::ASCII;
        for symbol in [
            ascii.intro,
            ascii.rail,
            ascii.end,
            ascii.active,
            ascii.done,
            ascii.radio_on,
            ascii.check_on,
        ] {
            assert!(symbol.is_ascii(), "{symbol}");
        }
        let unicode = Symbols::UNICODE;
        for symbol in [
            unicode.intro,
            unicode.rail,
            unicode.end,
            unicode.active,
            unicode.done,
            unicode.radio_on,
            unicode.check_on,
            unicode.pointer,
            unicode.horizontal,
        ] {
            assert_eq!(crate::text::visible_width(symbol), 1, "{symbol}");
        }
    }

    #[test]
    fn plain_themes_paint_nothing() {
        let theme = Theme::new(&Capabilities::plain());
        assert_eq!(theme.accent("a"), "a");
        assert_eq!(theme.strong("b"), "b");
        assert_eq!(theme.rail(), "|");
    }

    #[test]
    fn rich_themes_wrap_text_in_escape_sequences() {
        let theme = Theme::new(&Capabilities::rich());
        let text = theme.success("ok");
        assert!(text.starts_with("\u{1b}["));
        assert_eq!(crate::text::strip_ansi(&text), "ok");
    }
}
