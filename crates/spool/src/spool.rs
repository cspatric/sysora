use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

use crate::config::{FRAME_HEADER_BYTES, SEGMENT_HEADER_BYTES, SpoolConfig};
use crate::crc::crc32;
use crate::error::SpoolError;

const MAGIC: &[u8; 8] = b"SYSPOOL1";
const STATE_MAGIC: &[u8; 4] = b"SPST";
const STATE_BYTES: usize = 48;
const STATE_FILE: &str = "state";
const STATE_TEMP: &str = "state.tmp";
const LOCK_FILE: &str = "lock";
const FLUSH_THRESHOLD: usize = 16 * 1024;
const READ_BUFFER: usize = 32 * 1024;
const FRAME_CEILING: u64 = 16 * 1024 * 1024;

fn to_u64(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

fn segment_path(dir: &Path, first_id: u64) -> PathBuf {
    dir.join(format!("seg-{first_id:020}.log"))
}

fn parse_segment_name(name: &str) -> Option<u64> {
    name.strip_prefix("seg-")?.strip_suffix(".log")?.parse().ok()
}

fn le_u64(bytes: &[u8]) -> u64 {
    let mut raw = [0_u8; 8];
    raw.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(raw)
}

fn le_u32(bytes: &[u8]) -> u32 {
    let mut raw = [0_u8; 4];
    raw.copy_from_slice(&bytes[..4]);
    u32::from_le_bytes(raw)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    pub at_ms: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    pub pending_records: u64,
    pub pending_bytes: u64,
    pub disk_bytes: u64,
    pub segments: u64,
    pub dropped_records: u64,
    pub dropped_bytes: u64,
    pub corrupt_records: u64,
    pub oldest_pending_ms: u64,
}

#[derive(Debug, Clone)]
struct Segment {
    first_id: u64,
    records: u64,
    bytes: u64,
}

impl Segment {
    fn end_id(&self) -> u64 {
        self.first_id + self.records
    }
}

enum Frame {
    Record { at_ms: u64 },
    End,
    Corrupt,
}

fn fill<R: Read>(reader: &mut R, buffer: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buffer.len() {
        match reader.read(&mut buffer[got..]) {
            Ok(0) => break,
            Ok(read) => got += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(got)
}

fn read_frame<R: Read>(
    reader: &mut R,
    remaining: &mut u64,
    payload: &mut Vec<u8>,
) -> io::Result<Frame> {
    if *remaining == 0 {
        return Ok(Frame::End);
    }
    if *remaining < FRAME_HEADER_BYTES {
        return Ok(Frame::Corrupt);
    }
    let mut header = [0_u8; 16];
    if fill(reader, &mut header)? < header.len() {
        return Ok(Frame::Corrupt);
    }
    let len = u64::from(le_u32(&header[0..4]));
    let crc = le_u32(&header[4..8]);
    if len > FRAME_CEILING || FRAME_HEADER_BYTES + len > *remaining {
        return Ok(Frame::Corrupt);
    }
    payload.clear();
    payload.resize(usize::try_from(len).unwrap_or(0), 0);
    if fill(reader, payload)? < payload.len() {
        return Ok(Frame::Corrupt);
    }
    if crc32(&[&header[8..16], payload]) != crc {
        return Ok(Frame::Corrupt);
    }
    *remaining -= FRAME_HEADER_BYTES + len;
    Ok(Frame::Record { at_ms: le_u64(&header[8..16]) })
}

fn encode_frame(buffer: &mut Vec<u8>, at_ms: u64, payload: &[u8]) {
    let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let at = at_ms.to_le_bytes();
    buffer.extend_from_slice(&len.to_le_bytes());
    buffer.extend_from_slice(&crc32(&[&at, payload]).to_le_bytes());
    buffer.extend_from_slice(&at);
    buffer.extend_from_slice(payload);
}

struct Scan {
    records: u64,
    valid_bytes: u64,
    clean: bool,
}

fn scan_segment(path: &Path, first_id: u64) -> io::Result<Option<Scan>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut header = [0_u8; 16];
    if fill(&mut file, &mut header)? < header.len()
        || &header[..8] != MAGIC
        || le_u64(&header[8..16]) != first_id
    {
        return Ok(None);
    }
    let mut reader = BufReader::with_capacity(READ_BUFFER, file);
    let mut payload = Vec::new();
    let mut remaining = length - SEGMENT_HEADER_BYTES;
    let mut scan = Scan { records: 0, valid_bytes: SEGMENT_HEADER_BYTES, clean: true };
    loop {
        let before = remaining;
        match read_frame(&mut reader, &mut remaining, &mut payload)? {
            Frame::Record { .. } => {
                scan.records += 1;
                scan.valid_bytes += before - remaining;
            }
            Frame::End => return Ok(Some(scan)),
            Frame::Corrupt => {
                scan.clean = false;
                return Ok(Some(scan));
            }
        }
    }
}

fn skip_records(path: &Path, offset: u64, count: u64) -> io::Result<u64> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::with_capacity(READ_BUFFER, file);
    let mut position = offset;
    for _ in 0..count {
        let mut header = [0_u8; 16];
        if fill(&mut reader, &mut header)? < header.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let len = i64::from(le_u32(&header[0..4]));
        reader.seek_relative(len)?;
        position += FRAME_HEADER_BYTES + u64::try_from(len).unwrap_or(0);
    }
    Ok(position)
}

fn read_at_ms(path: &Path, offset: u64) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut header = [0_u8; 16];
    (fill(&mut file, &mut header).ok()? == header.len()).then(|| le_u64(&header[8..16]))
}

#[derive(Debug, Clone, Copy, Default)]
struct State {
    head_id: u64,
    next_id: u64,
    dropped_records: u64,
    dropped_bytes: u64,
    corrupt_records: u64,
}

impl State {
    fn encode(&self) -> [u8; STATE_BYTES] {
        let mut out = [0_u8; STATE_BYTES];
        out[..4].copy_from_slice(STATE_MAGIC);
        let fields = [
            self.head_id,
            self.next_id,
            self.dropped_records,
            self.dropped_bytes,
            self.corrupt_records,
        ];
        for (index, value) in fields.iter().enumerate() {
            let start = 4 + index * 8;
            out[start..start + 8].copy_from_slice(&value.to_le_bytes());
        }
        let crc = crc32(&[&out[..STATE_BYTES - 4]]);
        out[STATE_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != STATE_BYTES || &bytes[..4] != STATE_MAGIC {
            return None;
        }
        if crc32(&[&bytes[..STATE_BYTES - 4]]) != le_u32(&bytes[STATE_BYTES - 4..]) {
            return None;
        }
        let field = |index: usize| le_u64(&bytes[4 + index * 8..]);
        Some(Self {
            head_id: field(0),
            next_id: field(1),
            dropped_records: field(2),
            dropped_bytes: field(3),
            corrupt_records: field(4),
        })
    }
}

#[derive(Debug)]
pub struct Spool {
    config: SpoolConfig,
    _lock: File,
    segments: VecDeque<Segment>,
    writer: Option<File>,
    buffer: Vec<u8>,
    buffered_records: u64,
    head_id: u64,
    head_offset: u64,
    next_id: u64,
    disk_bytes: u64,
    total_records: u64,
    dropped_records: u64,
    dropped_bytes: u64,
    corrupt_records: u64,
    oldest_at_ms: u64,
}

impl Spool {
    pub fn open(config: SpoolConfig) -> Result<Self, SpoolError> {
        config.validate()?;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&config.dir)?;
        fs::set_permissions(&config.dir, fs::Permissions::from_mode(0o700))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(config.dir.join(LOCK_FILE))?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive).map_err(|errno| {
            if errno == Errno::WOULDBLOCK {
                SpoolError::Locked
            } else {
                io::Error::from(errno).into()
            }
        })?;
        let state =
            fs::read(config.dir.join(STATE_FILE)).ok().and_then(|bytes| State::decode(&bytes));
        let mut spool = Self {
            config,
            _lock: lock,
            segments: VecDeque::new(),
            writer: None,
            buffer: Vec::new(),
            buffered_records: 0,
            head_id: 0,
            head_offset: SEGMENT_HEADER_BYTES,
            next_id: 0,
            disk_bytes: 0,
            total_records: 0,
            dropped_records: state.map_or(0, |state| state.dropped_records),
            dropped_bytes: state.map_or(0, |state| state.dropped_bytes),
            corrupt_records: state.map_or(0, |state| state.corrupt_records),
            oldest_at_ms: 0,
        };
        spool.recover(state)?;
        spool.persist()?;
        Ok(spool)
    }

    fn recover(&mut self, state: Option<State>) -> Result<(), SpoolError> {
        let mut found: Vec<u64> = fs::read_dir(&self.config.dir)?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str().and_then(parse_segment_name))
            .collect();
        found.sort_unstable();
        let mut scanned = Vec::new();
        for first_id in found {
            let path = segment_path(&self.config.dir, first_id);
            match scan_segment(&path, first_id)? {
                Some(scan) => scanned.push((first_id, scan)),
                None => fs::remove_file(&path)?,
            }
        }
        let state_next = state.map_or(0, |state| state.next_id);
        for index in 0..scanned.len() {
            let (first_id, ref scan) = scanned[index];
            let path = segment_path(&self.config.dir, first_id);
            if !scan.clean {
                OpenOptions::new().write(true).open(&path)?.set_len(scan.valid_bytes)?;
                let end = first_id + scan.records;
                let extent_end = scanned.get(index + 1).map_or(state_next, |next| next.0);
                self.corrupt_records += extent_end.saturating_sub(end);
            }
            if scan.records == 0 {
                fs::remove_file(&path)?;
                continue;
            }
            self.disk_bytes += scan.valid_bytes;
            self.total_records += scan.records;
            self.segments.push_back(Segment {
                first_id,
                records: scan.records,
                bytes: scan.valid_bytes,
            });
        }
        let computed = self.segments.back().map_or(0, Segment::end_id);
        self.next_id = computed.max(state_next);
        let first = self.segments.front().map_or(self.next_id, |segment| segment.first_id);
        self.head_id = state.map_or(first, |state| state.head_id).clamp(first, self.next_id);
        self.settle_head()?;
        self.refresh_oldest();
        Ok(())
    }

    fn settle_head(&mut self) -> Result<(), SpoolError> {
        while let Some(first) = self.segments.front().cloned() {
            if self.head_id >= first.end_id() && self.segments.len() > 1 {
                self.remove_front()?;
                continue;
            }
            self.head_id = self.head_id.max(first.first_id);
            let skip = (self.head_id - first.first_id).min(first.records);
            let path = segment_path(&self.config.dir, first.first_id);
            if let Ok(offset) = skip_records(&path, SEGMENT_HEADER_BYTES, skip) {
                self.head_offset = offset;
            } else {
                self.head_id = first.end_id();
                self.head_offset = first.bytes;
            }
            return Ok(());
        }
        self.head_id = self.next_id;
        self.head_offset = SEGMENT_HEADER_BYTES;
        Ok(())
    }

    fn remove_front(&mut self) -> Result<(), SpoolError> {
        let Some(segment) = self.segments.pop_front() else {
            return Ok(());
        };
        self.disk_bytes -= segment.bytes;
        self.total_records -= segment.records;
        match fs::remove_file(segment_path(&self.config.dir, segment.first_id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.head_id = self.head_id.max(segment.end_id());
        self.head_offset = SEGMENT_HEADER_BYTES;
        if let Some(next) = self.segments.front() {
            self.head_id = self.head_id.max(next.first_id);
        }
        Ok(())
    }

    fn consumed_in_head(&self) -> u64 {
        self.segments
            .front()
            .map_or(0, |first| self.head_id.saturating_sub(first.first_id).min(first.records))
    }

    fn pending_records(&self) -> u64 {
        self.total_records.saturating_sub(self.consumed_in_head())
    }

    #[must_use]
    pub fn stats(&self) -> Stats {
        let headers = SEGMENT_HEADER_BYTES * to_u64(self.segments.len());
        let consumed = self.head_offset.saturating_sub(SEGMENT_HEADER_BYTES);
        Stats {
            pending_records: self.pending_records(),
            pending_bytes: self.disk_bytes.saturating_sub(headers).saturating_sub(consumed),
            disk_bytes: self.disk_bytes,
            segments: to_u64(self.segments.len()),
            dropped_records: self.dropped_records,
            dropped_bytes: self.dropped_bytes,
            corrupt_records: self.corrupt_records,
            oldest_pending_ms: if self.pending_records() == 0 { 0 } else { self.oldest_at_ms },
        }
    }

    pub fn append(&mut self, at_ms: u64, payload: &[u8]) -> Result<u64, SpoolError> {
        if payload.len() > usize::try_from(self.config.max_record_bytes).unwrap_or(usize::MAX) {
            return Err(SpoolError::TooLarge {
                len: payload.len(),
                max: self.config.max_record_bytes,
            });
        }
        let frame_len = FRAME_HEADER_BYTES + to_u64(payload.len());
        let rotate = self.segments.back().is_none_or(|last| {
            last.end_id() != self.next_id
                || last.bytes + frame_len > self.config.segment_bytes
                || last.records >= self.config.segment_records()
        });
        if rotate {
            self.rotate()?;
        }
        while self.segments.len() > 1
            && (self.disk_bytes + frame_len > self.config.max_bytes
                || self.total_records >= self.config.max_records)
        {
            self.drop_oldest()?;
        }
        let was_empty = self.pending_records() == 0;
        encode_frame(&mut self.buffer, at_ms, payload);
        self.buffered_records += 1;
        let id = self.next_id;
        self.next_id += 1;
        self.disk_bytes += frame_len;
        self.total_records += 1;
        if let Some(last) = self.segments.back_mut() {
            last.records += 1;
            last.bytes += frame_len;
        }
        if was_empty {
            self.oldest_at_ms = at_ms;
        }
        if self.buffer.len() >= FLUSH_THRESHOLD {
            self.flush()?;
        }
        Ok(id)
    }

    pub fn flush(&mut self) -> Result<(), SpoolError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let outcome = self.write_buffer();
        if let Err(error) = outcome {
            self.discard_buffer();
            return Err(error.into());
        }
        self.buffer.clear();
        self.buffered_records = 0;
        Ok(())
    }

    fn write_buffer(&mut self) -> io::Result<()> {
        let Some(last) = self.segments.back() else {
            return Err(io::ErrorKind::NotFound.into());
        };
        if self.writer.is_none() {
            let path = segment_path(&self.config.dir, last.first_id);
            self.writer = Some(OpenOptions::new().append(true).open(path)?);
        }
        let flushed = last.bytes - to_u64(self.buffer.len());
        let Some(writer) = self.writer.as_mut() else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let written = writer.write_all(&self.buffer);
        if written.is_err() {
            let _ = writer.set_len(flushed);
        }
        written
    }

    fn discard_buffer(&mut self) {
        let lost_bytes = to_u64(self.buffer.len());
        if let Some(last) = self.segments.back_mut() {
            last.records -= self.buffered_records;
            last.bytes -= lost_bytes;
        }
        self.disk_bytes -= lost_bytes;
        self.total_records -= self.buffered_records;
        self.dropped_records += self.buffered_records;
        self.dropped_bytes += lost_bytes;
        self.buffer.clear();
        self.buffered_records = 0;
        self.writer = None;
    }

    fn rotate(&mut self) -> Result<(), SpoolError> {
        self.flush()?;
        self.writer = None;
        let first_id = self.next_id;
        let path = segment_path(&self.config.dir, first_id);
        let mut file =
            OpenOptions::new().create(true).truncate(true).write(true).mode(0o600).open(path)?;
        let mut header = [0_u8; 16];
        header[..8].copy_from_slice(MAGIC);
        header[8..].copy_from_slice(&first_id.to_le_bytes());
        file.write_all(&header)?;
        self.segments.push_back(Segment { first_id, records: 0, bytes: SEGMENT_HEADER_BYTES });
        self.disk_bytes += SEGMENT_HEADER_BYTES;
        if self.segments.len() == 1 {
            self.head_id = first_id;
            self.head_offset = SEGMENT_HEADER_BYTES;
        }
        Ok(())
    }

    fn drop_oldest(&mut self) -> Result<(), SpoolError> {
        let Some(oldest) = self.segments.front().cloned() else {
            return Ok(());
        };
        let head = self.head_id.max(oldest.first_id);
        self.dropped_records += oldest.end_id().saturating_sub(head);
        self.dropped_bytes += oldest.bytes.saturating_sub(self.head_offset);
        self.remove_front()?;
        self.refresh_oldest();
        self.persist()
    }

    pub fn peek(&mut self, max_records: usize, max_bytes: usize) -> Result<Vec<Entry>, SpoolError> {
        self.flush()?;
        let mut out = Vec::new();
        let mut bytes = 0_usize;
        let mut payload = Vec::new();
        let mut index = 0_usize;
        while out.len() < max_records && index < self.segments.len() {
            let segment = self.segments[index].clone();
            let (mut id, mut offset) = if index == 0 {
                (self.head_id, self.head_offset)
            } else {
                (segment.first_id, SEGMENT_HEADER_BYTES)
            };
            if id >= segment.end_id() {
                index += 1;
                continue;
            }
            let mut file = File::open(segment_path(&self.config.dir, segment.first_id))?;
            file.seek(SeekFrom::Start(offset))?;
            let mut reader = BufReader::with_capacity(READ_BUFFER, file);
            let mut remaining = segment.bytes - offset;
            let mut damaged = false;
            while out.len() < max_records && id < segment.end_id() {
                match read_frame(&mut reader, &mut remaining, &mut payload)? {
                    Frame::Record { at_ms } => {
                        if !out.is_empty() && bytes + payload.len() > max_bytes {
                            return Ok(out);
                        }
                        bytes += payload.len();
                        out.push(Entry { id, at_ms, payload: payload.clone() });
                        offset += FRAME_HEADER_BYTES + to_u64(payload.len());
                        id += 1;
                    }
                    Frame::End | Frame::Corrupt => {
                        damaged = true;
                        break;
                    }
                }
            }
            if damaged && self.cut_segment(index, id, offset)? {
                continue;
            }
            index += 1;
        }
        Ok(out)
    }

    fn cut_segment(
        &mut self,
        index: usize,
        at_id: u64,
        valid_offset: u64,
    ) -> Result<bool, SpoolError> {
        let Some(segment) = self.segments.get(index).cloned() else {
            return Ok(false);
        };
        let lost = segment.end_id().saturating_sub(at_id);
        self.corrupt_records += lost;
        self.total_records -= lost;
        self.disk_bytes -= segment.bytes - valid_offset;
        if let Some(entry) = self.segments.get_mut(index) {
            entry.records = at_id - entry.first_id;
            entry.bytes = valid_offset;
        }
        self.writer = None;
        OpenOptions::new()
            .write(true)
            .open(segment_path(&self.config.dir, segment.first_id))?
            .set_len(valid_offset)?;
        let emptied = at_id == segment.first_id;
        let removable = emptied && index + 1 < self.segments.len();
        if removable {
            if index == 0 {
                self.remove_front()?;
            } else if let Some(gone) = self.segments.remove(index) {
                self.disk_bytes -= gone.bytes;
                match fs::remove_file(segment_path(&self.config.dir, gone.first_id)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        self.refresh_oldest();
        self.persist()?;
        Ok(removable)
    }

    pub fn commit_through(&mut self, id: u64) -> Result<(), SpoolError> {
        let target = id.saturating_add(1).min(self.next_id);
        if target <= self.head_id {
            return Ok(());
        }
        self.flush()?;
        while self.head_id < target {
            let Some(first) = self.segments.front().cloned() else {
                self.head_id = target;
                break;
            };
            if self.head_id < first.first_id {
                self.head_id = first.first_id;
                self.head_offset = SEGMENT_HEADER_BYTES;
                continue;
            }
            if self.head_id >= first.end_id() {
                if self.segments.len() > 1 {
                    self.remove_front()?;
                    continue;
                }
                break;
            }
            let step = target.min(first.end_id()) - self.head_id;
            let path = segment_path(&self.config.dir, first.first_id);
            if let Ok(offset) = skip_records(&path, self.head_offset, step) {
                self.head_offset = offset;
                self.head_id += step;
            } else {
                self.head_id = first.end_id();
                self.head_offset = first.bytes;
            }
            if self.head_id >= first.end_id() && self.segments.len() > 1 {
                self.remove_front()?;
            }
        }
        self.refresh_oldest();
        self.persist()
    }

    fn refresh_oldest(&mut self) {
        self.oldest_at_ms = 0;
        if self.pending_records() == 0 {
            return;
        }
        if let Some(first) = self.segments.front() {
            let path = segment_path(&self.config.dir, first.first_id);
            self.oldest_at_ms = read_at_ms(&path, self.head_offset).unwrap_or(0);
        }
    }

    fn persist(&self) -> Result<(), SpoolError> {
        let state = State {
            head_id: self.head_id,
            next_id: self.next_id,
            dropped_records: self.dropped_records,
            dropped_bytes: self.dropped_bytes,
            corrupt_records: self.corrupt_records,
        };
        let temporary = self.config.dir.join(STATE_TEMP);
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&state.encode())?;
        drop(file);
        fs::rename(&temporary, self.config.dir.join(STATE_FILE))?;
        Ok(())
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = self.flush();
        let _ = self.persist();
    }
}
