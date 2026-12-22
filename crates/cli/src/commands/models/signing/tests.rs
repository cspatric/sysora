use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use sysora_trust::{Keyring, PackSignature, SIGNATURE_FILE, SigningKey, check_pack};

use super::{SignError, from_hex, keygen, sign, to_hex};
use crate::args::{KeygenArgs, SignArgs};
use crate::{CliError, Outcome};

const MANIFEST: &[u8] = b"schema = 2\nname = \"example\"\n";

fn key_file(directory: &Path, seed: u8) -> PathBuf {
    let path = directory.join("pack.key");
    fs::write(&path, format!("{}\n", to_hex(&[seed; 32]))).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}

fn pack(directory: &Path, manifest: &[u8]) -> PathBuf {
    let path = directory.join("pack");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("manifest.toml"), manifest).unwrap();
    path
}

fn run_sign(pack: &Path, key: &Path) -> (Result<Outcome, CliError>, String) {
    let mut out = Vec::new();
    let args = SignArgs { pack: pack.to_path_buf(), key: key.to_path_buf() };
    let outcome = sign(&args, &mut out);
    (outcome, String::from_utf8(out).unwrap())
}

fn run_keygen(path: &Path) -> (Result<Outcome, CliError>, String) {
    let mut out = Vec::new();
    let outcome = keygen(&KeygenArgs { out: path.to_path_buf() }, &mut out);
    (outcome, String::from_utf8(out).unwrap())
}

fn ring(seed: u8) -> Keyring {
    Keyring::new(vec![SigningKey::from_seed([seed; 32]).public()])
}

fn sign_error(result: Result<Outcome, CliError>) -> SignError {
    match result {
        Err(CliError::Sign(error)) => error,
        other => panic!("expected a signing error, got {other:?}"),
    }
}

#[test]
fn hex_round_trips_and_rejects_a_wrong_length_or_a_non_hex_digit() {
    let seed: [u8; 32] = std::array::from_fn(|index| u8::try_from(index * 7).unwrap());
    assert_eq!(from_hex(&to_hex(&seed)), Some(seed));
    assert_eq!(to_hex(&[0x0a, 0xff]), "0aff");
    assert_eq!(from_hex(&"a".repeat(63)), None);
    assert_eq!(from_hex(&"a".repeat(65)), None);
    assert_eq!(from_hex(&"g".repeat(64)), None);
    assert_eq!(from_hex(&"é".repeat(32)), None);
}

#[test]
fn a_new_key_is_private_names_its_public_key_and_matches_its_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("new.key");
    let (outcome, printed) = run_keygen(&path);
    assert!(matches!(outcome, Ok(Outcome::Success)));
    let metadata = fs::metadata(&path).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let text = fs::read_to_string(&path).unwrap();
    let seed = from_hex(text.trim()).unwrap();
    let public = SigningKey::from_seed(seed).public();
    assert!(printed.contains(&format!("public key  {public}")));
    assert!(printed.contains(&format!("key id      {}", public.id())));
    assert!(!printed.contains(text.trim()));
}

#[test]
fn two_new_keys_differ_and_an_existing_file_is_never_overwritten() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.key");
    let second = directory.path().join("second.key");
    run_keygen(&first).0.unwrap();
    run_keygen(&second).0.unwrap();
    let before = fs::read_to_string(&first).unwrap();
    assert_ne!(before, fs::read_to_string(&second).unwrap());
    assert!(matches!(sign_error(run_keygen(&first).0), SignError::KeyExists(_)));
    assert_eq!(fs::read_to_string(&first).unwrap(), before);
}

#[test]
fn a_symlink_at_the_key_path_is_refused_and_its_target_is_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target");
    fs::write(&target, "keep").unwrap();
    let link = directory.path().join("link.key");
    symlink(&target, &link).unwrap();
    assert!(matches!(sign_error(run_keygen(&link).0), SignError::KeyExists(_)));
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
}

#[test]
fn a_signed_pack_verifies_with_the_key_and_with_no_other() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 3);
    let pack = pack(directory.path(), MANIFEST);
    let (outcome, printed) = run_sign(&pack, &key);
    assert!(matches!(outcome, Ok(Outcome::Success)));
    let public = SigningKey::from_seed([3; 32]).public();
    assert!(printed.contains(&public.id().to_string()));
    assert_eq!(check_pack(&pack, &ring(3)), PackSignature::Valid(public.id()));
    assert!(matches!(check_pack(&pack, &ring(4)), PackSignature::Invalid(_)));
}

#[test]
fn the_signature_file_is_public_ends_with_a_newline_and_is_deterministic() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 5);
    let pack = pack(directory.path(), MANIFEST);
    run_sign(&pack, &key).0.unwrap();
    let signature = pack.join(SIGNATURE_FILE);
    let first = fs::read_to_string(&signature).unwrap();
    assert!(first.ends_with('\n'));
    assert_eq!(first.trim().len(), 128);
    assert_eq!(fs::metadata(&signature).unwrap().permissions().mode() & 0o777, 0o644);
    run_sign(&pack, &key).0.unwrap();
    assert_eq!(fs::read_to_string(&signature).unwrap(), first);
    assert!(!pack.join("manifest.toml.sig.tmp").exists());
}

#[test]
fn changing_the_manifest_after_signing_invalidates_the_signature() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 6);
    let pack = pack(directory.path(), MANIFEST);
    run_sign(&pack, &key).0.unwrap();
    fs::write(pack.join("manifest.toml"), b"schema = 2\nname = \"other\"\n").unwrap();
    assert!(matches!(check_pack(&pack, &ring(6)), PackSignature::Invalid(_)));
}

#[test]
fn a_key_that_other_users_can_read_is_refused_and_nothing_is_written() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 7);
    let pack = pack(directory.path(), MANIFEST);
    for mode in [0o640, 0o604, 0o644, 0o666] {
        fs::set_permissions(&key, fs::Permissions::from_mode(mode)).unwrap();
        assert!(matches!(
            sign_error(run_sign(&pack, &key).0),
            SignError::KeyTooOpen { mode: found, .. } if found == mode
        ));
        assert!(!pack.join(SIGNATURE_FILE).exists());
    }
}

#[test]
fn a_symlinked_a_malformed_an_oversized_or_a_missing_key_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let pack = pack(directory.path(), MANIFEST);
    let real = key_file(directory.path(), 8);
    let link = directory.path().join("alias.key");
    symlink(&real, &link).unwrap();
    assert!(matches!(sign_error(run_sign(&pack, &link).0), SignError::KeyNotRegular(_)));
    for content in ["short\n", &"z".repeat(64), &"a".repeat(63), &"a".repeat(5000)] {
        fs::write(&real, content).unwrap();
        assert!(matches!(sign_error(run_sign(&pack, &real).0), SignError::KeyMalformed(_)));
    }
    assert!(matches!(
        sign_error(run_sign(&pack, &directory.path().join("absent.key")).0),
        SignError::Io { .. }
    ));
    assert!(!pack.join(SIGNATURE_FILE).exists());
}

#[test]
fn a_directory_without_a_manifest_or_with_an_oversized_one_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 9);
    let empty = directory.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(matches!(sign_error(run_sign(&empty, &key).0), SignError::NoManifest(_)));
    let large = pack(&directory.path().join("large"), &vec![b'x'; (1 << 20) + 1]);
    assert!(matches!(sign_error(run_sign(&large, &key).0), SignError::ManifestTooLarge(_)));
    assert!(!large.join(SIGNATURE_FILE).exists());
    let exact = pack(&directory.path().join("exact"), &vec![b'x'; 1 << 20]);
    assert!(run_sign(&exact, &key).0.is_ok());
}

#[test]
fn a_failed_self_check_removes_the_signature() {
    let directory = tempfile::tempdir().unwrap();
    let pack = pack(directory.path(), MANIFEST);
    let blocked = pack.join(SIGNATURE_FILE);
    fs::create_dir_all(&blocked).unwrap();
    let key = key_file(directory.path(), 10);
    assert!(matches!(sign_error(run_sign(&pack, &key).0), SignError::Io { .. }));
    assert!(blocked.is_dir());
    assert!(!pack.join("manifest.toml.sig.tmp").exists());
}

#[test]
fn the_error_messages_never_contain_the_key() {
    let directory = tempfile::tempdir().unwrap();
    let key = key_file(directory.path(), 11);
    let secret = fs::read_to_string(&key).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    let pack = pack(directory.path(), MANIFEST);
    let (result, printed) = run_sign(&pack, &key);
    let message = result.unwrap_err().to_string();
    assert!(!message.contains(secret.trim()));
    assert!(!printed.contains(secret.trim()));
}
