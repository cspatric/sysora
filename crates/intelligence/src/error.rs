use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("the providers file is not valid TOML (line {line}, column {column})")]
    Syntax { line: usize, column: usize },
    #[error("{path}: {message}")]
    Invalid { path: String, message: String },
    #[error(
        "{path}: a literal secret is not accepted here, use env:NAME, file:/path or credential:NAME"
    )]
    LiteralSecret { path: String },
    #[error("the providers file could not be written back as TOML")]
    Render,
}

pub fn invalid(path: impl Into<String>, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid { path: path.into(), message: message.into() }
}

pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let upto = &text[..offset.min(text.len())];
    let line = upto.matches('\n').count() + 1;
    let column = upto.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
    (line, column)
}

pub fn sanitize(message: &str) -> String {
    let mut cleaned = String::with_capacity(message.len());
    let mut inside = false;
    for character in message.chars() {
        if character == '"' {
            inside = !inside;
            if inside {
                cleaned.push_str("\"…\"");
            }
            continue;
        }
        if !inside {
            cleaned.push(character);
        }
    }
    cleaned.lines().next().unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::{position, sanitize};

    #[test]
    fn a_message_never_keeps_a_quoted_value() {
        let cleaned = sanitize("invalid type: string \"sk-live-0123456789\", expected u32");
        assert_eq!(cleaned, "invalid type: string \"…\", expected u32");
        assert_eq!(sanitize("missing field `kind`"), "missing field `kind`");
        assert_eq!(sanitize("first line\nsecond \"x\""), "first line");
    }

    #[test]
    fn positions_count_lines_and_columns_from_one() {
        assert_eq!(position("ab\ncd", 0), (1, 1));
        assert_eq!(position("ab\ncd", 4), (2, 2));
        assert_eq!(position("ab", 99), (1, 3));
    }
}
