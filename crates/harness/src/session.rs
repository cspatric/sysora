use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_audit::Digest;
use sysora_telemetry::Timestamp;

use crate::budget::{Budget, Spent};
use crate::error::SessionError;
use crate::model::{ModelCall, Usage};

pub const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_ENTRY_BYTES: usize = 256 * 1024;
pub const MAX_SESSIONS_LISTED: usize = 1000;
const LOG_FILE: &str = "log.jsonl";
const CANCEL_FILE: &str = "cancel";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ToolResult {
    Ok { value: Value, evidence: Vec<String>, tainted: Vec<String> },
    Error { kind: String, message: String },
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    Started {
        goal: String,
        role: String,
        budget: Budget,
        at: Timestamp,
    },
    ModelReplied {
        step: u32,
        text: String,
        calls: Vec<ModelCall>,
        usage: Usage,
    },
    ToolStarted {
        call: String,
        tool: String,
        idempotent: bool,
    },
    ToolDone {
        call: String,
        tool: String,
        result: ToolResult,
        cost: u64,
    },
    ApprovalPending {
        call: String,
        tool: String,
        approval: String,
        action: Digest,
        expires_at: Timestamp,
        arguments: Value,
        derived: Vec<String>,
    },
    ApprovalResolved {
        call: String,
        approval: String,
        granted: bool,
        approver: Option<String>,
    },
    Segment {
        elapsed_ms: u64,
    },
    Finished {
        answer: String,
        verdict: String,
        citations: Vec<String>,
    },
    Terminated {
        state: String,
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub tool: String,
    pub approval: String,
    pub action: Digest,
    pub expires_at: Timestamp,
    pub arguments: Value,
    pub derived: Vec<String>,
    pub resolution: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Terminal {
    Finished { answer: String, verdict: String, citations: Vec<String> },
    Ended { state: String, reason: String },
}

#[derive(Clone, Debug)]
pub struct Replies {
    pub step: u32,
    pub text: String,
    pub calls: Vec<ModelCall>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub goal: String,
    pub role: String,
    pub budget: Budget,
    pub started_at: Option<Timestamp>,
    pub spent: Spent,
    pub replies: Vec<Replies>,
    pub results: BTreeMap<String, (String, ToolResult)>,
    pub started: BTreeMap<String, (String, bool)>,
    pub pending: BTreeMap<String, Pending>,
    pub terminal: Option<Terminal>,
    pub evidence: BTreeSet<String>,
    pub taint: BTreeSet<String>,
    pub finish_failures: u32,
    pub action_counts: BTreeMap<String, u32>,
}

impl State {
    pub fn replay(entries: &[Entry]) -> Self {
        let mut state = Self::default();
        for entry in entries {
            state.apply(entry);
        }
        state
    }

    pub fn apply(&mut self, entry: &Entry) {
        match entry {
            Entry::Started { goal, role, budget, at } => {
                self.goal.clone_from(goal);
                self.role.clone_from(role);
                self.budget = *budget;
                self.started_at = Some(*at);
            }
            Entry::ModelReplied { step, text, calls, usage } => {
                self.spent.steps += 1;
                self.spent.tokens += usage.input_tokens + usage.output_tokens;
                self.replies.push(Replies {
                    step: *step,
                    text: text.clone(),
                    calls: calls.clone(),
                });
            }
            Entry::ToolStarted { call, tool, idempotent } => {
                self.started.insert(call.clone(), (tool.clone(), *idempotent));
            }
            Entry::ToolDone { call, tool, result, cost } => {
                self.spent.tool_calls += 1;
                self.spent.tool_cost += cost;
                self.started.remove(call);
                self.pending.remove(call);
                if let ToolResult::Ok { evidence, tainted, .. } = result {
                    self.evidence.extend(evidence.iter().cloned());
                    self.taint.extend(tainted.iter().cloned());
                }
                if matches!(result, ToolResult::Error { kind, .. } if kind == "finish_refused") {
                    self.finish_failures += 1;
                }
                self.results.insert(call.clone(), (tool.clone(), result.clone()));
            }
            Entry::ApprovalPending {
                call,
                tool,
                approval,
                action,
                expires_at,
                arguments,
                derived,
            } => {
                self.pending.insert(
                    call.clone(),
                    Pending {
                        tool: tool.clone(),
                        approval: approval.clone(),
                        action: *action,
                        expires_at: *expires_at,
                        arguments: arguments.clone(),
                        derived: derived.clone(),
                        resolution: None,
                    },
                );
            }
            Entry::ApprovalResolved { call, granted, .. } => {
                if let Some(pending) = self.pending.get_mut(call) {
                    pending.resolution = Some(*granted);
                }
            }
            Entry::Segment { elapsed_ms } => self.spent.wall_ms += elapsed_ms,
            Entry::Finished { answer, verdict, citations } => {
                self.terminal = Some(Terminal::Finished {
                    answer: answer.clone(),
                    verdict: verdict.clone(),
                    citations: citations.clone(),
                });
            }
            Entry::Terminated { state, reason } => {
                self.terminal =
                    Some(Terminal::Ended { state: state.clone(), reason: reason.clone() });
            }
        }
    }

    pub fn unresolved(&self) -> Vec<ModelCall> {
        let Some(last) = self.replies.last() else {
            return Vec::new();
        };
        last.calls.iter().filter(|call| !self.results.contains_key(&call.id)).cloned().collect()
    }

    pub fn status(&self) -> &'static str {
        match &self.terminal {
            Some(Terminal::Finished { .. }) => "finished",
            Some(Terminal::Ended { state, .. }) => match state.as_str() {
                "cancelled" => "cancelled",
                "escalated" => "escalated",
                "budget_exhausted" => "budget_exhausted",
                _ => "failed",
            },
            None if self.pending.values().any(|pending| pending.resolution.is_none()) => {
                "awaiting_approval"
            }
            None => "running",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Fail,
    Tear,
}

pub trait Failpoint: Send + Sync {
    fn check(&self, seq: u64) -> Option<Fault>;
}

#[derive(Clone)]
pub struct SessionStore {
    dir: PathBuf,
    sync: bool,
    failpoint: Option<Arc<dyn Failpoint>>,
}

impl std::fmt::Debug for SessionStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("SessionStore").field("dir", &self.dir).finish_non_exhaustive()
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn io_error(error: &std::io::Error) -> SessionError {
    SessionError::Io(error.kind().to_string())
}

pub struct Log {
    file: File,
    seq: u64,
    sync: bool,
    failpoint: Option<Arc<dyn Failpoint>>,
}

impl std::fmt::Debug for Log {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Log")
            .field("seq", &self.seq)
            .field("sync", &self.sync)
            .field("failpoint", &self.failpoint.is_some())
            .finish_non_exhaustive()
    }
}

impl Log {
    pub fn append(&mut self, entry: &Entry) -> Result<(), SessionError> {
        let mut line =
            serde_json::to_vec(entry).map_err(|error| SessionError::Encode(error.to_string()))?;
        if line.len() > MAX_ENTRY_BYTES {
            return Err(SessionError::Encode("the entry is too large".to_owned()));
        }
        line.push(b'\n');
        if let Some(fault) = self.failpoint.as_ref().and_then(|point| point.check(self.seq)) {
            if fault == Fault::Tear {
                let _ = self.file.write_all(&line[..line.len() / 2]);
            }
            return Err(SessionError::Injected(self.seq));
        }
        self.file.write_all(&line).map_err(|error| io_error(&error))?;
        if self.sync {
            self.file.sync_data().map_err(|error| io_error(&error))?;
        }
        self.seq += 1;
        Ok(())
    }

    pub fn entries_written(&self) -> u64 {
        self.seq
    }
}

#[derive(Debug)]
pub struct Opened {
    pub log: Log,
    pub entries: Vec<Entry>,
    pub state: State,
    pub discarded_bytes: u64,
}

impl SessionStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), sync: true, failpoint: None }
    }

    #[must_use]
    pub fn without_sync(mut self) -> Self {
        self.sync = false;
        self
    }

    #[must_use]
    pub fn with_failpoint(mut self, failpoint: Arc<dyn Failpoint>) -> Self {
        self.failpoint = Some(failpoint);
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn session_dir(&self, id: &str) -> Result<PathBuf, SessionError> {
        if valid_id(id) { Ok(self.dir.join(id)) } else { Err(SessionError::BadId) }
    }

    pub fn create(&self, id: &str, started: &Entry) -> Result<Log, SessionError> {
        let directory = self.session_dir(id)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|error| io_error(&error))?;
        if directory.exists() {
            return Err(SessionError::Exists(id.to_owned()));
        }
        fs::DirBuilder::new().mode(0o700).create(&directory).map_err(|error| io_error(&error))?;
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .mode(0o600)
            .open(directory.join(LOG_FILE))
            .map_err(|error| io_error(&error))?;
        let mut log = Log { file, seq: 0, sync: self.sync, failpoint: self.failpoint.clone() };
        log.append(started)?;
        Ok(log)
    }

    pub fn open(&self, id: &str) -> Result<Opened, SessionError> {
        let path = self.session_dir(id)?.join(LOG_FILE);
        let mut file = match OpenOptions::new().read(true).append(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(SessionError::Unknown(id.to_owned()));
            }
            Err(error) => return Err(io_error(&error)),
        };
        let length = file.metadata().map_err(|error| io_error(&error))?.len();
        if length > MAX_LOG_BYTES {
            return Err(SessionError::TooLarge);
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|error| io_error(&error))?;
        let mut entries = Vec::new();
        let mut good = 0_usize;
        let mut rest = bytes.as_slice();
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            let Ok(entry) = serde_json::from_slice::<Entry>(&rest[..end]) else {
                let last = rest[end + 1..].is_empty();
                if last {
                    break;
                }
                return Err(SessionError::Damaged(entries.len() as u64));
            };
            entries.push(entry);
            good += end + 1;
            rest = &rest[end + 1..];
        }
        let discarded = (bytes.len() - good) as u64;
        if discarded > 0 {
            file.set_len(good as u64).map_err(|error| io_error(&error))?;
        }
        let state = State::replay(&entries);
        let seq = entries.len() as u64;
        Ok(Opened {
            log: Log { file, seq, sync: self.sync, failpoint: self.failpoint.clone() },
            entries,
            state,
            discarded_bytes: discarded,
        })
    }

    pub fn list(&self) -> Result<Vec<String>, SessionError> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Ok(Vec::new());
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| valid_id(name))
            .take(MAX_SESSIONS_LISTED)
            .collect();
        ids.sort();
        Ok(ids)
    }

    pub fn request_cancel(&self, id: &str) -> Result<(), SessionError> {
        let directory = self.session_dir(id)?;
        if !directory.join(LOG_FILE).exists() {
            return Err(SessionError::Unknown(id.to_owned()));
        }
        File::create(directory.join(CANCEL_FILE)).map_err(|error| io_error(&error))?;
        Ok(())
    }

    pub fn cancel_requested(&self, id: &str) -> bool {
        self.session_dir(id).is_ok_and(|directory| directory.join(CANCEL_FILE).exists())
    }

    pub fn nonce_file(&self) -> PathBuf {
        self.dir.join("nonces.json")
    }
}
