#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

use sysora_trust::{Keyring, PROJECT_KEYS, PackSignature, VerifyError, check_pack};

fn shipped_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/sysora-trained")
}

#[test]
fn the_pack_that_releases_ship_is_signed_by_a_project_key() {
    let outcome = check_pack(&shipped_pack(), &Keyring::project());
    assert!(
        matches!(outcome, PackSignature::Valid(_)),
        "{outcome:?}: sign the pack again with `sysora models sign` after editing its manifest"
    );
}

#[test]
fn every_project_key_is_in_the_project_keyring() {
    assert_eq!(Keyring::project().keys().len(), PROJECT_KEYS.len());
}

#[test]
fn the_project_key_is_the_one_that_the_documentation_names() {
    let ids: Vec<String> =
        Keyring::project().keys().iter().map(|key| key.id().to_string()).collect();
    assert_eq!(ids, ["9d99c37a9d7e5069"]);
}

#[test]
fn a_manifest_edited_after_signing_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut manifest = fs::read(shipped_pack().join("manifest.toml")).unwrap();
    manifest.push(b'\n');
    fs::write(dir.path().join("manifest.toml"), manifest).unwrap();
    fs::copy(shipped_pack().join("manifest.toml.sig"), dir.path().join("manifest.toml.sig"))
        .unwrap();
    assert!(matches!(
        check_pack(dir.path(), &Keyring::project()),
        PackSignature::Invalid(VerifyError::Untrusted { .. })
    ));
}
