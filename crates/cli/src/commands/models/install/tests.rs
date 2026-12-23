use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sysora_agent::{Config, ModelsConfig};
use sysora_models::{ModelPack, Verification};
use sysora_telemetry::Timestamp;

use super::{InstallError, install};
use crate::args::InstallArgs;
use crate::testing::{write_paced_pack, write_pack};
use crate::{CliError, Outcome};

fn now() -> Timestamp {
    Timestamp::from_unix_millis(1_797_267_000_000)
}

fn config(dir: &Path) -> Config {
    Config {
        models: ModelsConfig {
            enabled: true,
            dir: dir.to_path_buf(),
            memory_budget_mb: 100,
            ..ModelsConfig::default()
        },
        ..Config::default()
    }
}

fn run(config: &Config, source: &Path, force: bool) -> (Result<Outcome, CliError>, String) {
    let mut out = Vec::new();
    let args = InstallArgs { source: source.to_path_buf(), force };
    let outcome = install(config, &args, now(), &mut out);
    (outcome, String::from_utf8(out).unwrap())
}

fn source_pack(root: &Path, tamper: bool) -> PathBuf {
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    write_pack(&source, tamper);
    source
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn install_error(outcome: Result<Outcome, CliError>) -> InstallError {
    match outcome {
        Err(CliError::Install(error)) => error,
        other => panic!("expected an install error, got {other:?}"),
    }
}

#[test]
fn a_verified_pack_is_installed_into_a_directory_that_does_not_exist_yet() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("share/sysora/models");
    let (outcome, printed) = run(&config(&target), &source, false);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    let first = format!("Installed test-pack 0.0.1 (1 model) in {}\n", target.display());
    assert!(printed.starts_with(&first), "{printed}");
    assert!(printed.contains("nano-memory"), "{printed}");
    assert!(printed.contains("loaded"), "{printed}");
    assert!(printed.contains(" in use"), "{printed}");
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
    assert_eq!(names(target.parent().unwrap()), ["models"]);
    let installed = ModelPack::open(&target).unwrap();
    assert!(installed.verify().iter().all(Verification::is_verified));
}

#[test]
fn a_pack_for_another_interval_is_installed_and_the_listing_says_it_will_not_load() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir_all(&source).unwrap();
    write_paced_pack(&source, 1_000);
    let target = root.path().join("models");
    let (outcome, printed) = run(&config(&target), &source, false);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(printed.contains("rejected: it was trained on readings 1000 ms apart"), "{printed}");
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
}

#[test]
fn only_the_manifest_and_the_files_it_lists_are_copied() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    fs::write(source.join("notes.txt"), "not part of the pack").unwrap();
    fs::create_dir(source.join("extra")).unwrap();
    let target = root.path().join("models");
    run(&config(&target), &source, false).0.unwrap();
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
}

#[test]
fn the_copy_is_readable_by_every_user_whatever_the_mode_of_the_source() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    for name in ["manifest.toml", "nano-memory.safetensors"] {
        fs::set_permissions(source.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let target = root.path().join("models");
    run(&config(&target), &source, false).0.unwrap();
    assert_eq!(mode(&target), 0o755);
    assert_eq!(mode(&target.join("manifest.toml")), 0o644);
    assert_eq!(mode(&target.join("nano-memory.safetensors")), 0o644);
}

#[test]
fn a_tampered_pack_is_refused_and_nothing_is_written() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), true);
    let target = root.path().join("models");
    let (outcome, printed) = run(&config(&target), &source, false);
    match install_error(outcome) {
        InstallError::Unverified(failures) => {
            assert_eq!(failures.len(), 1);
            assert!(
                failures[0].starts_with("nano-memory: the digest does not match"),
                "{failures:?}"
            );
        }
        other => panic!("unexpected error {other}"),
    }
    assert_eq!(printed, "");
    assert!(!target.exists());
    assert_eq!(names(root.path()), ["source"]);
}

#[test]
fn a_pack_that_lists_a_file_it_does_not_have_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    fs::remove_file(source.join("nano-memory.safetensors")).unwrap();
    let target = root.path().join("models");
    let error = install_error(run(&config(&target), &source, false).0);
    assert!(matches!(error, InstallError::Unverified(_)), "{error}");
    assert!(!target.exists());
}

#[test]
fn a_missing_source_is_an_error_that_says_what_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("models");
    let (outcome, _) = run(&config(&target), &root.path().join("absent"), false);
    match outcome {
        Err(CliError::Pack(error)) => assert!(error.is_missing(), "{error}"),
        other => panic!("unexpected outcome {other:?}"),
    }
    assert!(!target.exists());
}

#[test]
fn an_empty_model_directory_is_filled_without_force() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    fs::create_dir(&target).unwrap();
    let (outcome, printed) = run(&config(&target), &source, false);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(!printed.contains("Kept the previous pack"), "{printed}");
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
}

#[test]
fn a_directory_that_holds_files_is_left_alone_unless_force_is_given() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("old.txt"), "old").unwrap();
    let (outcome, printed) = run(&config(&target), &source, false);
    let error = install_error(outcome);
    assert!(matches!(&error, InstallError::Occupied(path) if path == &target), "{error}");
    assert!(error.to_string().contains("--force"), "{error}");
    assert_eq!(printed, "");
    assert_eq!(names(&target), ["old.txt"]);
    assert_eq!(names(root.path()), ["models", "source"]);
}

#[test]
fn force_keeps_the_old_directory_as_a_backup() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("old.txt"), "old").unwrap();
    let (outcome, printed) = run(&config(&target), &source, true);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    let backup = root.path().join("models.bak-20261214-165000");
    assert!(
        printed.contains(&format!("Kept the previous pack as {}\n", backup.display())),
        "{printed}"
    );
    assert_eq!(names(&backup), ["old.txt"]);
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
    assert_eq!(names(root.path()), ["models", "models.bak-20261214-165000", "source"]);
}

#[test]
fn the_model_directory_cannot_be_installed_over_itself() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let (outcome, _) = run(&config(&source), &source, true);
    let error = install_error(outcome);
    assert!(matches!(error, InstallError::SameDirectory(_)), "{error}");
    assert_eq!(names(&source), ["manifest.toml", "nano-memory.safetensors"]);
    assert_eq!(names(root.path()), ["source"]);
}

#[test]
fn a_file_where_the_directory_should_be_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    fs::write(&target, "not a directory").unwrap();
    let error = install_error(run(&config(&target), &source, true).0);
    assert!(matches!(&error, InstallError::NotADirectory(path) if path == &target), "{error}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "not a directory");
}

#[test]
fn a_directory_that_cannot_be_written_is_named_with_a_way_out() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let locked = root.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let target = locked.join("models");
    let (outcome, _) = run(&config(&target), &source, false);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    match outcome {
        Err(CliError::Install(InstallError::NotWritable { path, source })) => {
            assert_eq!(path, locked);
            assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
            assert!(!target.exists());
            assert_eq!(names(&locked), Vec::<String>::new());
        }
        Ok(_) => assert!(rustix::process::geteuid().is_root(), "installing should have failed"),
        other => panic!("unexpected outcome {other:?}"),
    }
}

#[test]
fn the_report_says_when_the_agent_will_not_load_the_pack() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    let mut settings = config(&target);
    settings.models.enabled = false;
    let (outcome, printed) = run(&settings, &source, false);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(
        printed.contains("models.enabled is false, so the agent does not load this pack\n"),
        "{printed}"
    );
}

#[test]
fn a_model_that_will_not_load_is_still_installed_and_the_report_says_why() {
    let root = tempfile::tempdir().unwrap();
    let source = source_pack(root.path(), false);
    let target = root.path().join("models");
    let mut settings = config(&target);
    settings.models.memory_budget_mb = 0;
    let (outcome, printed) = run(&settings, &source, false);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(printed.contains("rejected"), "{printed}");
    assert_eq!(names(&target), ["manifest.toml", "nano-memory.safetensors"]);
}
