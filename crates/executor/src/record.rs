use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_audit::Digest;
use sysora_telemetry::Timestamp;

use crate::action::Plan;
use crate::error::ExecutorError;
use crate::store;

pub const MAX_RECORDS_LISTED: usize = 1000;
pub const MAX_ID_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub action: String,
    pub params: Value,
    pub hash: Digest,
    pub plan: Plan,
    pub requester: String,
    pub role: String,
    pub applied_at: Timestamp,
    pub rolled_back_at: Option<Timestamp>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) || byte == b'-')
}

pub fn directory(base: &Path) -> PathBuf {
    base.join("records")
}

fn file(base: &Path, id: &str) -> PathBuf {
    directory(base).join(format!("{id}.json"))
}

pub fn save(base: &Path, record: &Record) -> Result<(), ExecutorError> {
    store::private_directory(&directory(base))
        .map_err(|error| ExecutorError::State(error.to_string()))?;
    store::save(&file(base, &record.id), record)
        .map_err(|error| ExecutorError::State(error.to_string()))
}

pub fn remove(base: &Path, id: &str) {
    if valid_id(id) {
        let _ = fs::remove_file(file(base, id));
    }
}

pub fn load(base: &Path, id: &str) -> Result<Option<Record>, ExecutorError> {
    if !valid_id(id) {
        return Ok(None);
    }
    store::load(&file(base, id)).map_err(|error| ExecutorError::State(error.to_string()))
}

pub fn list(base: &Path) -> Result<Vec<Record>, ExecutorError> {
    let Ok(entries) = fs::read_dir(directory(base)) else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for entry in entries.flatten().take(MAX_RECORDS_LISTED) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_suffix(".json")
            && let Some(record) = load(base, id)?
        {
            records.push(record);
        }
    }
    records.sort_by(|left, right| {
        left.applied_at.cmp(&right.applied_at).then_with(|| left.id.cmp(&right.id))
    });
    Ok(records)
}
