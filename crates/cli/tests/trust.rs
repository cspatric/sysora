#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::fs;
use std::path::Path;

use support::{Fixture, sysora_with, text};
use sysora_models::sha256_hex;
use sysora_trust::SigningKey;

fn key() -> SigningKey {
    SigningKey::from_seed([5; 32])
}

fn write_pack(dir: &Path, sign_with: Option<&SigningKey>) -> Vec<u8> {
    fs::create_dir_all(dir).unwrap();
    let weights = b"weights of a model";
    fs::write(dir.join("nano-memory.safetensors"), weights).unwrap();
    let manifest = format!(
        r#"schema = 1
name = "test-pack"
version = "0.0.1"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "{}"
architecture = "mlp"
activations = ["sigmoid"]
license = "Apache-2.0"
thresholds = {{ warning = 0.7, critical = 0.9 }}

[model.input]
window = 2

[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 10.0
"#,
        sha256_hex(weights)
    );
    fs::write(dir.join("manifest.toml"), &manifest).unwrap();
    if let Some(key) = sign_with {
        fs::write(dir.join("manifest.toml.sig"), key.sign(manifest.as_bytes())).unwrap();
    }
    manifest.into_bytes()
}

fn config(
    fixture: &Fixture,
    installed: &Path,
    required: bool,
    keys: &[String],
) -> std::path::PathBuf {
    let listed: Vec<String> = keys.iter().map(|key| format!("\"{key}\"")).collect();
    let trust =
        format!("[trust]\nkeys = [{}]\nrequire_signed_models = {required}\n", listed.join(", "));
    fixture.config_with_models(
        &format!("[models]\nenabled = true\ndir = \"{}\"", installed.display()),
        &trust,
    )
}

#[test]
fn a_signed_pack_installs_and_verifies_with_the_trusted_key() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    write_pack(&source, Some(&key()));
    let config = config(&fixture, &installed, true, &[key().public().to_string()]);

    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains(&format!("signed by key {}", key().public().id())));
    assert!(installed.join("manifest.toml.sig").exists());

    let verify = sysora_with(&config, &["models", "verify"]);
    assert_eq!(verify.status.code(), Some(0));
    let out = text(&verify.stdout);
    assert!(out.contains("ok       nano-memory"), "{out}");
    assert!(out.contains(&format!("signature ok       key {}", key().public().id())), "{out}");
}

const PROJECT_KEY_ID: &str = "9d99c37a9d7e5069";

fn copy_shipped_pack(target: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/sysora-trained");
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::copy(&path, target.join(path.file_name().unwrap())).unwrap();
        }
    }
}

#[test]
fn the_pack_that_releases_ship_verifies_with_no_trust_settings_at_all() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    copy_shipped_pack(&installed);
    let models = format!("[models]\nenabled = true\ndir = \"{}\"", installed.display());
    let config = fixture.config_with_models(&models, "");
    let verify = sysora_with(&config, &["models", "verify"]);
    assert_eq!(verify.status.code(), Some(0), "{}", text(&verify.stdout));
    let out = text(&verify.stdout);
    assert!(out.contains(&format!("signature ok       key {PROJECT_KEY_ID}")), "{out}");
}

#[test]
fn the_pack_that_releases_ship_installs_when_signatures_are_required() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    copy_shipped_pack(&source);
    let config = config(&fixture, &installed, true, &[]);
    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).contains(&format!("signed by key {PROJECT_KEY_ID}")),
        "{}",
        text(&output.stdout)
    );
    assert!(installed.join("manifest.toml.sig").exists());
}

#[test]
fn a_shipped_pack_with_an_edited_manifest_is_refused_when_signatures_are_required() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    copy_shipped_pack(&source);
    let mut manifest = fs::read(source.join("manifest.toml")).unwrap();
    manifest.push(b'\n');
    fs::write(source.join("manifest.toml"), manifest).unwrap();
    let config = config(&fixture, &installed, true, &[]);
    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!installed.exists());
}

#[test]
fn a_required_signature_refuses_an_unsigned_pack_and_writes_nothing() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    write_pack(&source, None);
    let config = config(&fixture, &installed, true, &[key().public().to_string()]);

    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("no manifest.toml.sig"), "{}", text(&output.stderr));
    assert!(!installed.exists());
}

#[test]
fn a_signature_by_an_untrusted_key_or_over_other_bytes_is_refused() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let foreign = fixture.root().join("foreign");
    write_pack(&foreign, Some(&SigningKey::from_seed([6; 32])));
    let config = config(&fixture, &installed, false, &[key().public().to_string()]);
    let output = sysora_with(&config, &["models", "install", foreign.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let trusted = sysora_trust::PROJECT_KEYS.len() + 1;
    assert!(
        text(&output.stderr).contains(&format!("does not match any of the {trusted} trusted keys")),
        "{}",
        text(&output.stderr)
    );
    assert!(!installed.exists());

    let tampered = fixture.root().join("tampered");
    let manifest = write_pack(&tampered, Some(&key()));
    let mut edited = manifest;
    edited.extend_from_slice(b"\n");
    fs::write(tampered.join("manifest.toml"), edited).unwrap();
    let output = sysora_with(&config, &["models", "install", tampered.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!installed.exists());
}

#[test]
fn verify_fails_for_an_installed_pack_whose_manifest_was_edited_after_signing() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    write_pack(&installed, Some(&key()));
    let config = config(&fixture, &installed, false, &[key().public().to_string()]);
    assert_eq!(sysora_with(&config, &["models", "verify"]).status.code(), Some(0));
    let mut manifest = fs::read(installed.join("manifest.toml")).unwrap();
    manifest.push(b'\n');
    fs::write(installed.join("manifest.toml"), manifest).unwrap();
    let verify = sysora_with(&config, &["models", "verify"]);
    assert_eq!(verify.status.code(), Some(1));
    assert!(text(&verify.stdout).contains("signature rejected"), "{}", text(&verify.stdout));
}

#[test]
fn an_unsigned_pack_verifies_exactly_as_before_when_nothing_is_required() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    write_pack(&installed, None);
    let config = config(&fixture, &installed, false, &[]);
    let verify = sysora_with(&config, &["models", "verify"]);
    assert_eq!(verify.status.code(), Some(0));
    assert_eq!(text(&verify.stdout), "ok       nano-memory\n");
}

fn leftovers(fixture: &Fixture) -> Vec<String> {
    fs::read_dir(fixture.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".pulling-") || name.contains(".installing-"))
        .collect()
}

#[test]
fn a_pull_from_a_directory_trusts_the_key_given_on_the_command_line() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    write_pack(&source, Some(&key()));
    let config = config(&fixture, &installed, true, &[]);
    let refused = sysora_with(&config, &["models", "pull", source.to_str().unwrap()]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(!installed.exists());

    let trusted = key().public().to_string();
    let args = ["models", "pull", source.to_str().unwrap(), "--trusted-key", trusted.as_str()];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let out = text(&output.stdout);
    assert!(out.contains(&format!("signature        valid, key {}", key().public().id())), "{out}");
    assert!(out.contains("from local"), "{out}");
    assert!(installed.join("manifest.toml.sig").exists());
    assert_eq!(leftovers(&fixture).len(), 0);
}

#[test]
fn an_unsigned_pull_needs_the_digest_and_nothing_is_left_behind() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    let manifest = write_pack(&source, None);
    let config = config(&fixture, &installed, false, &[]);
    let path = source.to_str().unwrap();

    let output = sysora_with(&config, &["models", "pull", path]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--allow-unsigned"), "{}", text(&output.stderr));
    assert!(!installed.exists());
    assert_eq!(leftovers(&fixture).len(), 0);

    let wrong = "0".repeat(64);
    let args = ["models", "pull", path, "--allow-unsigned", "--manifest-sha256", wrong.as_str()];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("not the"), "{}", text(&output.stderr));
    assert!(!installed.exists());

    let digest = sha256_hex(&manifest);
    let args = ["models", "pull", path, "--allow-unsigned", "--manifest-sha256", digest.as_str()];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("accepted by the digest"), "{}", text(&output.stdout));
    assert!(installed.join("manifest.toml").exists());
    assert!(!installed.join("manifest.toml.sig").exists());
}

#[test]
fn a_required_signature_cannot_be_waived_on_the_command_line() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let source = fixture.root().join("source");
    let manifest = write_pack(&source, None);
    let config = config(&fixture, &installed, true, &[key().public().to_string()]);
    let digest = sha256_hex(&manifest);
    let args = [
        "models",
        "pull",
        source.to_str().unwrap(),
        "--allow-unsigned",
        "--manifest-sha256",
        digest.as_str(),
    ];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("require_signed_models"), "{}", text(&output.stderr));
    assert!(!installed.exists());
}

#[test]
fn a_remote_source_needs_a_pinned_revision() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config(&fixture, &installed, false, &[]);
    let output = sysora_with(&config, &["models", "pull", "hf:example/pack"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--revision"), "{}", text(&output.stderr));
    for revision in ["main", "latest", "HEAD", "refs/heads/x"] {
        let args = ["models", "pull", "https://models.example.com/p", "--revision", revision];
        let output = sysora_with(&config, &args);
        assert_eq!(output.status.code(), Some(1), "{revision}");
        assert!(text(&output.stderr).contains("pinned revision"), "{}", text(&output.stderr));
    }
    assert!(!installed.exists());
}

#[cfg(not(feature = "registry-http"))]
#[test]
fn a_build_without_the_network_feature_says_so() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config(&fixture, &installed, false, &[]);
    let args = ["models", "pull", "https://models.example.com/p", "--revision", "1.0.0"];
    let output = sysora_with(&config, &args);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("no network support"), "{}", text(&output.stderr));
}

#[test]
fn the_digest_flags_go_together_and_must_be_hexadecimal() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config(&fixture, &installed, false, &[]);
    let source = fixture.root().join("source");
    write_pack(&source, None);
    let path = source.to_str().unwrap();
    for args in [
        vec!["models", "pull", path, "--allow-unsigned"],
        vec!["models", "pull", path, "--manifest-sha256", "abc"],
        vec!["models", "pull", path, "--allow-unsigned", "--manifest-sha256", "xyz"],
        vec!["models", "pull", path, "--offline"],
    ] {
        let output = sysora_with(&config, &args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}
