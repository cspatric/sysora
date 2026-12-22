use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Redactor;
use crate::kind::MASK_PREFIX;
use crate::spans::floor_boundary;

pub const FINGERPRINT_VERSION: u32 = 1;

pub const DEFAULT_MAX_LINE_BYTES: usize = 4096;

pub const DEFAULT_MAX_TEMPLATE_BYTES: usize = 256;

pub const DEFAULT_MAX_TEMPLATES: usize = 1024;

const HASH_BYTES: usize = 8;
const OPAQUE_MIN: usize = 20;
const HEX_MIN: usize = 8;
const MASK_MAX: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FingerprintSettings {
    pub max_line_bytes: usize,
    pub max_template_bytes: usize,
}

impl Default for FingerprintSettings {
    fn default() -> Self {
        Self {
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            max_template_bytes: DEFAULT_MAX_TEMPLATE_BYTES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub hash: String,
    pub template: String,
}

#[derive(Clone, Debug)]
pub struct Fingerprinter {
    redactor: Redactor,
    settings: FingerprintSettings,
}

fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || !bytes[index - 1].is_ascii_alphanumeric()
}

fn boundary_after(bytes: &[u8], index: usize) -> bool {
    bytes.get(index).is_none_or(|byte| !byte.is_ascii_alphanumeric())
}

fn is_uuid(bytes: &[u8], at: usize) -> bool {
    let Some(candidate) = bytes.get(at..at + 36) else {
        return false;
    };
    candidate.iter().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) { *byte == b'-' } else { byte.is_ascii_hexdigit() }
    }) && boundary_before(bytes, at)
        && boundary_after(bytes, at + 36)
}

fn digits(bytes: &[u8], at: usize, count: usize) -> bool {
    bytes.get(at..at + count).is_some_and(|slice| slice.iter().all(u8::is_ascii_digit))
}

fn timestamp_length(bytes: &[u8], at: usize) -> Option<usize> {
    if !(digits(bytes, at, 4)
        && bytes.get(at + 4) == Some(&b'-')
        && digits(bytes, at + 5, 2)
        && bytes.get(at + 7) == Some(&b'-')
        && digits(bytes, at + 8, 2)
        && matches!(bytes.get(at + 10), Some(b'T' | b' '))
        && digits(bytes, at + 11, 2)
        && bytes.get(at + 13) == Some(&b':')
        && digits(bytes, at + 14, 2)
        && bytes.get(at + 16) == Some(&b':')
        && digits(bytes, at + 17, 2))
    {
        return None;
    }
    let mut end = at + 19;
    if bytes.get(end) == Some(&b'.') {
        let fraction = bytes
            .get(end + 1..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if fraction > 0 {
            end += 1 + fraction;
        }
    }
    match bytes.get(end) {
        Some(b'Z') => end += 1,
        Some(b'+' | b'-') if digits(bytes, end + 1, 2) => {
            end += 3;
            if bytes.get(end) == Some(&b':') && digits(bytes, end + 1, 2) {
                end += 3;
            } else if digits(bytes, end, 2) {
                end += 2;
            }
        }
        _ => {}
    }
    Some(end - at)
}

fn address_length(bytes: &[u8], at: usize) -> Option<usize> {
    let length = bytes
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take(15)
        .take_while(|byte| byte.is_ascii_digit() || **byte == b'.')
        .count();
    let candidate = std::str::from_utf8(bytes.get(at..at + length)?).ok()?;
    (boundary_after(bytes, at + length) && Ipv4Addr::from_str(candidate).is_ok()).then_some(length)
}

fn alphanumeric_run(bytes: &[u8], at: usize) -> usize {
    bytes
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric())
        .count()
}

fn classes(run: &[u8]) -> usize {
    usize::from(run.iter().any(u8::is_ascii_lowercase))
        + usize::from(run.iter().any(u8::is_ascii_uppercase))
        + usize::from(run.iter().any(u8::is_ascii_digit))
}

fn templatize(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut pending_space = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            pending_space = !out.is_empty();
            index += 1;
            continue;
        }
        if pending_space {
            out.push(b' ');
            pending_space = false;
        }
        if byte == b'['
            && bytes.get(index..).is_some_and(|rest| rest.starts_with(MASK_PREFIX.as_bytes()))
        {
            let close = bytes
                .get(index..index + MASK_MAX)
                .and_then(|window| window.iter().position(|b| *b == b']'));
            if let Some(offset) = close {
                out.extend_from_slice(&bytes[index..=index + offset]);
                index += offset + 1;
                continue;
            }
        }
        if byte.is_ascii_digit() && boundary_before(bytes, index) {
            if let Some(length) = timestamp_length(bytes, index) {
                out.extend_from_slice(b"<ts>");
                index += length;
                continue;
            }
            if let Some(length) = address_length(bytes, index) {
                out.extend_from_slice(b"<ip>");
                index += length;
                continue;
            }
        }
        if byte.is_ascii_hexdigit() && boundary_before(bytes, index) && is_uuid(bytes, index) {
            out.extend_from_slice(b"<uuid>");
            index += 36;
            continue;
        }
        if byte.is_ascii_alphanumeric() {
            let length = alphanumeric_run(bytes, index);
            let run = &bytes[index..index + length];
            let all_hex = run.iter().all(u8::is_ascii_hexdigit);
            if boundary_before(bytes, index)
                && all_hex
                && length >= HEX_MIN
                && run.iter().any(u8::is_ascii_digit)
            {
                out.extend_from_slice(b"<hex>");
                index += length;
                continue;
            }
            if boundary_before(bytes, index)
                && length >= OPAQUE_MIN
                && classes(run) >= 2
                && run.iter().any(u8::is_ascii_digit)
            {
                out.extend_from_slice(b"<tok>");
                index += length;
                continue;
            }
            if byte.is_ascii_digit() {
                let count = run.iter().take_while(|b| b.is_ascii_digit()).count();
                out.extend_from_slice(b"<n>");
                index += count;
                continue;
            }
            out.extend_from_slice(run);
            index += length;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn digest(template: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"sysora-fingerprint-v");
    hasher.update(FINGERPRINT_VERSION.to_be_bytes());
    hasher.update([0]);
    hasher.update(template.as_bytes());
    let hash = hasher.finalize();
    hash.iter().take(HASH_BYTES).fold(String::with_capacity(HASH_BYTES * 2), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

impl Fingerprinter {
    pub fn new(redactor: Redactor) -> Self {
        Self { redactor, settings: FingerprintSettings::default() }
    }

    #[must_use]
    pub fn with_settings(mut self, settings: FingerprintSettings) -> Self {
        self.settings = settings;
        self
    }

    pub fn fingerprint(&self, line: &str) -> Fingerprint {
        let head =
            line.get(..floor_boundary(line, self.settings.max_line_bytes)).unwrap_or_default();
        let redacted = self.redactor.redact(head);
        let mut template = templatize(&redacted.text);
        let cut = floor_boundary(&template, self.settings.max_template_bytes);
        template.truncate(cut);
        Fingerprint { hash: digest(&template), template }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    New,
    Known,
    Overflow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateCount {
    pub hash: String,
    pub template: String,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintSummary {
    pub version: u32,
    pub lines: u64,
    pub templates: usize,
    pub overflow_lines: u64,
    pub top: Vec<TemplateCount>,
}

#[derive(Clone, Debug)]
pub struct FingerprintBook {
    max_templates: usize,
    entries: HashMap<String, TemplateCount>,
    lines: u64,
    overflow_lines: u64,
}

impl FingerprintBook {
    pub fn new(max_templates: usize) -> Self {
        Self { max_templates, entries: HashMap::new(), lines: 0, overflow_lines: 0 }
    }

    pub fn observe(&mut self, fingerprint: &Fingerprint) -> Observation {
        self.lines = self.lines.saturating_add(1);
        if let Some(entry) = self.entries.get_mut(&fingerprint.hash) {
            entry.count = entry.count.saturating_add(1);
            return Observation::Known;
        }
        if self.entries.len() >= self.max_templates {
            self.overflow_lines = self.overflow_lines.saturating_add(1);
            return Observation::Overflow;
        }
        self.entries.insert(
            fingerprint.hash.clone(),
            TemplateCount {
                hash: fingerprint.hash.clone(),
                template: fingerprint.template.clone(),
                count: 1,
            },
        );
        Observation::New
    }

    pub fn templates(&self) -> usize {
        self.entries.len()
    }

    pub fn lines(&self) -> u64 {
        self.lines
    }

    pub fn overflow_lines(&self) -> u64 {
        self.overflow_lines
    }

    pub fn summary(&self, top: usize) -> FingerprintSummary {
        let mut all: Vec<&TemplateCount> = self.entries.values().collect();
        all.sort_unstable_by(|left, right| {
            right.count.cmp(&left.count).then_with(|| left.hash.cmp(&right.hash))
        });
        FingerprintSummary {
            version: FINGERPRINT_VERSION,
            lines: self.lines,
            templates: self.entries.len(),
            overflow_lines: self.overflow_lines,
            top: all.into_iter().take(top).cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Fingerprint, FingerprintBook, FingerprintSettings, Fingerprinter, Observation, templatize,
    };
    use crate::Redactor;

    fn fingerprint(line: &str) -> Fingerprint {
        Fingerprinter::new(Redactor::default()).fingerprint(line)
    }

    #[test]
    fn variable_parts_become_placeholders() {
        let template = templatize(
            "2026-12-18T10:00:00.123Z worker 42 handled 7 requests from 192.0.2.10 in 12.5ms id 0a1b2c3d4e5f6071 req 0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9",
        );
        assert_eq!(
            template,
            "<ts> worker <n> handled <n> requests from <ip> in <n>.<n>ms id <hex> req <uuid>"
        );
    }

    #[test]
    fn long_opaque_tokens_and_whitespace_are_normalized() {
        assert_eq!(templatize("  token   abcDEF1234567890abcdefXYZ   done\n"), "token <tok> done");
    }

    #[test]
    fn plain_words_and_paths_are_kept() {
        assert_eq!(
            templatize("failed to open /var/lib/app/state.db: permission denied"),
            "failed to open /var/lib/app/state.db: permission denied"
        );
    }

    #[test]
    fn lines_that_differ_only_in_variable_parts_share_a_fingerprint() {
        let first =
            fingerprint("connection from 192.0.2.1 closed after 15 seconds (id 0a1b2c3d4e5f)");
        let second = fingerprint(
            "connection from 198.51.100.77 closed after 3 seconds (id ffeeddccbbaa0099)",
        );
        assert_eq!(first, second);
        assert_eq!(first.hash.len(), 16);
        assert!(first.hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn different_messages_have_different_fingerprints() {
        assert_ne!(fingerprint("disk full on /var").hash, fingerprint("disk full on /srv").hash);
        assert_ne!(fingerprint("connection closed").hash, fingerprint("connection opened").hash);
    }

    #[test]
    fn the_hash_is_stable_across_runs() {
        assert_eq!(fingerprint("disk full on /var").hash, "75e3a7c992ec80c5");
    }

    #[test]
    fn a_secret_never_reaches_the_template() {
        let result = fingerprint(
            "login failed password=hunter2 token=ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5",
        );
        assert!(!result.template.contains("hunter2"));
        assert!(!result.template.contains("ghp_"));
        assert!(result.template.contains("[REDACTED:secret_field]"));
        let other = fingerprint(
            "login failed password=other99 token=ghp_zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz9999",
        );
        assert_eq!(result, other);
    }

    #[test]
    fn the_template_is_bounded() {
        let long = "word ".repeat(1000);
        let result = Fingerprinter::new(Redactor::default())
            .with_settings(FingerprintSettings { max_line_bytes: 10_000, max_template_bytes: 64 })
            .fingerprint(&long);
        assert!(result.template.len() <= 64);
        let multibyte = "é".repeat(200);
        let result = Fingerprinter::new(Redactor::default())
            .with_settings(FingerprintSettings { max_line_bytes: 50, max_template_bytes: 31 })
            .fingerprint(&multibyte);
        assert!(result.template.len() <= 31);
    }

    #[test]
    fn the_book_counts_known_templates_and_the_overflow() {
        let mut book = FingerprintBook::new(2);
        let a = fingerprint("alpha started");
        let b = fingerprint("beta started");
        let c = fingerprint("gamma started");
        assert_eq!(book.observe(&a), Observation::New);
        assert_eq!(book.observe(&a), Observation::Known);
        assert_eq!(book.observe(&b), Observation::New);
        assert_eq!(book.observe(&c), Observation::Overflow);
        assert_eq!(book.observe(&c), Observation::Overflow);
        assert_eq!(book.observe(&b), Observation::Known);
        assert_eq!(book.templates(), 2);
        assert_eq!(book.lines(), 6);
        assert_eq!(book.overflow_lines(), 2);
    }

    #[test]
    fn the_summary_orders_by_count_then_hash() {
        let mut book = FingerprintBook::new(10);
        for line in ["a x", "b x", "b x", "c x", "c x"] {
            book.observe(&fingerprint(line));
        }
        let summary = book.summary(2);
        assert_eq!(summary.templates, 3);
        assert_eq!(summary.lines, 5);
        assert_eq!(summary.top.len(), 2);
        assert_eq!(summary.top[0].count, 2);
        assert!(summary.top[0].hash < summary.top[1].hash);
        assert_eq!(summary.version, super::FINGERPRINT_VERSION);
    }

    #[test]
    fn the_book_never_grows_past_its_bound() {
        let mut book = FingerprintBook::new(50);
        for index in 0..10_000 {
            book.observe(&fingerprint(&format!(
                "event kind{} happened",
                "x".repeat(index % 300) + &index.to_string()[..1]
            )));
            assert!(book.templates() <= 50);
        }
        assert_eq!(book.templates(), 50);
        assert_eq!(book.lines(), 10_000);
    }

    #[test]
    fn templatizing_is_linear_on_adversarial_input() {
        let started = std::time::Instant::now();
        let _ = templatize(&"1.1.1.".repeat(100_000));
        let _ = templatize(&"[REDACTED:".repeat(100_000));
        let _ = templatize(&"a".repeat(1 << 20));
        let _ = templatize(&"0a1b2c3d-".repeat(100_000));
        assert!(started.elapsed().as_secs() < 5);
    }
}
