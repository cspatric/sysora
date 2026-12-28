use std::fs;
use std::path::{Path, PathBuf};

use sysora_lab::snapshot::verify;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots")
}

fn snapshots() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(root())
        .map(|entries| {
            entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn copy(from: &Path, to: &Path) {
    assert!(fs::create_dir_all(to).is_ok());
    let Ok(entries) = fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            assert!(fs::copy(entry.path(), target).is_ok());
        }
    }
}

#[test]
fn every_committed_snapshot_gives_the_committed_expectations() {
    let all = snapshots();
    assert!(!all.is_empty(), "no snapshot is committed");
    for snapshot in all {
        for file in ["snapshot.toml", "expected.toml"] {
            assert!(snapshot.join(file).is_file(), "{} has no {file}", snapshot.display());
        }
        if let Err(error) = verify(&snapshot) {
            panic!("{error}");
        }
    }
}

#[test]
fn a_changed_expectation_is_reported() {
    let source = snapshots().into_iter().next().unwrap();
    let dir = tempfile::tempdir().unwrap();
    copy(&source, dir.path());
    let path = dir.path().join("expected.toml");
    let text = fs::read_to_string(&path).unwrap().replace("\"load.1m\", ", "");
    fs::write(&path, text).unwrap();
    let error = verify(dir.path()).unwrap_err().to_string();
    assert!(error.contains("load.1m"), "{error}");
}

#[test]
fn a_snapshot_that_leaks_an_address_is_refused() {
    let source = snapshots().into_iter().next().unwrap();
    let dir = tempfile::tempdir().unwrap();
    copy(&source, dir.path());
    let path = dir.path().join("tree/proc/self/mounts");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("10.20.30.40:/export /data nfs rw 0 0\n");
    fs::write(&path, text).unwrap();
    let error = verify(dir.path()).unwrap_err().to_string();
    assert!(error.contains("10.20.30.40"), "{error}");
}
