use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use sysora_models::sha256_hex;

use crate::PullError;

#[derive(Clone, Debug)]
pub struct Cache {
    dir: PathBuf,
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), PullError> {
    fs::create_dir_all(to).map_err(|error| PullError::io("create", to, error))?;
    let entries = fs::read_dir(from).map_err(|error| PullError::io("read", from, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| PullError::io("read", from, error))?;
        let kind = entry.file_type().map_err(|error| PullError::io("read", entry.path(), error))?;
        if kind.is_file() {
            let target = to.join(entry.file_name());
            fs::copy(entry.path(), &target)
                .map_err(|error| PullError::io("copy", entry.path(), error))?;
        }
    }
    Ok(())
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn entry(&self, label: &str, revision: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(label.as_bytes());
        hasher.update([0]);
        hasher.update(revision.as_bytes());
        let digest = sha256_hex(&hasher.finalize());
        self.dir.join(&digest[..32])
    }

    pub fn restore(&self, entry: &Path, staging: &Path) -> Result<bool, PullError> {
        if !entry.is_dir() {
            return Ok(false);
        }
        copy_dir(entry, staging)?;
        Ok(true)
    }

    pub fn store(&self, entry: &Path, staging: &Path) -> Result<(), PullError> {
        let partial = entry.with_extension("partial");
        let _ = fs::remove_dir_all(&partial);
        copy_dir(staging, &partial)?;
        let _ = fs::remove_dir_all(entry);
        fs::rename(&partial, entry).map_err(|error| PullError::io("move", &partial, error))
    }

    pub fn discard(&self, entry: &Path) {
        let _ = fs::remove_dir_all(entry);
    }
}
