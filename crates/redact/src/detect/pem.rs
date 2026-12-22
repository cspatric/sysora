use crate::Kind;
use crate::spans::Spans;

const BEGIN: &[u8] = b"-----BEGIN ";
const END: &[u8] = b"-----END ";
const DASHES: &[u8] = b"-----";
const MAX_LABEL: usize = 48;

pub(crate) const MAX_BLOCK: usize = 16 * 1024;

pub(crate) fn scan(text: &str, spans: &mut Spans) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut open = None;
    while index < bytes.len() {
        let Some(offset) = find(bytes.get(index..).unwrap_or_default(), BEGIN) else {
            return open;
        };
        let begin = index + offset;
        match private_header(bytes, begin) {
            Some(header_end) => {
                let (end, terminated) = block_end(bytes, header_end);
                spans.push(text, begin, end, Kind::PrivateKey);
                open = (!terminated && end == bytes.len())
                    .then(|| MAX_BLOCK.saturating_sub(end - header_end));
                index = end.max(begin + 1);
            }
            None => index = begin + 1,
        }
    }
    open
}

pub(crate) fn private_header(bytes: &[u8], begin: usize) -> Option<usize> {
    let label_start = begin + BEGIN.len();
    let rest = bytes.get(label_start..)?;
    let label_length = rest
        .iter()
        .take(MAX_LABEL)
        .take_while(|byte| byte.is_ascii_uppercase() || **byte == b' ')
        .count();
    let label = rest.get(..label_length)?;
    if !rest.get(label_length..)?.starts_with(DASHES) {
        return None;
    }
    if !(label.ends_with(b"PRIVATE KEY") || label.ends_with(b"PRIVATE KEY BLOCK")) {
        return None;
    }
    Some(label_start + label_length + DASHES.len())
}

pub(crate) fn block_end(bytes: &[u8], header_end: usize) -> (usize, bool) {
    let limit = bytes.len().min(header_end.saturating_add(MAX_BLOCK));
    let window = bytes.get(header_end..limit).unwrap_or_default();
    match find(window, END) {
        Some(offset) => {
            let marker_end = header_end + offset + END.len();
            (closing_dashes(bytes, marker_end, limit).unwrap_or(marker_end), true)
        }
        None => (limit, false),
    }
}

fn closing_dashes(bytes: &[u8], label_start: usize, limit: usize) -> Option<usize> {
    let rest = bytes.get(label_start..limit)?;
    let label_length = rest
        .iter()
        .take(MAX_LABEL)
        .take_while(|byte| byte.is_ascii_uppercase() || **byte == b' ')
        .count();
    if rest.get(label_length..)?.starts_with(DASHES) {
        Some(label_start + label_length + DASHES.len())
    } else {
        None
    }
}

pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

pub(crate) fn end_marker_close(bytes: &[u8]) -> Option<usize> {
    let offset = find(bytes, END)?;
    let marker_end = offset + END.len();
    closing_dashes(bytes, marker_end, bytes.len()).or(Some(marker_end))
}

#[cfg(test)]
mod tests {
    use super::{MAX_BLOCK, end_marker_close, scan};
    use crate::Kind;
    use crate::spans::{Span, Spans};

    fn spans_of(text: &str) -> Vec<Span> {
        let mut spans = Spans::default();
        let _ = scan(text, &mut spans);
        spans.merged()
    }

    #[test]
    fn a_complete_private_key_block_is_one_span() {
        let text = "before -----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc\n-----END RSA PRIVATE KEY----- after";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, Kind::PrivateKey);
        assert_eq!(&text[..spans[0].start], "before ");
        assert_eq!(&text[spans[0].end..], " after");
    }

    #[test]
    fn every_private_key_label_is_recognized() {
        for label in [
            "PRIVATE KEY",
            "RSA PRIVATE KEY",
            "EC PRIVATE KEY",
            "DSA PRIVATE KEY",
            "OPENSSH PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
            "PGP PRIVATE KEY BLOCK",
        ] {
            let text = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----");
            let spans = spans_of(&text);
            assert_eq!(spans.len(), 1, "{label}");
            assert_eq!(spans[0].end, text.len(), "{label}");
        }
    }

    #[test]
    fn public_material_is_left_alone() {
        for label in ["CERTIFICATE", "PUBLIC KEY", "RSA PUBLIC KEY", "PGP PUBLIC KEY BLOCK"] {
            let text = format!("-----BEGIN {label}-----\nAAAA\n-----END {label}-----");
            assert!(spans_of(&text).is_empty(), "{label}");
        }
    }

    #[test]
    fn an_unterminated_block_is_masked_to_the_end_of_the_input() {
        let text = "x -----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].end, text.len());
    }

    #[test]
    fn an_unterminated_block_is_masked_for_at_most_the_block_limit() {
        let tail = "A".repeat(MAX_BLOCK * 3);
        let text = format!("-----BEGIN PRIVATE KEY-----{tail}");
        let spans = spans_of(&text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].end, "-----BEGIN PRIVATE KEY-----".len() + MAX_BLOCK);
    }

    #[test]
    fn escaped_newlines_inside_json_do_not_end_the_block() {
        let text = r#"{"private_key": "-----BEGIN PRIVATE KEY-----\nMIIE\nabc\n-----END PRIVATE KEY-----\n", "x": 1}"#;
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1);
        assert!(text[spans[0].end..].starts_with("\\n\", \"x\""));
    }

    #[test]
    fn the_scan_reports_a_block_that_is_still_open_at_the_end() {
        let mut spans = Spans::default();
        let open = scan("a\n-----BEGIN PRIVATE KEY-----\nMIIE", &mut spans);
        assert_eq!(open, Some(MAX_BLOCK - "\nMIIE".len()));
        let mut spans = Spans::default();
        assert_eq!(
            scan("-----BEGIN PRIVATE KEY-----\nx\n-----END PRIVATE KEY-----", &mut spans),
            None
        );
        let mut spans = Spans::default();
        assert_eq!(scan("nothing here", &mut spans), None);
    }

    #[test]
    fn many_unterminated_headers_stay_linear() {
        let text = "-----BEGIN PRIVATE KEY-----".repeat(40_000);
        let started = std::time::Instant::now();
        let spans = spans_of(&text);
        assert!(started.elapsed().as_secs() < 5);
        assert_ne!(spans.len(), 0);
    }

    #[test]
    fn a_long_dash_run_stays_linear() {
        let text = "-".repeat(1 << 20);
        let started = std::time::Instant::now();
        assert_eq!(spans_of(&text).len(), 0);
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn the_end_marker_close_finds_the_end_of_a_block_in_a_stream() {
        assert_eq!(end_marker_close(b"abc\n-----END PRIVATE KEY-----\nrest"), Some(29));
        assert_eq!(end_marker_close(b"no marker here"), None);
        assert_eq!(end_marker_close(b"-----END broken"), Some(9));
    }
}
