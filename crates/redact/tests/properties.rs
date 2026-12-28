#![allow(clippy::unwrap_used, clippy::cast_precision_loss)]

mod support;

use support::secrets::{GAPS, KINDS, generate};
use support::{Rng, ordinary};
use sysora_redact::{
    GROWTH_FACTOR, GROWTH_SLACK, Kind, LineRedactor, MASK_PREFIX, PrivacySettings, Redactor,
};

const SOUP: &[&str] = &[
    "=",
    ":",
    "@",
    "\"",
    "'",
    "\\",
    "-",
    "_",
    "/",
    ".",
    "+",
    " ",
    "\t",
    "\n",
    "[",
    "]",
    "{",
    "}",
    "(",
    ")",
    "<",
    ">",
    ",",
    ";",
    "&",
    "%",
    "$",
    "#",
    "*",
    "é",
    "€",
    "𝄞",
    "0",
    "1",
    "9",
    "a",
    "b",
    "z",
    "A",
    "B",
    "Z",
    "password",
    "token",
    "secret",
    "Bearer ",
    "Basic ",
    "eyJ",
    "AKIA",
    "ghp_",
    "sk-",
    "://",
    "-----BEGIN PRIVATE KEY-----",
    "-----END PRIVATE KEY-----",
    "[REDACTED:",
    "api_key",
    "Authorization",
    "--password ",
    "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ",
    "192.0.2.1",
    "a@b.com",
    "::1",
    "2001:db8::1",
];

fn soup(rng: &mut Rng, pieces: usize) -> String {
    (0..pieces).map(|_| *rng.pick(SOUP)).collect()
}

fn redactors() -> Vec<Redactor> {
    vec![
        Redactor::default(),
        Redactor::new(&PrivacySettings {
            mask_ip_addresses: true,
            mask_emails: true,
            ..PrivacySettings::default()
        })
        .unwrap(),
        Redactor::new(&PrivacySettings { high_entropy: false, ..PrivacySettings::default() })
            .unwrap(),
        Redactor::new(&PrivacySettings {
            redact_secrets: false,
            mask_emails: true,
            ..PrivacySettings::default()
        })
        .unwrap(),
    ]
}

#[test]
fn random_text_never_panics_and_redaction_is_idempotent_and_deterministic() {
    let mut rng = Rng::new(1);
    for redactor in redactors() {
        for _ in 0..40_000 {
            let pieces = rng.range(1, 40);
            let text = soup(&mut rng, pieces);
            let once = redactor.redact(&text);
            let again = redactor.redact(&text);
            assert_eq!(once, again, "not deterministic for {text:?}");
            let twice = redactor.redact(&once.text);
            assert_eq!(twice.text, once.text, "not idempotent for {text:?}");
            assert!(once.text.len() <= text.len() * GROWTH_FACTOR + GROWTH_SLACK, "{text:?}");
        }
    }
}

#[test]
fn the_report_counts_at_least_the_masks_in_the_output() {
    let mut rng = Rng::new(2);
    let redactor = Redactor::default();
    for _ in 0..3000 {
        let pieces = rng.range(1, 30);
        let text = soup(&mut rng, pieces).replace("[REDACTED:", "");
        let redacted = redactor.redact(&text);
        let masks = redacted.text.matches(MASK_PREFIX).count() as u64;
        assert!(masks <= redacted.report.total(), "{text:?} -> {:?}", redacted.text);
        assert_eq!(masks == 0, redacted.report.total() == 0, "{text:?} -> {:?}", redacted.text);
        assert_eq!(redactor.scan(&text), redacted.report);
    }
}

#[test]
fn text_without_a_report_entry_comes_back_unchanged() {
    let mut rng = Rng::new(3);
    let redactor = Redactor::default();
    for _ in 0..3000 {
        let pieces = rng.range(1, 30);
        let text = soup(&mut rng, pieces);
        let redacted = redactor.redact(&text);
        if redacted.report.is_clean() {
            assert_eq!(redacted.text, text);
        }
    }
}

#[test]
fn generated_secrets_never_survive_in_any_company() {
    let mut rng = Rng::new(4);
    let redactor = Redactor::default();
    for kind in KINDS {
        for _ in 0..200 {
            let sample = generate(&mut rng, kind);
            let before = soup(&mut rng, 3);
            let after = soup(&mut rng, 3);
            let text = format!("{before}\n{}\n{after}", sample.text);
            let output = redactor.redact(&text).text.into_owned();
            let kept =
                sample.secrets.iter().filter(|secret| output.contains(secret.as_str())).count();
            assert!(kept * 100 <= sample.secrets.len() * 2 + 2, "{kind}: {text:?}");
        }
    }
}

#[test]
fn ordinary_lines_are_unchanged_even_when_joined_into_one_text() {
    let redactor = Redactor::default();
    let lines = ordinary::generate(21, 300);
    let changed = lines.iter().filter(|line| redactor.redact(line).text != line.as_str()).count();
    let joined = lines.join("\n");
    let redacted = redactor.redact(&joined);
    assert_eq!(changed, 0);
    assert_eq!(redacted.text, joined);
}

#[test]
fn line_by_line_redaction_equals_whole_text_redaction_for_single_line_secrets() {
    let mut rng = Rng::new(5);
    let redactor = Redactor::default();
    let mut lines = LineRedactor::new(&redactor);
    for kind in KINDS.iter().filter(|kind| **kind != "private_key").chain(GAPS) {
        for _ in 0..100 {
            let sample = generate(&mut rng, kind);
            let whole = redactor.redact(&sample.text).text.into_owned();
            let streamed: Vec<String> = sample
                .text
                .split('\n')
                .map(|line| lines.redact_line(line).text.into_owned())
                .collect();
            assert_eq!(streamed.join("\n"), whole, "{kind}");
        }
    }
}

#[test]
fn streamed_private_keys_never_leak_a_body_line() {
    let mut rng = Rng::new(6);
    let redactor = Redactor::default();
    for _ in 0..300 {
        let sample = generate(&mut rng, "private_key");
        let mut lines = LineRedactor::new(&redactor);
        let output: String = sample
            .text
            .split('\n')
            .map(|line| lines.redact_line(line).text.into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        for secret in &sample.secrets {
            assert!(!output.contains(secret.as_str()));
        }
        assert!(!lines.in_private_key());
    }
}

#[test]
fn random_utf8_from_random_bytes_never_panics() {
    let mut rng = Rng::new(7);
    let redactor = Redactor::new(&PrivacySettings {
        mask_ip_addresses: true,
        mask_emails: true,
        ..PrivacySettings::default()
    })
    .unwrap();
    for _ in 0..3000 {
        let length = rng.range(0, 400);
        let bytes: Vec<u8> = (0..length).map(|_| rng.next().to_le_bytes()[0]).collect();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let redacted = redactor.redact(&text);
        assert_eq!(redactor.redact(&redacted.text).text, redacted.text);
    }
}

#[test]
fn every_mask_in_the_output_names_a_known_kind() {
    let mut rng = Rng::new(8);
    let redactor = Redactor::default();
    let kinds: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
    for _ in 0..2000 {
        let pieces = rng.range(1, 30);
        let text = soup(&mut rng, pieces).replace("[REDACTED:", "");
        let output = redactor.redact(&text).text.into_owned();
        let mut rest = output.as_str();
        while let Some(position) = rest.find(MASK_PREFIX) {
            rest = &rest[position + MASK_PREFIX.len()..];
            let Some(close) = rest.find(']') else { break };
            let name = &rest[..close];
            assert!(kinds.contains(&name), "{output:?}");
        }
    }
}
