use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::digest::{Digest, Tag};
use crate::error::AuditError;
use crate::key::{Key, KeyError, open_private_file};
use crate::layout::{HEAD_FILE, STATE_FILE};

const STATE_SCHEMA: u32 = 1;
const MAX_STATE_BYTES: u64 = 4096;
const PRIVATE_MODE: u32 = 0o600;
const SHARED_MODE: u32 = 0o640;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateFile {
    schema: u32,
    chain: String,
    next_seq: u64,
    last_tag: Digest,
    key: String,
}

pub(crate) struct ChainState {
    pub chain: String,
    pub next_seq: u64,
    pub last_tag: Tag,
    pub key: Key,
}

impl fmt::Debug for ChainState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChainState")
            .field("chain", &self.chain)
            .field("next_seq", &self.next_seq)
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub chain: String,
    pub segment: u32,
    pub seq: u64,
    pub tag: Tag,
}

pub(crate) fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}

pub(crate) fn head_path(dir: &Path) -> PathBuf {
    dir.join(HEAD_FILE)
}

fn state_problem(path: &Path, reason: impl Into<String>) -> AuditError {
    AuditError::State { path: path.to_path_buf(), reason: reason.into() }
}

pub(crate) fn read_state(dir: &Path) -> Result<Option<ChainState>, AuditError> {
    let path = state_path(dir);
    let file = match open_private_file(&path, MAX_STATE_BYTES) {
        Ok(file) => file,
        Err(KeyError::Read { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(state_problem(&path, error.to_string())),
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_STATE_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|source| AuditError::read(&path, source))?;
    let mut parsed: StateFile = serde_json::from_slice(&bytes)
        .map_err(|error| state_problem(&path, format!("not a chain state ({error})")))?;
    if parsed.schema != STATE_SCHEMA {
        parsed.key.zeroize();
        return Err(state_problem(&path, format!("schema {} is not supported", parsed.schema)));
    }
    let key = Key::from_hex(&parsed.key);
    parsed.key.zeroize();
    let key = key.map_err(|error| state_problem(&path, error.to_string()))?;
    Ok(Some(ChainState {
        chain: parsed.chain,
        next_seq: parsed.next_seq,
        last_tag: parsed.last_tag,
        key,
    }))
}

pub(crate) fn write_state(dir: &Path, state: &ChainState, sync: bool) -> Result<(), AuditError> {
    let mut file = StateFile {
        schema: STATE_SCHEMA,
        chain: state.chain.clone(),
        next_seq: state.next_seq,
        last_tag: state.last_tag,
        key: state.key.to_hex().as_str().to_owned(),
    };
    let bytes = serde_json::to_vec(&file).map_err(AuditError::Encode);
    file.key.zeroize();
    let bytes = Zeroizing::new(bytes?);
    write_atomic(&state_path(dir), &bytes, PRIVATE_MODE, sync)
}

pub(crate) fn read_head(dir: &Path) -> Result<Option<Head>, AuditError> {
    let path = head_path(dir);
    match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map(Some).map_err(|error| AuditError::Damaged {
                path: dir.to_path_buf(),
                segment: 0,
                line: 0,
                reason: format!("head.json is not a valid head ({error})"),
            })
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AuditError::read(&path, source)),
    }
}

pub(crate) fn write_head(dir: &Path, head: &Head) -> Result<(), AuditError> {
    let bytes = serde_json::to_vec(head).map_err(AuditError::Encode)?;
    write_atomic(&head_path(dir), &bytes, SHARED_MODE, false)
}

pub(crate) fn write_atomic(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    sync: bool,
) -> Result<(), AuditError> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&temporary)
        .map_err(|source| AuditError::write(&temporary, source))?;
    file.write_all(bytes).map_err(|source| AuditError::write(&temporary, source))?;
    if sync {
        file.sync_all().map_err(|source| AuditError::write(&temporary, source))?;
    }
    fs::rename(&temporary, path).map_err(|source| AuditError::write(path, source))?;
    if sync {
        sync_directory(path.parent().unwrap_or_else(|| Path::new(".")))?;
    }
    Ok(())
}

pub(crate) fn sync_directory(dir: &Path) -> Result<(), AuditError> {
    File::open(dir)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| AuditError::write(dir, source))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::{ChainState, Head, read_head, read_state, state_path, write_head, write_state};
    use crate::digest::Digest;
    use crate::key::Key;

    fn state() -> ChainState {
        ChainState {
            chain: "c".repeat(32),
            next_seq: 7,
            last_tag: Digest::of(b"tag"),
            key: Key::from_hex(&"0a".repeat(32)).unwrap(),
        }
    }

    #[test]
    fn the_state_round_trips_and_is_private() {
        let directory = tempfile::tempdir().unwrap();
        write_state(directory.path(), &state(), true).unwrap();
        let mode = fs::metadata(state_path(directory.path())).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let read = read_state(directory.path()).unwrap().unwrap();
        assert_eq!(read.next_seq, 7);
        assert_eq!(read.chain, "c".repeat(32));
        assert_eq!(read.key, state().key);
        assert_eq!(read.last_tag, Digest::of(b"tag"));
    }

    #[test]
    fn a_missing_state_is_none_and_a_readable_one_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        assert!(read_state(directory.path()).unwrap().is_none());
        write_state(directory.path(), &state(), false).unwrap();
        fs::set_permissions(state_path(directory.path()), fs::Permissions::from_mode(0o644))
            .unwrap();
        assert!(read_state(directory.path()).is_err());
    }

    #[test]
    fn a_state_that_does_not_parse_is_refused_without_echoing_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = state_path(directory.path());
        fs::write(&path, format!("{{\"key\":\"{}\"}}", "ab".repeat(32))).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let error = read_state(directory.path()).unwrap_err().to_string();
        assert!(!error.contains(&"ab".repeat(32)));
    }

    #[test]
    fn the_debug_output_hides_the_key() {
        let text = format!("{:?}", state());
        assert!(!text.contains(&"0a".repeat(32)));
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn the_head_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        assert!(read_head(directory.path()).unwrap().is_none());
        let head = Head { chain: "c".to_owned(), segment: 2, seq: 40, tag: Digest::of(b"head") };
        write_head(directory.path(), &head).unwrap();
        assert_eq!(read_head(directory.path()).unwrap(), Some(head));
    }
}
