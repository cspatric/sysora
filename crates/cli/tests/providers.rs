#![cfg(feature = "intelligence")]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::thread;

#[cfg(test)]
mod harness {
    use super::*;
    pub const LITERAL: &str = "sk-literal-never-print-1234567890";
    pub const ENV_KEY: &str = "sk-from-the-environment-0987654321";

    pub fn sysora(home: &Path, providers: &Path, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sysora"))
            .arg("--providers")
            .arg(providers)
            .args(arguments)
            .env_remove("SYSORA_CONFIG")
            .env_remove("SYSORA_PROVIDERS")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", home)
            .env("SYSORA_TEST_KEY", ENV_KEY)
            .output()
            .unwrap()
    }

    pub fn text(output: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    pub fn serve(answer: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let body = if request.starts_with("POST") {
                    answer.to_owned()
                } else {
                    r#"{"data":[{"id":"test-model"}]}"#.to_owned()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    pub const ANSWER: &str = r#"{"choices":[{"message":{"role":"assistant","content":"pong"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#;

    pub fn add_local(home: &Path, providers: &Path, endpoint: &str) -> Output {
        sysora(
            home,
            providers,
            &[
                "config",
                "provider",
                "add",
                "local-openai",
                "--kind",
                "openai",
                "--class",
                "local",
                "--model",
                "test-model",
                "--endpoint",
                endpoint,
                "--api-key",
                "env:SYSORA_TEST_KEY",
                "--context-window",
                "8192",
            ],
        )
    }
}

use harness::*;

#[test]
fn a_provider_is_added_listed_shown_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    let added = add_local(dir.path(), &providers, "http://127.0.0.1:9/v1");
    assert_eq!(added.status.code(), Some(0), "{}", text(&added));
    let file = fs::read_to_string(&providers).unwrap();
    assert!(file.contains("api_key = \"env:SYSORA_TEST_KEY\""), "{file}");
    assert!(!file.contains(ENV_KEY));

    let listed = sysora(dir.path(), &providers, &["config", "provider", "list"]);
    assert!(text(&listed).contains("local-openai"), "{}", text(&listed));
    let json = sysora(dir.path(), &providers, &["config", "provider", "list", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["local-openai"]["class"], "local");

    let shown = sysora(dir.path(), &providers, &["config", "provider", "show", "local-openai"]);
    assert_eq!(shown.status.code(), Some(0), "{}", text(&shown));
    assert!(text(&shown).contains("env:SYSORA_TEST_KEY"));
    assert!(!text(&shown).contains(ENV_KEY));

    let removed = sysora(dir.path(), &providers, &["config", "provider", "remove", "local-openai"]);
    assert_eq!(removed.status.code(), Some(0), "{}", text(&removed));
    let empty = sysora(dir.path(), &providers, &["config", "provider", "list"]);
    assert!(text(&empty).contains("No provider is configured"));
}

#[test]
fn a_dry_run_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    let output = sysora(
        dir.path(),
        &providers,
        &[
            "config",
            "provider",
            "add",
            "p",
            "--kind",
            "ollama",
            "--class",
            "local",
            "--model",
            "llama",
            "--dry-run",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert!(!providers.exists());
}

#[test]
fn a_literal_key_on_the_command_line_is_refused_and_never_echoed() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    let output = sysora(
        dir.path(),
        &providers,
        &[
            "config",
            "provider",
            "add",
            "p",
            "--kind",
            "anthropic",
            "--class",
            "external",
            "--model",
            "m",
            "--context-window",
            "1000",
            "--api-key",
            LITERAL,
        ],
    );
    assert_ne!(output.status.code(), Some(0));
    let printed = text(&output);
    assert!(!printed.contains(LITERAL), "{printed}");
    assert!(printed.contains("env:"), "{printed}");
    assert!(!providers.exists());
}

#[test]
fn a_literal_key_in_the_file_is_refused_naming_the_key_and_never_echoed() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    fs::write(
        &providers,
        format!(
            "[providers.p]\nkind = \"anthropic\"\nclass = \"external\"\nmodel = \"m\"\napi_key = \"{LITERAL}\"\n"
        ),
    )
    .unwrap();
    for arguments in
        [&["config", "provider", "list"][..], &["config", "check"][..], &["provider", "test"][..]]
    {
        let output = sysora(dir.path(), &providers, arguments);
        assert_ne!(output.status.code(), Some(0), "{arguments:?}");
        let printed = text(&output);
        assert!(printed.contains("api_key"), "{printed}");
        assert!(printed.contains("env:"), "{printed}");
        assert!(!printed.contains(LITERAL), "{printed}");
    }
}

#[test]
fn an_agent_role_binds_to_a_provider_with_a_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    assert_eq!(add_local(dir.path(), &providers, "http://127.0.0.1:9/v1").status.code(), Some(0));
    let set = sysora(
        dir.path(),
        &providers,
        &[
            "config",
            "agent",
            "set",
            "diagnosis",
            "--provider",
            "local-openai",
            "--max-output-tokens",
            "256",
        ],
    );
    assert_eq!(set.status.code(), Some(0), "{}", text(&set));
    let shown = sysora(dir.path(), &providers, &["config", "agent", "show"]);
    assert!(text(&shown).contains("diagnosis: local-openai"), "{}", text(&shown));
    assert!(text(&shown).contains("max output tokens: 256"));

    let unknown = sysora(
        dir.path(),
        &providers,
        &["config", "agent", "set", "diagnosis", "--provider", "missing"],
    );
    assert_ne!(unknown.status.code(), Some(0));
    let busy = sysora(dir.path(), &providers, &["config", "provider", "remove", "local-openai"]);
    assert_ne!(busy.status.code(), Some(0), "a provider a role uses cannot be removed");
}

#[test]
fn testing_a_provider_reports_health_the_gate_and_the_request_without_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    let endpoint = serve(ANSWER);
    assert_eq!(add_local(dir.path(), &providers, &endpoint).status.code(), Some(0));
    let output = sysora(dir.path(), &providers, &["provider", "test", "local-openai"]);
    let printed = text(&output);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(printed.contains("health        ok"), "{printed}");
    assert!(printed.contains("model available"), "{printed}");
    assert!(printed.contains("request       ok"), "{printed}");
    assert!(printed.contains("blocked"), "{printed}");
    assert!(!printed.contains(ENV_KEY));

    let skipped = sysora(dir.path(), &providers, &["provider", "test", "--no-request"]);
    assert!(!text(&skipped).contains("request       "), "{}", text(&skipped));
}

#[test]
fn testing_an_unreachable_provider_fails_with_a_clear_state() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    assert_eq!(add_local(dir.path(), &providers, "http://127.0.0.1:9/v1").status.code(), Some(0));
    let output = sysora(dir.path(), &providers, &["provider", "test", "local-openai"]);
    assert_ne!(output.status.code(), Some(0));
    assert!(text(&output).contains("failed"), "{}", text(&output));
    assert!(!text(&output).contains(ENV_KEY));
}

#[test]
fn the_check_accepts_a_valid_providers_file() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    assert_eq!(add_local(dir.path(), &providers, "http://127.0.0.1:9/v1").status.code(), Some(0));
    let output = sysora(dir.path(), &providers, &["config", "check"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
    assert!(text(&output).contains("providers"), "{}", text(&output));
}

#[test]
fn a_missing_credential_is_reported_once_and_without_a_value() {
    let dir = tempfile::tempdir().unwrap();
    let providers = dir.path().join("providers.toml");
    let added = sysora(
        dir.path(),
        &providers,
        &[
            "config",
            "provider",
            "add",
            "cloud",
            "--kind",
            "anthropic",
            "--class",
            "external",
            "--model",
            "m",
            "--context-window",
            "1000",
            "--api-key",
            "env:SYSORA_TEST_MISSING",
        ],
    );
    assert_eq!(added.status.code(), Some(0), "{}", text(&added));
    let output = sysora(dir.path(), &providers, &["provider", "test", "cloud", "--no-request"]);
    assert_ne!(output.status.code(), Some(0));
    let printed = text(&output);
    assert!(printed.contains("SYSORA_TEST_MISSING is not set"), "{printed}");
    assert!(!printed.contains("credential: credential:"), "{printed}");
}
