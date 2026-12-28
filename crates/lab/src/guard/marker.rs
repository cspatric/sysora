use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sysora_host::HostPaths;

use super::GuardError;
use crate::util::sha256_hex;

pub const DEFAULT_MARKER: &str = "/etc/sysora/lab-disposable";
const SCHEMA: u32 = 1;
const MARKER_LIMIT: u64 = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub schema: u32,
    pub host: String,
    pub note: String,
}

pub fn host_identity(paths: &HostPaths) -> String {
    let machine = fs::read_to_string(paths.host_path("/etc/machine-id")).unwrap_or_default();
    let boot_free = if machine.trim().is_empty() {
        fs::read_to_string(paths.proc_path("sys/kernel/hostname")).unwrap_or_default()
    } else {
        machine
    };
    sha256_hex(boot_free.trim().as_bytes())[..16].to_owned()
}

impl Marker {
    pub fn for_host(paths: &HostPaths, note: &str) -> Self {
        Self { schema: SCHEMA, host: host_identity(paths), note: note.to_owned() }
    }

    pub fn create(path: &Path, paths: &HostPaths, note: &str) -> Result<Self, GuardError> {
        let marker = Self::for_host(paths, note);
        let text = toml::to_string_pretty(&marker).map_err(|error| GuardError::BadMarker {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| GuardError::MarkerWrite {
                path: path.to_path_buf(),
                source: error,
            })?;
        }
        let mut file =
            OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    GuardError::MarkerExists(path.to_path_buf())
                } else {
                    GuardError::MarkerWrite { path: path.to_path_buf(), source: error }
                }
            })?;
        file.write_all(text.as_bytes())
            .map_err(|error| GuardError::MarkerWrite { path: path.to_path_buf(), source: error })?;
        Ok(marker)
    }

    pub fn verify(path: &Path, paths: &HostPaths) -> Result<Self, GuardError> {
        let metadata = fs::metadata(path).map_err(|_| GuardError::NoMarker(path.to_path_buf()))?;
        if !metadata.is_file() || metadata.len() > MARKER_LIMIT {
            return Err(GuardError::BadMarker {
                path: path.to_path_buf(),
                detail: "not a small file".to_owned(),
            });
        }
        let text = fs::read_to_string(path).map_err(|error| GuardError::BadMarker {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        let marker: Self = toml::from_str(&text).map_err(|error| GuardError::BadMarker {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        if marker.schema != SCHEMA {
            return Err(GuardError::BadMarker {
                path: path.to_path_buf(),
                detail: "unknown schema".to_owned(),
            });
        }
        if marker.host != host_identity(paths) {
            return Err(GuardError::MarkerForAnotherHost(path.to_path_buf()));
        }
        Ok(marker)
    }
}
