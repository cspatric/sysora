#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use support::{key, keyring, names, options, other_key, pack, small_pack, write_dir};
use sysora_registry::{Limits, Origin, PullError, PullOptions, pull_directory};
use sysora_trust::{Keyring, PackSignature};

fn stage_dir(root: &std::path::Path) -> std::path::PathBuf {
    let staging = root.join("staging");
    fs::create_dir_all(&staging).unwrap();
    staging
}

#[test]
fn a_signed_pack_from_a_trusted_key_is_pulled() {
    let temp = tempfile::tempdir().unwrap();
    write_dir(&small_pack(Some(&key())), &temp.path().join("src"));
    let staging = stage_dir(temp.path());
    let pulled =
        pull_directory(&temp.path().join("src"), &options(keyring(&key())), &staging).unwrap();
    assert!(matches!(pulled.signature, PackSignature::Valid(_)));
    assert_eq!(pulled.origin, Origin::Local);
    assert_eq!(pulled.files.len(), 3);
    assert_eq!(names(&staging), ["m0.safetensors", "manifest.toml", "manifest.toml.sig"]);
}

#[test]
fn a_signature_by_an_untrusted_key_is_refused_even_with_a_digest() {
    let temp = tempfile::tempdir().unwrap();
    let signed = small_pack(Some(&other_key()));
    write_dir(&signed, &temp.path().join("src"));
    let mut settings = options(keyring(&key()));
    settings.allow_unsigned = Some(sysora_models::sha256_hex(&signed.manifest));
    let error =
        pull_directory(&temp.path().join("src"), &settings, &stage_dir(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Signature(_)), "{error}");
}

#[test]
fn a_tampered_manifest_fails_the_signature() {
    let temp = tempfile::tempdir().unwrap();
    let mut tampered = small_pack(Some(&key()));
    tampered.manifest.extend_from_slice(b"\n# edited\n");
    write_dir(&tampered, &temp.path().join("src"));
    let error = pull_directory(
        &temp.path().join("src"),
        &options(keyring(&key())),
        &stage_dir(temp.path()),
    )
    .unwrap_err();
    assert!(matches!(error, PullError::Signature(_)), "{error}");
}

#[test]
fn an_unsigned_pack_needs_the_manifest_digest() {
    let temp = tempfile::tempdir().unwrap();
    let unsigned = small_pack(None);
    write_dir(&unsigned, &temp.path().join("src"));
    let source = temp.path().join("src");
    let error =
        pull_directory(&source, &options(Keyring::new(Vec::new())), &stage_dir(temp.path()))
            .unwrap_err();
    assert!(matches!(error, PullError::Unsigned), "{error}");

    let mut wrong = options(Keyring::new(Vec::new()));
    wrong.allow_unsigned = Some("0".repeat(64));
    let staging = temp.path().join("second");
    fs::create_dir_all(&staging).unwrap();
    let error = pull_directory(&source, &wrong, &staging).unwrap_err();
    assert!(matches!(error, PullError::ManifestDigest { .. }), "{error}");

    let mut right = options(Keyring::new(Vec::new()));
    right.allow_unsigned = Some(sysora_models::sha256_hex(&unsigned.manifest).to_uppercase());
    let staging = temp.path().join("third");
    fs::create_dir_all(&staging).unwrap();
    let pulled = pull_directory(&source, &right, &staging).unwrap();
    assert_eq!(pulled.signature, PackSignature::Unsigned);
}

#[test]
fn a_signed_pack_without_a_trusted_key_says_so() {
    let temp = tempfile::tempdir().unwrap();
    write_dir(&small_pack(Some(&key())), &temp.path().join("src"));
    let error = pull_directory(
        &temp.path().join("src"),
        &options(Keyring::new(Vec::new())),
        &stage_dir(temp.path()),
    )
    .unwrap_err();
    assert!(matches!(error, PullError::Signature(_)), "{error}");
}

#[test]
fn a_changed_weight_file_fails_the_hash_check() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    write_dir(&small_pack(Some(&key())), &source);
    fs::write(source.join("m0.safetensors"), b"weights of another model").unwrap();
    let error =
        pull_directory(&source, &options(keyring(&key())), &stage_dir(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Hashes(_)), "{error}");
}

#[test]
fn the_budget_is_checked_before_any_weight_file_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    write_dir(&pack(Some(&key()), &[vec![1; 600], vec![2; 600]]), &source);
    let mut settings = options(keyring(&key()));
    settings.limits = Limits::for_budget(1000);
    let staging = stage_dir(temp.path());
    let error = pull_directory(&source, &settings, &staging).unwrap_err();
    assert!(matches!(error, PullError::Budget { total: 1200, limit: 1000 }), "{error}");
    assert_eq!(names(&staging), ["manifest.toml", "manifest.toml.sig"]);
}

#[test]
fn one_file_over_the_per_file_limit_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    write_dir(&pack(Some(&key()), &[vec![1; 600]]), &source);
    let mut settings = options(keyring(&key()));
    settings.limits = Limits { max_file_bytes: 500, max_total_bytes: 5000, max_files: 8 };
    let error = pull_directory(&source, &settings, &stage_dir(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::TooLarge { limit: 500, .. }), "{error}");
}

#[test]
fn more_files_than_allowed_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    write_dir(&pack(Some(&key()), &[vec![1; 4], vec![2; 4], vec![3; 4]]), &source);
    let mut settings = options(keyring(&key()));
    settings.limits = Limits { max_file_bytes: 100_000, max_total_bytes: 100_000, max_files: 2 };
    let error = pull_directory(&source, &settings, &stage_dir(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::Manifest(_)), "{error}");
}

#[test]
fn a_manifest_that_names_a_path_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    let mut evil = small_pack(Some(&key()));
    evil.manifest = String::from_utf8(evil.manifest)
        .unwrap()
        .replace("m0.safetensors", "../m0.safetensors")
        .into_bytes();
    evil.signature = Some(key().sign(&evil.manifest));
    write_dir(&evil, &source);
    let error =
        pull_directory(&source, &options(keyring(&key())), &stage_dir(temp.path())).unwrap_err();
    assert!(matches!(error, PullError::FileName(_)), "{error}");
    assert_eq!(names(temp.path()), ["src", "staging"]);
}

#[test]
fn a_missing_manifest_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("src");
    fs::create_dir_all(&source).unwrap();
    let error = pull_directory(
        &source,
        &PullOptions::new(Limits::for_budget(1 << 20), Keyring::new(Vec::new())),
        &stage_dir(temp.path()),
    )
    .unwrap_err();
    assert!(matches!(error, PullError::NotFound { .. }), "{error}");
}
