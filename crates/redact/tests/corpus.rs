#![allow(clippy::unwrap_used, clippy::print_stdout, clippy::cast_precision_loss)]

mod support;

use std::fmt::Write as _;

use support::secrets::{GAPS, KINDS, generate};
use support::{Rng, ordinary};
use sysora_redact::{PrivacySettings, Redactor};

const SAMPLES_PER_KIND: usize = 500;
const MINIMUM_RECALL_PERCENT: f64 = 99.0;
const MAXIMUM_CHANGED_PERCENT: f64 = 0.5;

fn leaked(redactor: &Redactor, kind: &str, rng: &mut Rng, samples: usize) -> usize {
    (0..samples)
        .filter(|_| {
            let sample = generate(rng, kind);
            let output = redactor.redact(&sample.text).text.into_owned();
            sample.secrets.iter().any(|secret| output.contains(secret.as_str()))
        })
        .count()
}

#[test]
fn recall_on_the_labeled_secret_corpus_meets_the_floor() {
    let redactor = Redactor::default();
    let mut rng = Rng::new(20_261_218);
    for kind in KINDS {
        let missed = leaked(&redactor, kind, &mut rng, SAMPLES_PER_KIND);
        let recall = 100.0 * (SAMPLES_PER_KIND - missed) as f64 / SAMPLES_PER_KIND as f64;
        println!("recall {kind:28} {recall:6.2}% ({missed} missed of {SAMPLES_PER_KIND})");
        assert!(recall >= MINIMUM_RECALL_PERCENT, "{kind}: recall {recall}%");
    }
}

#[test]
fn provider_formats_and_structured_secrets_are_never_missed() {
    let redactor = Redactor::default();
    let mut rng = Rng::new(31);
    for kind in [
        "aws_access_key",
        "github_token",
        "slack_token",
        "stripe_key",
        "google_api_key",
        "jwt",
        "private_key",
        "bearer",
        "url_password",
        "keyed_env",
        "keyed_json",
        "keyed_yaml",
        "keyed_query",
        "keyed_flag",
        "keyed_connection_string",
        "keyed_header",
    ] {
        assert_eq!(leaked(&redactor, kind, &mut rng, 1000), 0, "{kind}");
    }
}

#[test]
fn precision_on_ordinary_log_lines_meets_the_ceiling() {
    let redactor = Redactor::default();
    for (name, lines) in [
        ("ordinary", ordinary::generate(11, 10_000)),
        ("hard", ordinary::generate_hard(13, 10_000)),
    ] {
        let changed =
            lines.iter().filter(|line| redactor.redact(line).text != line.as_str()).count();
        let percent = 100.0 * changed as f64 / lines.len() as f64;
        println!("precision {name:10} {changed} of {} lines changed ({percent:.3}%)", lines.len());
        assert!(percent <= MAXIMUM_CHANGED_PERCENT, "{name}: {percent}% of lines changed");
    }
}

#[test]
fn the_default_settings_leave_addresses_and_emails_alone() {
    let redactor = Redactor::default();
    let lines = ordinary::generate(5, 2000);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("203.") || line.contains("128.") || line.contains(".1."))
    );
    let masked = Redactor::new(&PrivacySettings {
        mask_ip_addresses: true,
        mask_emails: true,
        ..PrivacySettings::default()
    })
    .unwrap();
    let changed_default =
        lines.iter().filter(|line| redactor.redact(line).text != line.as_str()).count();
    let changed_masked =
        lines.iter().filter(|line| masked.redact(line).text != line.as_str()).count();
    assert_eq!(changed_default, 0);
    assert!(changed_masked > 100);
}

#[test]
fn documented_gaps_are_real() {
    let redactor = Redactor::default();
    let mut rng = Rng::new(77);
    for kind in GAPS {
        let missed = leaked(&redactor, kind, &mut rng, 200);
        println!("gap {kind:20} {missed} of 200 pass through");
        assert_eq!(missed, 200, "{kind} is documented as not detected without a key name");
    }
}

#[test]
fn documented_false_positives_are_real() {
    let redactor = Redactor::default();
    for line in [
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
        "Content-Type: multipart/form-data; boundary=----WebKitFormBoundary7MA4YWxkTrZu0gW9",
        "request_id=Xk3Pq9ZtR2mWv7LbN4cYd8HfJs5AeU1oGyT6iQ0w",
    ] {
        assert_ne!(redactor.redact(line).text, line, "{line}");
    }
}

#[test]
#[ignore = "prints the numbers quoted in the documentation"]
fn measure() {
    let redactor = Redactor::default();
    let mut rng = Rng::new(7);
    for kind in KINDS.iter().chain(GAPS) {
        let total = 1000;
        let missed = leaked(&redactor, kind, &mut rng, total);
        println!(
            "{kind:28} recall {:6.2}%  ({missed} missed of {total})",
            100.0 * (total - missed) as f64 / total as f64
        );
    }
    for (name, lines) in [
        ("ordinary", ordinary::generate(11, 20_000)),
        ("hard", ordinary::generate_hard(13, 20_000)),
    ] {
        let changed =
            lines.iter().filter(|line| redactor.redact(line).text != line.as_str()).count();
        println!(
            "{name} lines changed: {changed} of {} ({:.3}%)",
            lines.len(),
            100.0 * changed as f64 / lines.len() as f64
        );
    }
    let lines = ordinary::generate(11, 200_000);
    let bytes: usize = lines.iter().map(String::len).sum();
    let started = std::time::Instant::now();
    let changed = lines.iter().filter(|line| redactor.redact(line).text != line.as_str()).count();
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "throughput: {} lines, {bytes} bytes, {changed} changed, {seconds:.3} s, {:.1} MiB/s, {:.2} us per line",
        lines.len(),
        bytes as f64 / seconds / 1_048_576.0,
        seconds * 1e6 / lines.len() as f64
    );
}

#[test]
#[ignore = "prints the measurements used to choose the entropy threshold"]
fn sweep() {
    for threshold in [3.4, 3.6, 3.8, 4.0, 4.2, 4.4] {
        let settings =
            PrivacySettings { entropy_threshold: threshold, ..PrivacySettings::default() };
        let redactor = Redactor::new(&settings).unwrap();
        let mut rng = Rng::new(7);
        let mut line = format!("threshold {threshold:.1}:");
        for kind in
            ["aws_secret_bare", "bare_base64_28_40", "bare_base64_41_64", "bare_base64url_32_64"]
        {
            let missed = leaked(&redactor, kind, &mut rng, 2000);
            let _ = write!(line, "  {kind} missed {:.2}%", 100.0 * missed as f64 / 2000.0);
        }
        let lines = ordinary::generate(11, 20_000);
        let changed =
            lines.iter().filter(|text| redactor.redact(text).text != text.as_str()).count();
        println!("{line}  ordinary changed {:.3}%", 100.0 * changed as f64 / lines.len() as f64);
    }
}
