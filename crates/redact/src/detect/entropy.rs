use crate::Kind;
use crate::charset::{ENTROPY_ALPHABET, HEX};
use crate::spans::Spans;

const MAX_PADDING: usize = 2;
const MIN_WORD: usize = 4;
const MIN_SHORT_WORD: usize = 3;
const MIN_HEX_ID: usize = 6;
const MAX_CONSONANTS: usize = 4;
const LOOKBEHIND: usize = 8;
const DIGEST_PREFIXES: &[&[u8]] = &[b"sha1-", b"sha256-", b"sha384-", b"sha512-"];
const DIGEST_LABELS: &[&[u8]] = &[
    b"sha1:", b"sha256:", b"sha384:", b"sha512:", b"md5:", b"digest:", b"sha1=", b"sha256=",
    b"md5=",
];
const PUBLIC_KEY_PREFIXES: &[&[u8]] =
    &[b"AAAAB3NzaC1", b"AAAAC3NzaC1", b"AAAAE2VjZHNh", b"AAAAD3NzaC1"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Entropy {
    pub(crate) min_length: usize,
    pub(crate) threshold: f64,
}

pub(crate) fn scan(text: &str, settings: &Entropy, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !ENTROPY_ALPHABET.contains(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && ENTROPY_ALPHABET.contains(bytes[index]) {
            index += 1;
        }
        let run_end = index;
        if run_end - start < settings.min_length {
            continue;
        }
        let mut padded = run_end;
        while padded < bytes.len() && padded < run_end + MAX_PADDING && bytes[padded] == b'=' {
            padded += 1;
        }
        evaluate(text, start, run_end, padded, settings, spans);
        index = index.max(padded);
    }
}

fn evaluate(
    text: &str,
    start: usize,
    end: usize,
    padded: usize,
    settings: &Entropy,
    spans: &mut Spans,
) {
    let bytes = text.as_bytes();
    let run = bytes.get(start..end).unwrap_or_default();
    if !run.contains(&b'/') {
        if qualifies(bytes, start, run, settings) {
            spans.push(text, start, padded, Kind::HighEntropy);
        }
        return;
    }
    let mut flagged = false;
    let mut segment_start = start;
    for (offset, byte) in run.iter().enumerate() {
        if *byte == b'/' {
            flagged |= check_segment(text, segment_start, start + offset, settings, spans);
            segment_start = start + offset + 1;
        }
    }
    let last_end = if padded > end { padded } else { end };
    flagged |= check_segment(text, segment_start, last_end, settings, spans);
    if !flagged && qualifies(bytes, start, run, settings) {
        spans.push(text, start, padded, Kind::HighEntropy);
    }
}

fn check_segment(
    text: &str,
    start: usize,
    end: usize,
    settings: &Entropy,
    spans: &mut Spans,
) -> bool {
    let bytes = text.as_bytes();
    let segment = bytes.get(start..end).unwrap_or_default();
    let body =
        segment.strip_suffix(b"==").or_else(|| segment.strip_suffix(b"=")).unwrap_or(segment);
    if body.len() < settings.min_length || !qualifies(bytes, start, body, settings) {
        return false;
    }
    spans.push(text, start, end, Kind::HighEntropy);
    true
}

fn digest_label_before(bytes: &[u8], start: usize) -> bool {
    let window = bytes.get(start.saturating_sub(LOOKBEHIND)..start).unwrap_or_default();
    let lowered: Vec<u8> = window.iter().map(u8::to_ascii_lowercase).collect();
    DIGEST_LABELS.iter().any(|label| lowered.ends_with(label))
}

pub(crate) fn qualifies(bytes: &[u8], start: usize, token: &[u8], settings: &Entropy) -> bool {
    if token.len() < settings.min_length {
        return false;
    }
    if DIGEST_PREFIXES.iter().chain(PUBLIC_KEY_PREFIXES).any(|prefix| token.starts_with(prefix)) {
        return false;
    }
    if !mixed_classes(token) || identifier_like(token) || digest_label_before(bytes, start) {
        return false;
    }
    shannon(token) >= settings.threshold
}

fn mixed_classes(token: &[u8]) -> bool {
    let lower = token.iter().any(u8::is_ascii_lowercase);
    let upper = token.iter().any(u8::is_ascii_uppercase);
    let rest = token.iter().any(|byte| !byte.is_ascii_alphabetic());
    lower && upper && rest
}

pub(crate) fn identifier_like(token: &[u8]) -> bool {
    let mut covered = 0_usize;
    for segment in token.split(|byte| matches!(byte, b'-' | b'_' | b'/' | b'+')) {
        if (segment.len() >= MIN_HEX_ID && segment.iter().all(|byte| HEX.contains(*byte)))
            || short_word(segment)
        {
            covered += segment.len();
        } else {
            covered += word_characters(segment);
        }
    }
    covered * 2 >= token.len()
}

fn short_word(segment: &[u8]) -> bool {
    segment.len() >= MIN_SHORT_WORD
        && segment.iter().all(u8::is_ascii_lowercase)
        && segment.iter().any(|byte| matches!(byte, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
}

fn word_characters(segment: &[u8]) -> usize {
    let mut covered = 0_usize;
    let mut index = 0;
    while index < segment.len() {
        let start = index;
        let byte = segment[index];
        if byte.is_ascii_lowercase() {
            index = skip_while(segment, index, u8::is_ascii_lowercase);
        } else if byte.is_ascii_uppercase() {
            index = skip_while(segment, index, u8::is_ascii_uppercase);
            if index - start > 1 && segment.get(index).is_some_and(u8::is_ascii_lowercase) {
                index -= 1;
            }
            let capitalized =
                index - start == 1 && segment.get(index).is_some_and(u8::is_ascii_lowercase);
            if !capitalized {
                continue;
            }
            index = skip_while(segment, index, u8::is_ascii_lowercase);
        } else if byte.is_ascii_digit() {
            index = skip_while(segment, index, u8::is_ascii_digit);
            continue;
        } else {
            index += 1;
            continue;
        }
        let word = segment.get(start..index).unwrap_or_default();
        if wordlike(word) {
            covered += word.len();
        }
    }
    covered
}

fn skip_while(bytes: &[u8], mut index: usize, test: fn(&u8) -> bool) -> usize {
    while bytes.get(index).is_some_and(test) {
        index += 1;
    }
    index
}

fn wordlike(word: &[u8]) -> bool {
    if word.len() < MIN_WORD {
        return false;
    }
    let mut vowels = 0_usize;
    let mut consonant_run = 0_usize;
    for byte in word {
        if matches!(byte.to_ascii_lowercase(), b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
            vowels += 1;
            consonant_run = 0;
        } else {
            consonant_run += 1;
            if consonant_run > MAX_CONSONANTS {
                return false;
            }
        }
    }
    vowels * 5 >= word.len() && vowels * 4 <= word.len() * 3
}

pub(crate) fn shannon(token: &[u8]) -> f64 {
    let mut counts = [0_u32; 128];
    let mut total = 0_u32;
    for byte in token {
        if let Some(slot) = counts.get_mut(usize::from(*byte)) {
            *slot += 1;
            total += 1;
        }
    }
    if total == 0 {
        return 0.0;
    }
    let length = f64::from(total);
    counts
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let probability = f64::from(*count) / length;
            -probability * probability.log2()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{Entropy, scan, shannon};
    use crate::spans::Spans;

    const SETTINGS: Entropy = Entropy { min_length: 28, threshold: 4.0 };

    fn flagged(text: &str) -> Vec<String> {
        let mut spans = Spans::default();
        scan(text, &SETTINGS, &mut spans);
        spans.merged().into_iter().map(|span| text[span.start..span.end].to_owned()).collect()
    }

    #[test]
    fn entropy_of_uniform_and_constant_strings() {
        assert!(shannon(b"aaaaaaaa").abs() < 1e-12);
        assert!((shannon(b"abababab") - 1.0).abs() < 1e-12);
        assert!((shannon(b"abcdabcd") - 2.0).abs() < 1e-12);
        assert!(shannon(b"").abs() < 1e-12);
    }

    #[test]
    fn a_random_looking_token_is_flagged() {
        let token = "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU";
        assert_eq!(flagged(&format!("value {token} end")), [token]);
    }

    #[test]
    fn base64_padding_is_part_of_the_span() {
        let token = "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ==";
        assert_eq!(flagged(&format!("v {token} e")), [token]);
    }

    #[test]
    fn a_secret_that_contains_a_slash_is_flagged_as_one_token() {
        let token = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        assert_eq!(flagged(&format!("v {token} e")), [token]);
        let token = "Zq9xT4mLw2Rb7NkVd3HcYp8GfJs5AeU1oIyX6tQ0";
        assert_eq!(flagged(&format!("v {token} e")), [token]);
    }

    #[test]
    fn ordinary_identifiers_are_not_flagged() {
        for text in [
            "ServiceAccountTokenVolumeProjectionFeatureGate",
            "V1BuildSchedulerPaymentDiskProjection",
            "default/memory-mailer-33cb17196-4z7td",
            "event-provider-5f093a860-fhxhb-sidecar",
            "cache/stream-node/b0a04fe3c9598520/blobs",
            "account-archive-8378/network_notifier/e52867262ebc",
            "my-application-backend-7f9c8d6b5-abcde-extra-suffix",
            "systemd-journald-audit.socket",
            "kubernetes.io~secret/default-token-abcde",
            "/var/lib/kubelet/pods/0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9/volumes",
            "docker-0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9",
            "sha256:0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9",
            "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9",
            "v0.0.0-20240101123456-abcdef123456abcdef",
            "20240101123456789012345678901234567890",
            "some_very_long_function_name_with_digits_123",
        ] {
            assert!(flagged(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn digests_and_public_keys_are_not_flagged() {
        assert_eq!(flagged("sha512-q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ+q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ==").len(), 0);
        assert_eq!(
            flagged(
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJq8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ"
            )
            .len(),
            0
        );
    }

    #[test]
    fn a_fingerprint_after_its_label_is_not_a_secret() {
        let fingerprint = "5CYHRjYjXogG1tDBCCJjmfZqFBrL7EkHuZ9m1J1nXlQ";
        assert_eq!(flagged(&format!("ssh2: ED25519 SHA256:{fingerprint}")).len(), 0);
        assert_eq!(flagged(&format!("md5:{fingerprint}")).len(), 0);
        assert_eq!(flagged(&format!("token:{fingerprint}")), [fingerprint]);
    }

    #[test]
    fn identifier_structure_is_measured_by_word_and_hex_coverage() {
        assert!(super::identifier_like(b"memory-mailer-33cb17196-4z7td"));
        assert!(super::identifier_like(b"HTTPServerConnectionHandler"));
        assert!(!super::identifier_like(b"q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU"));
        assert_eq!(super::word_characters(b"HTTPServer"), 6);
        assert_eq!(super::word_characters(b"HTTP"), 0);
        assert_eq!(super::word_characters(b"XUtnFEMI"), 0);
        assert_eq!(super::word_characters(b"q8Zr2VtN5wK"), 0);
    }

    #[test]
    fn a_token_needs_both_letter_cases_and_a_digit_or_symbol() {
        assert_eq!(flagged("q8zr2vtn5wkx9pml3cyb7hdf1sgja6eu4nb0zxq").len(), 0);
        assert_eq!(flagged("Q8ZR2VTN5WKX9PML3CYB7HDF1SGJA6EU4NB0ZXQ").len(), 0);
        assert_eq!(flagged("qZrVtNwKxPmLcYbHdFsGjAeUnBzXqWrTyUiOpAsD").len(), 0);
        assert_eq!(flagged("/tmp/go-build272161616/b001/exe/operator").len(), 0);
    }

    #[test]
    fn short_tokens_and_low_variety_are_not_flagged() {
        assert_eq!(flagged("q8Zr2VtN5wKx9PmL3cYb7HdF1s").len(), 0);
        assert_eq!(flagged(&"aB3dE6".repeat(10)).len(), 0);
    }

    #[test]
    fn a_secret_with_many_slashes_is_still_flagged_as_a_whole() {
        let token = "a1B2c3/D4e5F6/g7H8i9/J0k1L2/m3N4o5P6q7R8";
        assert_eq!(flagged(&format!("v {token} e")), [token]);
    }

    #[test]
    fn a_secret_that_starts_with_a_slash_is_flagged() {
        let token = "/ymEfAzqHAZwD+yq9x/Hu62npUuMJfmNCfLNrLUA";
        assert_eq!(flagged(&format!("v {token} e")), [token]);
    }

    #[test]
    fn a_url_path_with_a_short_identifier_is_not_flagged() {
        assert_eq!(
            flagged("https://example.com/watcher/archive/EFyB3nwVNZj?x=61&y=14#frag").len(),
            0
        );
    }

    #[test]
    fn a_path_is_checked_segment_by_segment() {
        let secret = "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU";
        let text = format!("/api/v1/users/{secret}/profile");
        assert_eq!(flagged(&text), [secret]);
    }

    #[test]
    fn long_inputs_stay_linear() {
        let started = std::time::Instant::now();
        assert_eq!(flagged(&"a".repeat(1 << 20)).len(), 0);
        assert_eq!(flagged(&"a/".repeat(1 << 19)).len(), 0);
        assert_eq!(flagged(&"aB3-".repeat(1 << 18)).len(), 0);
        assert!(started.elapsed().as_secs() < 5);
    }
}
