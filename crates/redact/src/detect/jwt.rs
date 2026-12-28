use super::pem::find;
use crate::Kind;
use crate::charset::{URL_SAFE, URL_SAFE_DOT};
use crate::spans::Spans;

const MAX_SEGMENT: usize = 8192;
const MIN_HEADER: usize = 10;
const MIN_PAYLOAD: usize = 6;

pub(crate) fn scan(text: &str, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(offset) = bytes.get(index..).and_then(|rest| find(rest, b"eyJ")) {
        let start = index + offset;
        if (start == 0 || bytes.get(start - 1).is_none_or(|byte| !URL_SAFE_DOT.contains(*byte)))
            && let Some(end) = token_end(bytes, start)
        {
            spans.push(text, start, end, Kind::Jwt);
            index = end;
            continue;
        }
        index = start + 1;
    }
}

fn segment(bytes: &[u8], start: usize) -> usize {
    bytes
        .get(start..)
        .unwrap_or_default()
        .iter()
        .take(MAX_SEGMENT)
        .take_while(|byte| URL_SAFE.contains(**byte))
        .count()
}

fn token_end(bytes: &[u8], start: usize) -> Option<usize> {
    let header = segment(bytes, start);
    if header < MIN_HEADER {
        return None;
    }
    let first_dot = start + header;
    if bytes.get(first_dot) != Some(&b'.') {
        return None;
    }
    let payload = segment(bytes, first_dot + 1);
    if payload < MIN_PAYLOAD {
        return None;
    }
    let second_dot = first_dot + 1 + payload;
    if bytes.get(second_dot) != Some(&b'.') {
        return None;
    }
    let signature = segment(bytes, second_dot + 1);
    Some(second_dot + 1 + signature)
}

#[cfg(test)]
mod tests {
    use super::scan;
    use crate::Kind;
    use crate::spans::{Span, Spans};

    const JWT: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    fn spans_of(text: &str) -> Vec<Span> {
        let mut spans = Spans::default();
        scan(text, &mut spans);
        spans.merged()
    }

    #[test]
    fn a_signed_token_is_one_span() {
        let text = format!("token {JWT} end");
        let spans = spans_of(&text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, Kind::Jwt);
        assert_eq!(&text[spans[0].start..spans[0].end], JWT);
    }

    #[test]
    fn an_unsecured_token_with_an_empty_signature_matches() {
        let text = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ4In0. rest";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].start..spans[0].end], "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ4In0.");
    }

    #[test]
    fn two_segments_or_a_short_header_are_not_tokens() {
        assert_eq!(spans_of("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0").len(), 0);
        assert_eq!(spans_of("eyJhbGc.eyJzdWIiOiIxIn0.sig").len(), 0);
    }

    #[test]
    fn a_token_glued_to_a_longer_word_is_not_matched() {
        assert_eq!(spans_of(&format!("x{JWT}")).len(), 0);
        assert_eq!(spans_of(&format!("a.{JWT}")).len(), 0);
    }

    #[test]
    fn repeated_headers_stay_linear() {
        let text = "eyJhbGciOiJIUzI1NiJ9 ".repeat(50_000);
        let started = std::time::Instant::now();
        assert_eq!(spans_of(&text).len(), 0);
        let text = format!("eyJ{}", "a".repeat(1 << 20));
        assert_eq!(spans_of(&text).len(), 0);
        assert!(started.elapsed().as_secs() < 5);
    }
}
