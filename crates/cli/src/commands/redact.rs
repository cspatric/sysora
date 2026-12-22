use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::time::Instant;

use serde::Serialize;
use sysora_agent::Config;
use sysora_redact::{
    Decision, FingerprintBook, Fingerprinter, LineRedactor, Redactor, SamplingBoard,
    SamplingSettings,
};

use crate::args::{Format, RedactArgs};
use crate::{CliError, Outcome};

const MAX_LINE_BYTES: usize = 1 << 20;
const MAX_TEMPLATES: usize = 1024;
const SOURCE: &str = "stdin";

#[derive(Debug, Default, Serialize)]
struct Summary {
    lines: u64,
    lines_changed: u64,
    lines_dropped: u64,
    masked: BTreeMap<&'static str, u64>,
    truncated_bytes: u64,
}

struct Line {
    terminated: bool,
    dropped: usize,
}

fn next_line(input: &mut dyn BufRead, buffer: &mut Vec<u8>) -> io::Result<Option<Line>> {
    buffer.clear();
    let mut dropped = 0;
    let mut seen = false;
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            break;
        }
        seen = true;
        let newline = available.iter().position(|byte| *byte == b'\n');
        let content = newline.unwrap_or(available.len());
        let keep = content.min(MAX_LINE_BYTES.saturating_sub(buffer.len()));
        buffer.extend_from_slice(&available[..keep]);
        dropped += content - keep;
        input.consume(newline.map_or(content, |index| index + 1));
        if newline.is_some() {
            return Ok(Some(Line { terminated: true, dropped }));
        }
    }
    Ok(seen.then_some(Line { terminated: false, dropped }))
}

fn settings(config: &Config, args: &RedactArgs) -> sysora_redact::PrivacySettings {
    let mut settings = config.privacy.clone();
    settings.mask_ip_addresses |= args.ips;
    settings.mask_emails |= args.emails;
    settings.redact_secrets = true;
    if args.no_entropy {
        settings.high_entropy = false;
    }
    if let Some(threshold) = args.entropy_threshold {
        settings.entropy_threshold = threshold;
    }
    if let Some(length) = args.entropy_min_length {
        settings.entropy_min_length = length;
    }
    settings.extra_secret_keys.extend(args.secret_keys.iter().cloned());
    settings
}

fn board(args: &RedactArgs) -> Result<Option<SamplingBoard>, CliError> {
    let Some(budget) = args.sample_budget else {
        return Ok(None);
    };
    let settings = SamplingSettings {
        enabled: true,
        window: args.sample_window,
        budget_per_window: budget,
        ..SamplingSettings::default()
    };
    Ok(Some(SamplingBoard::new(settings)?))
}

pub(crate) fn execute(
    config: &Config,
    args: &RedactArgs,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let redactor = Redactor::new(&settings(config, args))?;
    let mut board = board(args)?;
    let mut lines = LineRedactor::new(&redactor);
    let fingerprinter = Fingerprinter::new(redactor.clone());
    let mut book = FingerprintBook::new(MAX_TEMPLATES);
    let mut summary = Summary::default();
    let mut buffer = Vec::new();
    while let Some(line) = next_line(input, &mut buffer)? {
        summary.lines += 1;
        let text = String::from_utf8_lossy(&buffer);
        let redacted = lines.redact_line(&text);
        let mut changed = !redacted.report.is_clean();
        for (kind, count) in redacted.report.iter() {
            *summary.masked.entry(kind.name()).or_insert(0) += count;
        }
        let mut output = redacted.text.into_owned();
        if line.dropped > 0 {
            let _ = write!(output, "[TRUNCATED:{} bytes]", line.dropped);
            summary.truncated_bytes += u64::try_from(line.dropped).unwrap_or(u64::MAX);
            changed = true;
        }
        summary.truncated_bytes += redacted.report.truncated_bytes;
        summary.lines_changed += u64::from(changed);
        if let Some(board) = &mut board
            && board.offer(SOURCE, Instant::now()) == Decision::Drop
        {
            summary.lines_dropped += 1;
            continue;
        }
        if args.check {
            continue;
        }
        if args.fingerprint {
            book.observe(&fingerprinter.fingerprint(&output));
        } else {
            out.write_all(output.as_bytes())?;
            if line.terminated {
                out.write_all(b"\n")?;
            }
        }
    }
    if args.fingerprint && !args.check {
        write_templates(out, &book, args)?;
    }
    if !args.quiet {
        write_report(err, &summary, args.format)?;
    }
    Ok(Outcome::from_success(!(args.check && summary.lines_changed > 0)))
}

fn write_templates(
    out: &mut dyn Write,
    book: &FingerprintBook,
    args: &RedactArgs,
) -> Result<(), CliError> {
    let top = usize::try_from(args.top).unwrap_or(usize::MAX);
    let summary = book.summary(top);
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &summary)?;
            writeln!(out)?;
        }
        Format::Text => {
            writeln!(
                out,
                "{} lines, {} templates, {} lines beyond the template limit",
                summary.lines, summary.templates, summary.overflow_lines
            )?;
            for entry in &summary.top {
                writeln!(out, "{:>8}  {}  {}", entry.count, entry.hash, entry.template)?;
            }
        }
    }
    Ok(())
}

fn write_report(err: &mut dyn Write, summary: &Summary, format: Format) -> Result<(), CliError> {
    match format {
        Format::Json => {
            serde_json::to_writer(&mut *err, summary)?;
            writeln!(err)?;
        }
        Format::Text => {
            let masks: Vec<String> =
                summary.masked.iter().map(|(kind, count)| format!("{kind} {count}")).collect();
            let mut text = format!(
                "sysora redact: {} lines, {} changed",
                summary.lines, summary.lines_changed
            );
            if !masks.is_empty() {
                let _ = write!(text, ", masked {}", masks.join(", "));
            }
            if summary.lines_dropped > 0 {
                let _ = write!(text, ", {} dropped by sampling", summary.lines_dropped);
            }
            if summary.truncated_bytes > 0 {
                let _ = write!(text, ", {} bytes truncated", summary.truncated_bytes);
            }
            writeln!(err, "{text}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use sysora_agent::Config;

    use super::execute;
    use crate::Outcome;
    use crate::args::{Cli, Command};
    use clap::Parser;

    fn args(extra: &[&str]) -> crate::RedactArgs {
        let arguments = ["sysora", "redact"].iter().chain(extra).copied();
        match Cli::try_parse_from(arguments).unwrap().command {
            Command::Redact(args) => args,
            _ => unreachable!(),
        }
    }

    fn run(extra: &[&str], input: &[u8]) -> (Outcome, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let outcome = execute(
            &Config::default(),
            &args(extra),
            &mut Cursor::new(input.to_vec()),
            &mut out,
            &mut err,
        )
        .unwrap();
        (outcome, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn secrets_are_masked_and_the_report_goes_to_stderr() {
        let (outcome, out, err) =
            run(&[], b"ok line\nconnect postgres://app:Tr0ub4dor3xyz@db.example.com/main\nlast");
        assert_eq!(outcome, Outcome::Success);
        assert_eq!(
            out,
            "ok line\nconnect postgres://app:[REDACTED:url_credentials]@db.example.com/main\nlast"
        );
        assert_eq!(err, "sysora redact: 3 lines, 1 changed, masked url_credentials 1\n");
    }

    #[test]
    fn clean_input_passes_through_byte_for_byte() {
        let (_, out, err) = run(&[], b"a\n\nb\r\nc\n");
        assert_eq!(out, "a\n\nb\r\nc\n");
        assert_eq!(err, "sysora redact: 4 lines, 0 changed\n");
    }

    #[test]
    fn a_private_key_is_masked_across_lines() {
        let input = b"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSj\n-----END PRIVATE KEY-----\nafter\n";
        let (_, out, err) = run(&["--quiet"], input);
        assert!(!out.contains("MIIEv"), "{out}");
        assert!(out.ends_with("after\n"));
        assert_eq!(err, "");
    }

    #[test]
    fn check_prints_no_text_and_fails_when_something_would_be_masked() {
        let (outcome, out, err) = run(&["--check"], b"token=abcdef123456\n");
        assert_eq!(outcome, Outcome::Failure);
        assert_eq!(out, "");
        assert!(err.contains("masked secret_field 1"), "{err}");
        let (outcome, _, _) = run(&["--check"], b"nothing here\n");
        assert_eq!(outcome, Outcome::Success);
    }

    #[test]
    fn addresses_and_mail_are_masked_only_on_request() {
        let input = b"from 192.0.2.10 by ops@example.com\n";
        assert_eq!(run(&[], input).1.as_bytes(), input);
        let (_, out, _) = run(&["--ips", "--emails"], input);
        assert_eq!(out, "from [REDACTED:ip_address] by [REDACTED:email]\n");
    }

    #[test]
    fn extra_keys_and_the_entropy_switch_are_honoured() {
        let (_, out, _) = run(&["--secret-key", "x-internal-key"], b"x-internal-key=plainvalue1\n");
        assert_eq!(out, "x-internal-key=[REDACTED:secret_field]\n");
        let random = b"cache id q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0\n";
        assert!(run(&[], random).1.contains("[REDACTED:high_entropy]"));
        assert_eq!(run(&["--no-entropy"], random).1.as_bytes(), random);
    }

    #[test]
    fn json_reports_are_one_object() {
        let (_, _, err) = run(&["--format", "json"], b"password=hunter2hunter2\n");
        let value: serde_json::Value = serde_json::from_str(err.trim()).unwrap();
        assert_eq!(value["lines"], 1);
        assert_eq!(value["lines_changed"], 1);
        assert_eq!(value["masked"]["secret_field"], 1);
    }

    #[test]
    fn a_line_longer_than_the_limit_is_cut_and_says_so() {
        let mut input = vec![b'a'; (1 << 20) + 500];
        input.push(b'\n');
        input.extend_from_slice(b"next\n");
        let (_, out, err) = run(&[], &input);
        let first = out.lines().next().unwrap();
        assert!(first.ends_with("[TRUNCATED:500 bytes]"), "{}", &first[first.len() - 30..]);
        assert!(out.ends_with("next\n"));
        assert!(err.contains("500 bytes truncated"), "{err}");
    }

    #[test]
    fn invalid_utf8_is_replaced_not_fatal() {
        let (_, out, _) = run(&[], b"bad \xff\xfe bytes\n");
        assert_eq!(out, "bad \u{fffd}\u{fffd} bytes\n");
    }

    #[test]
    fn fingerprint_lists_templates_by_frequency() {
        let input =
            b"worker 1 failed for 192.0.2.1\nworker 2 failed for 192.0.2.2\ndisk full on /var\n";
        let (_, out, _) = run(&["--fingerprint", "--top", "5"], input);
        let mut lines = out.lines();
        assert_eq!(
            lines.next().unwrap(),
            "3 lines, 2 templates, 0 lines beyond the template limit"
        );
        assert!(lines.next().unwrap().ends_with("worker <n> failed for <ip>"));
        assert!(lines.next().unwrap().ends_with("disk full on /var"));
        let (_, json, _) = run(&["--fingerprint", "--format", "json"], input);
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["templates"], 2);
        assert_eq!(value["top"][0]["count"], 2);
    }

    #[test]
    fn sampling_keeps_the_budget_and_counts_the_drops() {
        let input = "line\n".repeat(20);
        let (_, out, err) = run(&["--sample-budget", "5"], input.as_bytes());
        assert_eq!(out.lines().count(), 5);
        assert!(err.contains("15 dropped by sampling"), "{err}");
    }

    #[test]
    fn a_secret_in_a_dropped_line_still_keeps_a_private_key_block_masked() {
        let mut input = String::from("-----BEGIN PRIVATE KEY-----\n");
        for _ in 0..10 {
            input.push_str("MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSj\n");
        }
        input.push_str("-----END PRIVATE KEY-----\n");
        let (_, out, _) = run(&["--sample-budget", "2"], input.as_bytes());
        assert!(!out.contains("MIIEv"), "{out}");
    }

    #[test]
    fn bad_settings_are_reported_before_any_input_is_read() {
        let mut config = Config::default();
        config.privacy.entropy_min_length = 4;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let error = execute(&config, &args(&[]), &mut Cursor::new(Vec::new()), &mut out, &mut err);
        assert!(error.is_err());
        let low = execute(
            &Config::default(),
            &args(&["--entropy-threshold", "1.0"]),
            &mut Cursor::new(Vec::new()),
            &mut out,
            &mut err,
        );
        assert!(low.is_err());
    }
}
