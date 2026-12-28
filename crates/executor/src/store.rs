use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

pub const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("cannot write {file}: {kind}")]
    Write { file: String, kind: std::io::ErrorKind },
    #[error("cannot read {file}: {kind}")]
    Read { file: String, kind: std::io::ErrorKind },
    #[error("{file} is damaged or too large")]
    Damaged { file: String },
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| "state".to_owned(), |name| name.to_string_lossy().into_owned())
}

pub fn private_directory(path: &Path) -> Result<(), StoreError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| StoreError::Write { file: name(path), kind: error.kind() })
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let write_error =
        |error: std::io::Error| StoreError::Write { file: name(path), kind: error.kind() };
    let bytes = serde_json::to_vec(value).map_err(|_| StoreError::Damaged { file: name(path) })?;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = std::path::PathBuf::from(temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(write_error)?;
    file.write_all(&bytes).map_err(write_error)?;
    file.sync_all().map_err(write_error)?;
    fs::rename(&temporary, path).map_err(write_error)
}

pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StoreError::Read { file: name(path), kind: error.kind() }),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| StoreError::Read { file: name(path), kind: error.kind() })?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(StoreError::Damaged { file: name(path) });
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|_| StoreError::Damaged { file: name(path) })
}
