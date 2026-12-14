#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorSupport {
    None,
    Ansi16,
    Ansi256,
    TrueColor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub color: ColorSupport,
    pub unicode: bool,
    pub animation: bool,
}

impl Capabilities {
    pub const fn new(color: ColorSupport, unicode: bool, animation: bool) -> Self {
        Self { color, unicode, animation }
    }

    pub const fn plain() -> Self {
        Self::new(ColorSupport::None, false, false)
    }

    pub const fn rich() -> Self {
        Self::new(ColorSupport::TrueColor, true, true)
    }

    pub fn detect(lookup: impl Fn(&str) -> Option<String>, terminal: bool, animate: bool) -> Self {
        let set = |name: &str| lookup(name).filter(|value| !value.is_empty());
        let term = set("TERM");
        let capable = terminal && term.as_deref().is_some_and(|term| term != "dumb");
        let color = if !capable || set("NO_COLOR").is_some() {
            ColorSupport::None
        } else if set("COLORTERM").is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("truecolor") || value.contains("24bit")
        }) {
            ColorSupport::TrueColor
        } else if term.as_deref().is_some_and(|term| term.contains("256color")) {
            ColorSupport::Ansi256
        } else {
            ColorSupport::Ansi16
        };
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(set).unwrap_or_default();
        let locale = locale.to_ascii_lowercase();
        let unicode = locale.contains("utf-8") || locale.contains("utf8");
        let quiet = set("CI").is_some() || set("SYSORA_NO_ANIMATION").is_some();
        Self { color, unicode, animation: capable && animate && !quiet }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Capabilities, ColorSupport};

    fn detect(variables: &[(&str, &str)], terminal: bool, animate: bool) -> Capabilities {
        let map: HashMap<String, String> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        Capabilities::detect(|name| map.get(name).cloned(), terminal, animate)
    }

    #[test]
    fn a_modern_terminal_gets_everything() {
        let found = detect(
            &[("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("LANG", "en_US.UTF-8")],
            true,
            true,
        );
        assert_eq!(found, Capabilities::rich());
    }

    #[test]
    fn colors_follow_term_and_colorterm() {
        assert_eq!(detect(&[("TERM", "xterm-256color")], true, true).color, ColorSupport::Ansi256);
        assert_eq!(detect(&[("TERM", "xterm")], true, true).color, ColorSupport::Ansi16);
        assert_eq!(
            detect(&[("TERM", "xterm"), ("COLORTERM", "24bit")], true, true).color,
            ColorSupport::TrueColor
        );
    }

    #[test]
    fn no_color_dumb_terminals_and_pipes_get_no_color() {
        let rich = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];
        assert_eq!(
            detect(&[rich[0], rich[1], ("NO_COLOR", "1")], true, true).color,
            ColorSupport::None
        );
        assert_eq!(detect(&[("TERM", "dumb")], true, true).color, ColorSupport::None);
        assert_eq!(detect(&[], true, true).color, ColorSupport::None);
        assert_eq!(detect(&rich, false, true).color, ColorSupport::None);
        assert_eq!(
            detect(&[("TERM", "xterm"), ("NO_COLOR", "")], true, true).color,
            ColorSupport::Ansi16
        );
    }

    #[test]
    fn unicode_comes_from_the_first_locale_variable_that_is_set() {
        assert!(detect(&[("LANG", "C.UTF-8")], true, true).unicode);
        assert!(detect(&[("LC_ALL", "pt_BR.utf8")], true, true).unicode);
        assert!(!detect(&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")], true, true).unicode);
        assert!(!detect(&[], true, true).unicode);
    }

    #[test]
    fn animation_needs_a_terminal_and_is_switched_off_by_flags_and_ci() {
        let base = [("TERM", "xterm")];
        assert!(detect(&base, true, true).animation);
        assert!(!detect(&base, true, false).animation);
        assert!(!detect(&base, false, true).animation);
        assert!(!detect(&[base[0], ("CI", "true")], true, true).animation);
        assert!(!detect(&[base[0], ("SYSORA_NO_ANIMATION", "1")], true, true).animation);
        assert!(!detect(&[("TERM", "dumb")], true, true).animation);
    }

    #[test]
    fn plain_has_no_extras() {
        let plain = Capabilities::plain();
        assert_eq!(plain.color, ColorSupport::None);
        assert!(!plain.unicode && !plain.animation);
    }
}
