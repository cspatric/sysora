#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::time::{Duration, Instant};

use sysora_redact::{
    GROWTH_FACTOR, GROWTH_SLACK, LineRedactor, MAX_INPUT_BYTES, PrivacySettings, Redactor,
};

const ONE_MIB: usize = 1 << 20;
const LIMIT: Duration = Duration::from_secs(20);

fn everything_on() -> Redactor {
    Redactor::new(&PrivacySettings {
        mask_ip_addresses: true,
        mask_emails: true,
        ..PrivacySettings::default()
    })
    .unwrap()
}

fn cases() -> Vec<(&'static str, String)> {
    let sized = |unit: &str| unit.repeat(ONE_MIB / unit.len());
    vec![
        ("dashes", "-".repeat(ONE_MIB)),
        ("begin markers", sized("-----BEGIN PRIVATE KEY-----")),
        ("begin and end", sized("-----BEGIN PRIVATE KEY-----\nA\n-----END PRIVATE KEY-----\n")),
        ("equals", "=".repeat(ONE_MIB)),
        ("assignments", sized("a=a ")),
        ("password keys", sized("password=")),
        ("quoted keys", sized("\"password\": \"")),
        ("escaped quotes", sized("\\\"password\\\":\\\"")),
        ("colons", ":".repeat(ONE_MIB)),
        ("url schemes", sized("a://")),
        ("userinfo", sized("a://u:p@")),
        ("at signs", "@".repeat(ONE_MIB)),
        ("emails", sized("a@b.co ")),
        ("long local part", format!("{}@example.com", "a".repeat(ONE_MIB))),
        ("long domain", format!("a@{}", "b.".repeat(ONE_MIB / 2))),
        ("digits", "1".repeat(ONE_MIB)),
        ("dotted digits", sized("1.2.3.4.")),
        ("addresses", sized("10.0.0.1 ")),
        ("ipv6 groups", sized("a:")),
        ("hex", "a".repeat(ONE_MIB)),
        ("base64", sized("aB3/")),
        ("slashes", "/".repeat(ONE_MIB)),
        ("slash segments", sized("aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ/")),
        ("jwt headers", sized("eyJhbGciOiJIUzI1NiJ9.")),
        (
            "one long jwt",
            format!("eyJ{}.{}.{}", "a".repeat(300_000), "b".repeat(300_000), "c".repeat(300_000)),
        ),
        ("bearers", sized("Bearer ")),
        ("basics", sized("Basic ")),
        ("masks", sized("[REDACTED:")),
        ("prefix rules", sized("ghp_")),
        ("prefix then body", sized("AKIAAAAAAAAAAAAAAAAA ")),
        ("slack urls", sized("hooks.slack.com/services/")),
        ("multibyte", "é€𝄞".repeat(ONE_MIB / 9)),
        ("nul bytes", "\0".repeat(ONE_MIB)),
        ("newlines", "\n".repeat(ONE_MIB)),
        ("tabs and spaces", " \t".repeat(ONE_MIB / 2)),
        ("flag values", sized("--password ")),
        ("cookie lines", sized("Cookie: a=b\n")),
        ("authorization", sized("authorization: ")),
        ("brackets", sized("[[[[]]]]")),
        ("backslashes", "\\".repeat(ONE_MIB)),
        ("mixed delimiters", sized("=:\"'\\@/-_.+ ")),
    ]
}

#[test]
fn pathological_inputs_finish_quickly_and_stay_bounded() {
    let redactor = everything_on();
    for (name, text) in cases() {
        let started = Instant::now();
        let redacted = redactor.redact(&text);
        let elapsed = started.elapsed();
        println!("{name}: {elapsed:?}");
        assert!(elapsed < LIMIT, "{name} took {elapsed:?}");
        assert!(
            redacted.text.len() <= text.len() * GROWTH_FACTOR + GROWTH_SLACK,
            "{name} grew from {} to {}",
            text.len(),
            redacted.text.len()
        );
        let scanned = redactor.scan(&text);
        assert_eq!(scanned.total(), redacted.report.total(), "{name}");
    }
}

#[test]
fn pathological_inputs_are_idempotent() {
    let redactor = everything_on().with_max_input(64 << 20);
    for (name, text) in cases() {
        let once = redactor.redact(&text).text.into_owned();
        let twice = redactor.redact(&once).text.into_owned();
        assert_eq!(once, twice, "{name}");
    }
}

#[test]
fn work_grows_linearly_with_the_input() {
    let redactor = everything_on();
    for unit in
        ["aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ/", "password=a ", "a://u:p@h/ ", "Bearer abc123DEF456 "]
    {
        let small = unit.repeat(ONE_MIB / 8 / unit.len());
        let large = unit.repeat(ONE_MIB / unit.len());
        let started = Instant::now();
        let _ = redactor.redact(&small);
        let small_time = started.elapsed().max(Duration::from_millis(1));
        let started = Instant::now();
        let _ = redactor.redact(&large);
        let large_time = started.elapsed();
        assert!(
            large_time < small_time * 64 + Duration::from_millis(500),
            "{unit}: {small_time:?} for the small input and {large_time:?} for one eight times larger"
        );
    }
}

#[test]
fn input_beyond_the_limit_is_truncated_and_marked() {
    let redactor = Redactor::default();
    let text = format!("{} tail password=hunter2", "word ".repeat(MAX_INPUT_BYTES / 4));
    let redacted = redactor.redact(&text);
    assert!(redacted.text.len() <= MAX_INPUT_BYTES + 64);
    assert!(redacted.text.contains("[TRUNCATED:"));
    assert!(!redacted.text.contains("hunter2"));
    assert!(redacted.report.truncated_bytes > 0);
}

#[test]
fn a_secret_straddling_the_limit_is_not_leaked_in_part() {
    let secret = "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ";
    for offset in 0..secret.len() {
        let redactor = Redactor::default().with_max_input(100);
        let text = format!(
            "{}{secret}",
            "w ".repeat((100 - offset) / 2) + &" ".repeat((100 - offset) % 2)
        );
        let redacted = redactor.redact(&text);
        for window in 8..=secret.len() {
            assert!(
                !redacted.text.contains(&secret[..window]),
                "offset {offset}, window {window}: {}",
                redacted.text
            );
        }
    }
}

#[test]
fn a_very_long_stream_of_lines_keeps_constant_state() {
    let redactor = Redactor::default();
    let mut lines = LineRedactor::new(&redactor);
    let started = Instant::now();
    for index in 0..200_000 {
        let line = format!("line {index} password=hunter{index}");
        let redacted = lines.redact_line(&line);
        assert!(!redacted.text.contains("hunter"));
    }
    assert!(started.elapsed() < LIMIT);
    assert!(!lines.in_private_key());
}

#[test]
fn an_endless_unterminated_key_never_masks_more_than_the_block_limit() {
    let redactor = Redactor::default();
    let mut lines = LineRedactor::new(&redactor);
    lines.redact_line("-----BEGIN PRIVATE KEY-----");
    let mut masked_bytes = 0;
    for _ in 0..100_000 {
        let line = "A".repeat(64);
        if lines.redact_line(&line).text.starts_with("[REDACTED:private_key]") {
            masked_bytes += line.len();
        }
    }
    assert!(masked_bytes <= 16 * 1024 + 64, "{masked_bytes}");
    assert!(!lines.in_private_key());
}
