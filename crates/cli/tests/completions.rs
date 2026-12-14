#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use support::{Fixture, sysora, text};

const COMPLETE: &str = r#"source "$1"; shift
COMP_WORDS=("$@")
COMP_CWORD=$(( $# - 1 ))
COMP_LINE="$*"
COMP_POINT=${#COMP_LINE}
_sysora "${COMP_WORDS[0]}" "${COMP_WORDS[COMP_CWORD]}" "${COMP_WORDS[COMP_CWORD-1]}"
printf '%s\n' "${COMPREPLY[@]}""#;

fn bash() -> Option<&'static str> {
    ["/bin/bash", "/usr/bin/bash"].into_iter().find(|path| Path::new(path).exists())
}

fn completions_of(bash: &str, script: &Path, words: &[&str]) -> Vec<String> {
    let output = Command::new(bash)
        .args(["--norc", "--noprofile", "-c", COMPLETE, "_"])
        .arg(script)
        .args(words)
        .env_clear()
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let mut replies: Vec<String> =
        text(&output.stdout).lines().filter(|line| !line.is_empty()).map(str::to_owned).collect();
    replies.sort();
    replies
}

#[test]
fn the_bash_script_registers_a_function_for_the_binary() {
    let output = sysora(&["completions", "bash"]);

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let script = text(&output.stdout);
    assert!(script.starts_with("_sysora() {"), "{}", script.lines().next().unwrap_or_default());
    assert!(script.contains("complete -F _sysora"), "no registration in the script");
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
}

#[test]
fn every_supported_shell_prints_a_script() {
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        let output = sysora(&["completions", shell]);
        assert_eq!(output.status.code(), Some(0), "{shell}: {}", text(&output.stderr));
        assert!(text(&output.stdout).contains("sysora"), "{shell} never names the binary");
    }
}

#[test]
fn a_shell_that_does_not_exist_is_a_usage_error_that_names_the_choices() {
    let output = sysora(&["completions", "nushell"]);

    assert_eq!(output.status.code(), Some(2));
    let message = text(&output.stderr);
    assert!(message.contains("invalid value 'nushell'"), "{message}");
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        assert!(message.contains(shell), "{shell} is not offered in\n{message}");
    }
    assert_eq!(text(&output.stdout), "");
}

#[test]
fn a_missing_shell_is_a_usage_error() {
    let output = sysora(&["completions"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("<SHELL>"), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "");
}

#[test]
fn a_real_bash_completes_commands_subcommands_and_values_from_the_script() {
    let Some(bash) = bash() else {
        return;
    };
    let fixture = Fixture::new();
    let script = fixture.root().join("sysora.bash");
    fs::write(&script, sysora(&["completions", "bash"]).stdout).unwrap();

    let cases: [(&[&str], &[&str]); 6] = [
        (&["sysora", "ag"], &["agent"]),
        (&["sysora", "agent", "s"], &["start", "stop"]),
        (&["sysora", "models", "i"], &["install"]),
        (&["sysora", "config", "c"], &["check"]),
        (&["sysora", "status", "--format", ""], &["json", "text"]),
        (&["sysora", "init", "--sink", ""], &["both", "file", "stdout"]),
    ];
    for (words, expected) in cases {
        assert_eq!(completions_of(bash, &script, words), expected, "after {words:?}");
    }
}

#[test]
fn a_closed_pipe_ends_quietly_and_never_panics() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(["completions", "bash"])
        .env_remove("SYSORA_CONFIG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());

    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(!text(&output.stderr).contains("panicked"), "{}", text(&output.stderr));
}
