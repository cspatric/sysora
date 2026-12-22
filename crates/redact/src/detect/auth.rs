use crate::Kind;
use crate::charset::{BASE64, TOKEN68, is_alphanumeric, is_horizontal_space};
use crate::spans::Spans;

const MAX_TOKEN: usize = 4096;
const MAX_SPACES: usize = 4;
const MIN_TOKEN: usize = 8;
const MIN_BASIC: usize = 12;
const LONG_BASIC: usize = 20;

pub(crate) fn scan(text: &str, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if (byte == b'b' || byte == b'B')
            && word_boundary(bytes, index)
            && let Some((start, end, kind)) = scheme(bytes, index)
        {
            spans.push(text, start, end, kind);
            index = end;
            continue;
        }
        index += 1;
    }
}

fn word_boundary(bytes: &[u8], index: usize) -> bool {
    index == 0 || bytes.get(index - 1).is_none_or(|byte| !is_alphanumeric(*byte) && *byte != b'_')
}

fn starts_with_ignore_case(bytes: &[u8], word: &[u8]) -> bool {
    bytes.len() >= word.len() && bytes[..word.len()].eq_ignore_ascii_case(word)
}

fn scheme(bytes: &[u8], at: usize) -> Option<(usize, usize, Kind)> {
    let rest = bytes.get(at..)?;
    let (length, kind) = if starts_with_ignore_case(rest, b"bearer") {
        (6, Kind::Bearer)
    } else if starts_with_ignore_case(rest, b"basic") {
        (5, Kind::BasicAuth)
    } else {
        return None;
    };
    let after = rest.get(length..)?;
    let spaces =
        after.iter().take(MAX_SPACES + 1).take_while(|byte| is_horizontal_space(**byte)).count();
    if spaces == 0 || spaces > MAX_SPACES {
        return None;
    }
    let token_start = at + length + spaces;
    let token = bytes.get(token_start..)?;
    let end = match kind {
        Kind::Bearer => bearer_end(token)?,
        _ => basic_end(token)?,
    };
    Some((token_start, token_start + end, kind))
}

fn bearer_end(token: &[u8]) -> Option<usize> {
    let body = token.iter().take(MAX_TOKEN).take_while(|byte| TOKEN68.contains(**byte)).count();
    let mut end = body;
    while end < token.len().min(body + 2) && token.get(end) == Some(&b'=') {
        end += 1;
    }
    let value = token.get(..body)?;
    if body >= MIN_TOKEN && crate::shape::looks_secret(value) { Some(end) } else { None }
}

fn basic_end(token: &[u8]) -> Option<usize> {
    let body = token.iter().take(MAX_TOKEN).take_while(|byte| BASE64.contains(**byte)).count();
    let mut end = body;
    while end < token.len().min(body + 2) && token.get(end) == Some(&b'=') {
        end += 1;
    }
    let value = token.get(..body)?;
    let upper = value.iter().any(u8::is_ascii_uppercase);
    let lower = value.iter().any(u8::is_ascii_lowercase);
    let digit = value.iter().any(u8::is_ascii_digit);
    let symbol = value.iter().any(|byte| matches!(byte, b'+' | b'/')) || end > body;
    let plausible = upper
        && lower
        && (digit || symbol || body >= LONG_BASIC)
        && !super::entropy::identifier_like(value);
    if body >= MIN_BASIC && plausible { Some(end) } else { None }
}

#[cfg(test)]
mod tests {
    use super::scan;
    use crate::Kind;
    use crate::spans::{Span, Spans};

    fn spans_of(text: &str) -> Vec<Span> {
        let mut spans = Spans::default();
        scan(text, &mut spans);
        spans.merged()
    }

    #[test]
    fn a_bearer_token_is_masked_and_the_scheme_stays() {
        let text = "Authorization: Bearer abc123DEF456ghi789 trailing";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, Kind::Bearer);
        assert_eq!(&text[spans[0].start..spans[0].end], "abc123DEF456ghi789");
    }

    #[test]
    fn the_scheme_is_case_insensitive() {
        assert_eq!(spans_of("BEARER abc123DEF456ghi789").len(), 1);
        assert_eq!(spans_of("bearer abc123DEF456ghi789").len(), 1);
    }

    #[test]
    fn basic_credentials_are_masked() {
        let text = "Basic dXNlcjpwYXNzd29yZDEyMw==";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, Kind::BasicAuth);
        assert_eq!(&text[spans[0].start..spans[0].end], "dXNlcjpwYXNzd29yZDEyMw==");
    }

    #[test]
    fn a_long_basic_token_without_digits_is_still_masked() {
        let text = "sent Basic GYbBrVeOXfeZzcOzHeYzzdKRQlLqoweC to the proxy";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].start..spans[0].end], "GYbBrVeOXfeZzcOzHeYzzdKRQlLqoweC");
    }

    #[test]
    fn prose_that_starts_with_the_scheme_word_is_left_alone() {
        for text in [
            "bearer authentication is required",
            "Bearer token missing",
            "Basic configuration applied",
            "the basic Settings page",
            "Basic ConfigurationManager",
            "basic  ",
        ] {
            assert!(spans_of(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn an_already_masked_token_is_not_matched_again() {
        assert_eq!(spans_of("Authorization: Bearer [REDACTED:bearer]").len(), 0);
        assert_eq!(spans_of("Basic [REDACTED:basic_auth]").len(), 0);
    }

    #[test]
    fn a_word_that_merely_contains_the_scheme_is_ignored() {
        assert_eq!(spans_of("rebearer abc123DEF456ghi789").len(), 0);
        assert_eq!(spans_of("my_bearer abc123DEF456ghi789").len(), 0);
    }

    #[test]
    fn long_inputs_stay_linear() {
        let text = "bearer ".repeat(150_000);
        let started = std::time::Instant::now();
        assert_eq!(spans_of(&text).len(), 0);
        let text = format!("bearer {}", "a1".repeat(1 << 19));
        assert_eq!(spans_of(&text).len(), 1);
        assert!(started.elapsed().as_secs() < 5);
    }
}
