use crate::capabilities::ColorSupport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Rgb(u8, u8, u8),
    Ansi(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Style {
    pub foreground: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
}

impl Style {
    pub const fn new() -> Self {
        Self {
            foreground: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            reverse: false,
        }
    }

    #[must_use]
    pub const fn rgb(mut self, red: u8, green: u8, blue: u8) -> Self {
        self.foreground = Some(Color::Rgb(red, green, blue));
        self
    }

    #[must_use]
    pub const fn ansi(mut self, code: u8) -> Self {
        self.foreground = Some(Color::Ansi(code));
        self
    }

    #[must_use]
    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    #[must_use]
    pub const fn dim(mut self) -> Self {
        self.dim = true;
        self
    }

    #[must_use]
    pub const fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    #[must_use]
    pub const fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    #[must_use]
    pub const fn reverse(mut self) -> Self {
        self.reverse = true;
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Painter {
    support: ColorSupport,
}

impl Painter {
    pub const fn new(support: ColorSupport) -> Self {
        Self { support }
    }

    pub const fn support(self) -> ColorSupport {
        self.support
    }

    pub fn paint(self, style: Style, text: &str) -> String {
        if self.support == ColorSupport::None || text.is_empty() {
            return text.to_owned();
        }
        let parameters = self.parameters(style);
        if parameters.is_empty() {
            return text.to_owned();
        }
        format!("\u{1b}[{parameters}m{text}\u{1b}[0m")
    }

    fn parameters(self, style: Style) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (enabled, code) in [
            (style.bold, "1"),
            (style.dim, "2"),
            (style.italic, "3"),
            (style.underline, "4"),
            (style.reverse, "7"),
        ] {
            if enabled {
                parts.push(code.to_owned());
            }
        }
        if let Some(color) = style.foreground {
            parts.push(self.foreground(color));
        }
        parts.join(";")
    }

    fn foreground(self, color: Color) -> String {
        match (color, self.support) {
            (Color::Ansi(code), _) => ansi16_code(code).to_string(),
            (Color::Rgb(red, green, blue), ColorSupport::TrueColor) => {
                format!("38;2;{red};{green};{blue}")
            }
            (Color::Rgb(red, green, blue), ColorSupport::Ansi256) => {
                format!("38;5;{}", to_ansi256(red, green, blue))
            }
            (Color::Rgb(red, green, blue), _) => to_ansi16(red, green, blue).to_string(),
        }
    }
}

fn ansi16_code(code: u8) -> u8 {
    if code < 8 { 30 + code } else { 90 + (code - 8).min(7) }
}

fn cube_level(component: u8) -> u16 {
    (u16::from(component) * 5 + 127) / 255
}

pub fn to_ansi256(red: u8, green: u8, blue: u8) -> u8 {
    if red == green && green == blue {
        return match red {
            0..=7 => 16,
            249..=255 => 231,
            gray => 232 + u8::try_from((u16::from(gray) - 8) * 24 / 247).unwrap_or(23),
        };
    }
    let index = 16 + 36 * cube_level(red) + 6 * cube_level(green) + cube_level(blue);
    u8::try_from(index).unwrap_or(231)
}

pub fn to_ansi16(red: u8, green: u8, blue: u8) -> u8 {
    let strongest = red.max(green).max(blue);
    let base = u8::from(red > 127) | (u8::from(green > 127) << 1) | (u8::from(blue > 127) << 2);
    if base == 0 {
        return if strongest >= 90 { 90 } else { 30 };
    }
    if strongest > 191 { 90 + base } else { 30 + base }
}

pub fn mix(from: (u8, u8, u8), to: (u8, u8, u8), step: usize, steps: usize) -> (u8, u8, u8) {
    let steps = steps.max(1);
    let step = step.min(steps);
    let blend = |first: u8, second: u8| -> u8 {
        let first = i64::from(first);
        let second = i64::from(second);
        let step = i64::try_from(step).unwrap_or(0);
        let steps = i64::try_from(steps).unwrap_or(1);
        u8::try_from(first + (second - first) * step / steps).unwrap_or(u8::MAX)
    };
    (blend(from.0, to.0), blend(from.1, to.1), blend(from.2, to.2))
}

#[cfg(test)]
mod tests {
    use super::{Painter, Style, mix, to_ansi16, to_ansi256};
    use crate::capabilities::ColorSupport;

    #[test]
    fn without_color_text_is_left_alone() {
        let painter = Painter::new(ColorSupport::None);
        assert_eq!(painter.paint(Style::new().bold().rgb(1, 2, 3), "text"), "text");
    }

    #[test]
    fn an_empty_style_adds_nothing() {
        assert_eq!(Painter::new(ColorSupport::TrueColor).paint(Style::new(), "text"), "text");
        assert_eq!(Painter::new(ColorSupport::TrueColor).paint(Style::new().bold(), ""), "");
    }

    #[test]
    fn truecolor_writes_the_components() {
        let painter = Painter::new(ColorSupport::TrueColor);
        assert_eq!(
            painter.paint(Style::new().rgb(10, 20, 30), "x"),
            "\u{1b}[38;2;10;20;30mx\u{1b}[0m"
        );
    }

    #[test]
    fn attributes_come_before_the_color() {
        let painter = Painter::new(ColorSupport::TrueColor);
        let style = Style::new().bold().dim().italic().underline().reverse().rgb(1, 2, 3);
        assert_eq!(painter.paint(style, "x"), "\u{1b}[1;2;3;4;7;38;2;1;2;3mx\u{1b}[0m");
    }

    #[test]
    fn rgb_is_reduced_for_poorer_terminals() {
        let style = Style::new().rgb(255, 0, 0);
        assert_eq!(
            Painter::new(ColorSupport::Ansi256).paint(style, "x"),
            "\u{1b}[38;5;196mx\u{1b}[0m"
        );
        assert_eq!(Painter::new(ColorSupport::Ansi16).paint(style, "x"), "\u{1b}[91mx\u{1b}[0m");
    }

    #[test]
    fn named_ansi_colors_use_the_basic_and_bright_codes() {
        let painter = Painter::new(ColorSupport::Ansi16);
        assert_eq!(painter.paint(Style::new().ansi(2), "x"), "\u{1b}[32mx\u{1b}[0m");
        assert_eq!(painter.paint(Style::new().ansi(8), "x"), "\u{1b}[90mx\u{1b}[0m");
        assert_eq!(painter.paint(Style::new().ansi(14), "x"), "\u{1b}[96mx\u{1b}[0m");
    }

    #[test]
    fn the_256_palette_mapping() {
        assert_eq!(to_ansi256(0, 0, 0), 16);
        assert_eq!(to_ansi256(255, 255, 255), 231);
        assert_eq!(to_ansi256(0, 255, 0), 46);
        assert_eq!(to_ansi256(0, 0, 255), 21);
        assert_eq!(to_ansi256(128, 128, 128), 243);
        assert!((232..=255).contains(&to_ansi256(40, 40, 40)));
    }

    #[test]
    fn the_16_color_mapping() {
        assert_eq!(to_ansi16(0, 0, 0), 30);
        assert_eq!(to_ansi16(120, 120, 120), 90);
        assert_eq!(to_ansi16(255, 255, 255), 97);
        assert_eq!(to_ansi16(0, 160, 0), 32);
        assert_eq!(to_ansi16(0, 220, 255), 96);
    }

    #[test]
    fn mixing_walks_from_one_color_to_the_other() {
        assert_eq!(mix((0, 0, 0), (100, 200, 50), 0, 10), (0, 0, 0));
        assert_eq!(mix((0, 0, 0), (100, 200, 50), 5, 10), (50, 100, 25));
        assert_eq!(mix((0, 0, 0), (100, 200, 50), 10, 10), (100, 200, 50));
        assert_eq!(mix((100, 100, 100), (0, 0, 0), 5, 10), (50, 50, 50));
        assert_eq!(mix((0, 0, 0), (10, 10, 10), 99, 0), (10, 10, 10));
    }
}
