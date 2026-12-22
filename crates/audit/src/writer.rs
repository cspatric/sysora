use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, OFlags, flock};
use rustix::io::Errno;
use rustix::process::geteuid;
use serde::Serialize;
use sysora_telemetry::Timestamp;

use crate::digest::Tag;
use crate::entry::{Draft, encode};
use crate::error::AuditError;
use crate::event::{Actor, Event};
use crate::key::{Key, is_trusted_owner, random_hex};
use crate::layout::{HEAD_FILE, LOCK_FILE, STATE_FILE, list_segments, segment_name};
use crate::state::{ChainState, Head, read_state, sync_directory, write_head, write_state};
use crate::tail::{LastEntry, Tail, find_tail};
use crate::verify::{HeadPoint, KeyPlan, VerifyOptions, verify_with};

pub const DEFAULT_SEGMENT_BYTES: u64 = 4 * 1024 * 1024;
pub const MIN_SEGMENT_BYTES: u64 = 4 * 1024;
pub const MAX_SEGMENT_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_RETAIN_SEGMENTS: u32 = 64;
pub const MIN_RETAIN_SEGMENTS: u32 = 2;
pub const MAX_REPLAY_ENTRIES: u64 = 1_000_000;

const DIRECTORY_MODE: u32 = 0o750;
const SEGMENT_MODE: u32 = 0o640;
const LOCK_MODE: u32 = 0o600;
const CHAIN_ID_BYTES: usize = 16;
const WRITABLE_BY_OTHERS: u32 = 0o022;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    Always,
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditConfig {
    pub segment_bytes: u64,
    pub retain_segments: Option<u32>,
    pub sync: SyncMode,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            segment_bytes: DEFAULT_SEGMENT_BYTES,
            retain_segments: Some(DEFAULT_RETAIN_SEGMENTS),
            sync: SyncMode::Always,
        }
    }
}

impl AuditConfig {
    pub fn validate(&self) -> Result<(), AuditError> {
        if !(MIN_SEGMENT_BYTES..=MAX_SEGMENT_BYTES).contains(&self.segment_bytes) {
            return Err(AuditError::Config(format!(
                "segment_bytes must be between {MIN_SEGMENT_BYTES} and {MAX_SEGMENT_BYTES}, found {}",
                self.segment_bytes
            )));
        }
        if let Some(retain) = self.retain_segments
            && retain < MIN_RETAIN_SEGMENTS
        {
            return Err(AuditError::Config(format!(
                "retain_segments must be at least {MIN_RETAIN_SEGMENTS}, found {retain}"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub chain: String,
    pub segment: u32,
    pub seq: u64,
    pub tag: Tag,
}

impl Receipt {
    pub fn reference(&self) -> String {
        format!("audit:{}:{}", self.chain, self.seq)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub discarded_bytes: u64,
    pub replayed_entries: u64,
}

#[derive(Debug)]
pub struct Writer {
    dir: PathBuf,
    config: AuditConfig,
    _lock: File,
    chain: String,
    key: Key,
    next_seq: u64,
    last_tag: Tag,
    segment: u32,
    file: File,
    length: u64,
    recovery: Option<Recovery>,
    retention_failure: Option<String>,
    poisoned: bool,
}

fn no_follow() -> i32 {
    i32::try_from(OFlags::NOFOLLOW.bits()).unwrap_or(0)
}

fn open_segment_for_append(path: &Path) -> Result<File, AuditError> {
    OpenOptions::new()
        .append(true)
        .custom_flags(no_follow())
        .open(path)
        .map_err(|source| AuditError::write(path, source))
}

fn create_segment(path: &Path) -> Result<File, AuditError> {
    OpenOptions::new()
        .create_new(true)
        .append(true)
        .mode(SEGMENT_MODE)
        .custom_flags(no_follow())
        .open(path)
        .map_err(|source| AuditError::write(path, source))
}

fn prepare_directory(dir: &Path, create: bool) -> Result<(), AuditError> {
    if create {
        DirBuilder::new()
            .recursive(true)
            .mode(DIRECTORY_MODE)
            .create(dir)
            .map_err(|source| AuditError::write(dir, source))?;
    }
    let metadata = fs::metadata(dir).map_err(|source| AuditError::read(dir, source))?;
    if !metadata.is_dir() {
        return Err(AuditError::Config(format!("{} is not a directory", dir.display())));
    }
    let mode = metadata.mode() & 0o777;
    if mode & WRITABLE_BY_OTHERS != 0 {
        return Err(AuditError::UnsafeDirectory { path: dir.to_path_buf(), mode });
    }
    let owner = metadata.uid();
    if !is_trusted_owner(owner, geteuid().as_raw()) {
        return Err(AuditError::Config(format!(
            "{} belongs to user {owner}, who is neither the current user nor root",
            dir.display()
        )));
    }
    Ok(())
}

fn acquire_lock(dir: &Path) -> Result<File, AuditError> {
    let path = dir.join(LOCK_FILE);
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(LOCK_MODE)
        .custom_flags(no_follow())
        .open(&path)
        .map_err(|source| AuditError::write(&path, source))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(Errno::WOULDBLOCK) => Err(AuditError::Locked(dir.to_path_buf())),
        Err(errno) => Err(AuditError::write(&path, errno.into())),
    }
}

fn holds_a_chain(dir: &Path) -> Result<bool, AuditError> {
    for name in [STATE_FILE, HEAD_FILE] {
        if fs::symlink_metadata(dir.join(name)).is_ok() {
            return Ok(true);
        }
    }
    Ok(!list_segments(dir)?.segments.is_empty())
}

struct Resolved {
    next_seq: u64,
    last_tag: Tag,
    key: Key,
    replayed: u64,
}

fn inconsistent(dir: &Path, reason: impl Into<String>) -> AuditError {
    AuditError::Inconsistent { path: dir.to_path_buf(), reason: reason.into() }
}

fn reconcile(
    dir: &Path,
    state: ChainState,
    last: Option<&LastEntry>,
) -> Result<Resolved, AuditError> {
    let Some(last) = last else {
        return Err(inconsistent(
            dir,
            "the chain state exists but the log holds no entry, the chain was never started",
        ));
    };
    if last.header.chain != state.chain {
        return Err(inconsistent(dir, "the last entry belongs to another chain than the state"));
    }
    let last_seq = last.header.seq;
    let after_last = last_seq.saturating_add(1);
    if state.next_seq == after_last {
        if state.last_tag != last.mac {
            return Err(inconsistent(dir, "the tag of the last entry differs from the state"));
        }
        return Ok(Resolved {
            next_seq: state.next_seq,
            last_tag: state.last_tag,
            key: state.key,
            replayed: 0,
        });
    }
    if state.next_seq > after_last {
        return Err(inconsistent(
            dir,
            format!(
                "the log ends at sequence {last_seq} but the state expects {}, {} entries are missing",
                state.next_seq,
                state.next_seq - after_last
            ),
        ));
    }
    let behind = after_last - state.next_seq;
    if behind > MAX_REPLAY_ENTRIES {
        return Err(inconsistent(
            dir,
            format!(
                "the state is {behind} entries behind the log, the limit is {MAX_REPLAY_ENTRIES}"
            ),
        ));
    }
    if behind == 1 {
        if last.header.prev != state.last_tag {
            return Err(inconsistent(dir, "the last entry does not follow the state"));
        }
        if !state.key.accepts(&state.chain, last.entry.as_bytes(), &last.mac).unwrap_or(false) {
            return Err(inconsistent(dir, "the last entry was not written with the chain key"));
        }
    } else {
        let options = VerifyOptions {
            check_head_file: false,
            max_advance: MAX_REPLAY_ENTRIES,
            ..VerifyOptions::default()
        };
        let plan = KeyPlan::From { seq: state.next_seq, key: &state.key };
        let checked = verify_with(dir, plan, &options)?;
        let report = checked.report;
        let tail_matches = report.head.as_ref().is_some_and(|head| head.tag == last.mac);
        if !report.is_verified() || checked.first_checked != Some(state.next_seq) || !tail_matches {
            let why = report.first_break().map_or_else(
                || "the entries after the state are not covered".to_owned(),
                ToString::to_string,
            );
            return Err(inconsistent(
                dir,
                format!("the entries after the state do not verify: {why}"),
            ));
        }
    }
    let key = state.key.advance(behind)?;
    Ok(Resolved { next_seq: after_last, last_tag: last.mac, key, replayed: behind })
}

impl Writer {
    pub fn initialize(
        dir: &Path,
        config: &AuditConfig,
        at: Timestamp,
        creator: &Actor,
    ) -> Result<(Self, Key), AuditError> {
        config.validate()?;
        prepare_directory(dir, true)?;
        let lock = acquire_lock(dir)?;
        if holds_a_chain(dir)? {
            return Err(AuditError::AlreadyInitialized(dir.to_path_buf()));
        }
        let chain = random_hex(CHAIN_ID_BYTES)?;
        let root = Key::generate()?;
        let sync = config.sync == SyncMode::Always;
        let file = create_segment(&dir.join(segment_name(1)))?;
        write_state(
            dir,
            &ChainState {
                chain: chain.clone(),
                next_seq: 0,
                last_tag: Tag::ZERO,
                key: root.clone(),
            },
            sync,
        )?;
        let mut writer = Self {
            dir: dir.to_path_buf(),
            config: config.clone(),
            _lock: lock,
            chain,
            key: root.clone(),
            next_seq: 0,
            last_tag: Tag::ZERO,
            segment: 1,
            file,
            length: 0,
            recovery: None,
            retention_failure: None,
            poisoned: false,
        };
        if sync {
            sync_directory(dir)?;
        }
        let started = Event::ChainStarted { created_by: creator.id.clone() };
        writer.append_one(at, creator, &started)?;
        Ok((writer, root))
    }

    pub fn open(dir: &Path, config: &AuditConfig) -> Result<Self, AuditError> {
        config.validate()?;
        if !dir.is_dir() {
            return Err(AuditError::NotInitialized(dir.to_path_buf()));
        }
        prepare_directory(dir, false)?;
        let lock = acquire_lock(dir)?;
        let tail = find_tail(dir)?;
        let Some(state) = read_state(dir)? else {
            return Err(if tail.is_some() {
                inconsistent(dir, "the chain state is missing, the chain cannot continue")
            } else {
                AuditError::NotInitialized(dir.to_path_buf())
            });
        };
        let Some(Tail { active, valid_len, torn_bytes, last }) = tail else {
            return Err(inconsistent(dir, "the chain state exists but there is no segment"));
        };
        let chain = state.chain.clone();
        let resolved = reconcile(dir, state, last.as_ref())?;
        let sync = config.sync == SyncMode::Always;
        let file = open_segment_for_append(&active.path)?;
        if torn_bytes > 0 {
            file.set_len(valid_len).map_err(|source| AuditError::write(&active.path, source))?;
            if sync {
                file.sync_all().map_err(|source| AuditError::write(&active.path, source))?;
            }
        }
        if resolved.replayed > 0 {
            let advanced = ChainState {
                chain: chain.clone(),
                next_seq: resolved.next_seq,
                last_tag: resolved.last_tag,
                key: resolved.key.clone(),
            };
            write_state(dir, &advanced, sync)?;
        }
        let recovery = (torn_bytes > 0 || resolved.replayed > 0).then_some(Recovery {
            discarded_bytes: torn_bytes,
            replayed_entries: resolved.replayed,
        });
        Ok(Self {
            dir: dir.to_path_buf(),
            config: config.clone(),
            _lock: lock,
            chain,
            key: resolved.key,
            next_seq: resolved.next_seq,
            last_tag: resolved.last_tag,
            segment: active.number,
            file,
            length: valid_len,
            recovery,
            retention_failure: None,
            poisoned: false,
        })
    }

    pub fn chain(&self) -> &str {
        &self.chain
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn head(&self) -> Option<HeadPoint> {
        self.next_seq.checked_sub(1).map(|seq| HeadPoint { seq, tag: self.last_tag })
    }

    pub fn recovery(&self) -> Option<Recovery> {
        self.recovery
    }

    pub fn retention_failure(&self) -> Option<&str> {
        self.retention_failure.as_deref()
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub fn append(
        &mut self,
        at: Timestamp,
        actor: &Actor,
        event: &Event,
    ) -> Result<Receipt, AuditError> {
        if self.poisoned {
            return Err(AuditError::Poisoned);
        }
        if let Some(recovery) = self.recovery.take() {
            let note = Event::ChainRecovered {
                discarded_bytes: recovery.discarded_bytes,
                replayed_entries: recovery.replayed_entries,
            };
            self.append_one(at, &Actor::system("audit"), &note)?;
        }
        self.append_one(at, actor, event)
    }

    fn append_one(
        &mut self,
        at: Timestamp,
        actor: &Actor,
        event: &Event,
    ) -> Result<Receipt, AuditError> {
        let rotate = self.length >= self.config.segment_bytes && self.length > 0;
        let segment = if rotate {
            self.segment
                .checked_add(1)
                .ok_or_else(|| AuditError::Config("the segment numbers are exhausted".to_owned()))?
        } else {
            self.segment
        };
        let draft = Draft {
            chain: &self.chain,
            segment,
            seq: self.next_seq,
            at,
            prev: self.last_tag,
            actor,
            event,
        };
        let (line, tag) = encode(&draft, &self.key)?;
        match self.commit(segment, &line, tag) {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                self.poisoned = true;
                Err(error)
            }
        }
    }

    fn commit(&mut self, segment: u32, line: &[u8], tag: Tag) -> Result<Receipt, AuditError> {
        let sync = self.config.sync == SyncMode::Always;
        let rotated = segment != self.segment;
        if rotated {
            let path = self.dir.join(segment_name(segment));
            self.file = create_segment(&path)?;
            if sync {
                sync_directory(&self.dir)?;
            }
            self.segment = segment;
            self.length = 0;
        }
        let path = self.dir.join(segment_name(self.segment));
        self.file.write_all(line).map_err(|source| AuditError::write(&path, source))?;
        if sync {
            self.file.sync_data().map_err(|source| AuditError::write(&path, source))?;
        }
        self.length += u64::try_from(line.len()).unwrap_or(u64::MAX);
        let seq = self.next_seq;
        let next_key = self.key.evolve()?;
        write_head(&self.dir, &Head { chain: self.chain.clone(), segment, seq, tag })?;
        let state = ChainState {
            chain: self.chain.clone(),
            next_seq: seq + 1,
            last_tag: tag,
            key: next_key,
        };
        write_state(&self.dir, &state, sync)?;
        self.key = state.key;
        self.next_seq = seq + 1;
        self.last_tag = tag;
        if rotated {
            self.prune();
        }
        Ok(Receipt { chain: self.chain.clone(), segment, seq, tag })
    }

    fn prune(&mut self) {
        let Some(retain) = self.config.retain_segments else {
            return;
        };
        let keep_from = self.segment.saturating_sub(retain.saturating_sub(1));
        let listing = match list_segments(&self.dir) {
            Ok(listing) => listing,
            Err(error) => {
                self.retention_failure = Some(error.to_string());
                return;
            }
        };
        for segment in listing.segments.iter().filter(|segment| segment.number < keep_from) {
            if let Err(error) = fs::remove_file(&segment.path) {
                self.retention_failure =
                    Some(format!("cannot remove segment {}: {error}", segment.number));
            }
        }
        if self.config.sync == SyncMode::Always
            && let Err(error) = sync_directory(&self.dir)
        {
            self.retention_failure = Some(error.to_string());
        }
    }
}
