#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::fs;
use std::path::Path;

use support::{Fixture, sysora_with, text};
use sysora_models::sha256_hex;

fn write_pack(dir: &Path, weights: &[u8]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("nano-memory.safetensors"), weights).unwrap();
    let digest = sha256_hex(weights);
    fs::write(
        dir.join("manifest.toml"),
        format!(
            r#"schema = 1
name = "test-pack"
version = "0.0.1"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "{digest}"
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
"#
        ),
    )
    .unwrap();
}

fn config_with_models_in(fixture: &Fixture, dir: &Path) -> std::path::PathBuf {
    fixture
        .config_with_models(&format!("[models]\nenabled = true\ndir = \"{}\"", dir.display()), "")
}

#[test]
fn a_pack_is_installed_where_the_configuration_says_and_then_verifies() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config_with_models_in(&fixture, &installed);
    let source = fixture.root().join("source");
    write_pack(&source, b"weights of a model");

    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let printed = text(&output.stdout);
    let first = format!("Installed test-pack 0.0.1 (1 model) in {}\n", installed.display());
    assert!(printed.starts_with(&first), "{printed}");
    assert!(printed.contains("nano-memory"), "{printed}");

    let verified = sysora_with(&config, &["models", "verify"]);
    assert_eq!(verified.status.code(), Some(0), "{}", text(&verified.stderr));
    assert_eq!(text(&verified.stdout), "ok       nano-memory\n");
}

#[test]
fn installing_again_needs_force_and_keeps_the_old_pack() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config_with_models_in(&fixture, &installed);
    let source = fixture.root().join("source");
    write_pack(&source, b"weights of a model");
    let source = source.to_str().unwrap();
    let first = sysora_with(&config, &["models", "install", source]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stderr));

    let refused = sysora_with(&config, &["models", "install", source]);
    assert_eq!(refused.status.code(), Some(1));
    let message = text(&refused.stderr);
    assert!(message.starts_with("error: "), "{message}");
    assert!(message.contains("already holds files") && message.contains("--force"), "{message}");

    let forced = sysora_with(&config, &["models", "install", "--force", source]);
    assert_eq!(forced.status.code(), Some(0), "{}", text(&forced.stderr));
    let printed = text(&forced.stdout);
    let backup = printed
        .lines()
        .find_map(|line| line.strip_prefix("Kept the previous pack as "))
        .unwrap_or_else(|| panic!("no backup line in\n{printed}"));
    assert!(backup.contains(".bak-"), "{backup}");
    assert!(Path::new(backup).join("manifest.toml").is_file());
}

#[test]
fn a_tampered_pack_is_refused_and_nothing_is_installed() {
    let fixture = Fixture::new();
    let installed = fixture.root().join("installed");
    let config = config_with_models_in(&fixture, &installed);
    let source = fixture.root().join("source");
    write_pack(&source, b"weights of a model");
    fs::write(source.join("nano-memory.safetensors"), b"weights that were changed").unwrap();

    let output = sysora_with(&config, &["models", "install", source.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let message = text(&output.stderr);
    assert!(message.contains("does not verify, so nothing was installed"), "{message}");
    assert!(message.contains("the digest does not match"), "{message}");
    assert!(!installed.exists());
}

#[test]
fn a_missing_directory_argument_is_a_usage_error() {
    let fixture = Fixture::new();
    let config = fixture.config("");
    let output = sysora_with(&config, &["models", "install"]);
    assert_eq!(output.status.code(), Some(2));
}
