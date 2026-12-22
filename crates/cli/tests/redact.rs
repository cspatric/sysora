#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn redact(arguments: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .arg("redact")
        .args(arguments)
        .env_remove("SYSORA_CONFIG")
        .env("HOME", "/nonexistent")
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn the_binary_masks_standard_input_and_reports_on_standard_error() {
    let output = redact(&[], "start\nAuthorization: Bearer abcdEFGH12345678xyz\nend\n");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(text(&output.stdout), "start\nAuthorization: [REDACTED:bearer]\nend\n");
    assert_eq!(text(&output.stderr), "sysora redact: 3 lines, 1 changed, masked bearer 1\n");
}

#[test]
fn check_exits_one_when_a_secret_is_found_and_zero_otherwise() {
    let dirty = redact(&["--check", "--quiet"], "api_key = \"0123456789abcdef0123\"\n");
    assert_eq!(dirty.status.code(), Some(1));
    assert_eq!(text(&dirty.stdout), "");
    let clean = redact(&["--check", "--quiet"], "all fine\n");
    assert_eq!(clean.status.code(), Some(0));
}

#[test]
fn an_empty_input_is_not_an_error() {
    let output = redact(&[], "");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(text(&output.stdout), "");
    assert_eq!(text(&output.stderr), "sysora redact: 0 lines, 0 changed\n");
}

#[test]
fn a_secret_never_appears_in_the_report() {
    let output = redact(&["--format", "json"], "password=Tr0ub4dor3xyz\n");
    assert!(!text(&output.stderr).contains("Tr0ub4dor3xyz"));
    assert!(!text(&output.stdout).contains("Tr0ub4dor3xyz"));
}

#[test]
fn bad_options_are_usage_errors_or_clear_failures() {
    assert_eq!(redact(&["--top", "3"], "").status.code(), Some(2));
    assert_eq!(redact(&["--sample-window", "5s"], "").status.code(), Some(2));
    let bad = redact(&["--entropy-threshold", "1.0"], "");
    assert_eq!(bad.status.code(), Some(1));
    assert!(text(&bad.stderr).contains("privacy.entropy_threshold"), "{}", text(&bad.stderr));
}
