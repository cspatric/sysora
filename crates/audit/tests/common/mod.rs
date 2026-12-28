#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use sysora_audit::{
    Actor, AuditConfig, Digest, Event, Excerpt, Key, Receipt, SyncMode, ToolOutcome, Writer,
};
use sysora_telemetry::Timestamp;

pub fn small_config() -> AuditConfig {
    AuditConfig { segment_bytes: 4096, retain_segments: None, sync: SyncMode::Never }
}

pub fn event(index: usize) -> Event {
    Event::ToolExecuted {
        session: format!("session-{}", index % 3),
        call: format!("call-{index}"),
        tool: "evidence.series".to_owned(),
        outcome: ToolOutcome::Succeeded,
        result: Some(Digest::of(format!("result-{index}").as_bytes())),
        evidence: vec![format!("series:{index}"), format!("incident:{}", index * 7)],
        duration_ms: u64::try_from(index).unwrap_or(0) * 3 + 1,
        excerpt: Some(Excerpt::of(
            &format!(
                "entry number {index} observed pressure rising on the unit under test, with a long enough sentence to give each record some bulk in the segment file"
            ),
            256,
        )),
    }
}

pub struct Fixture {
    pub base: tempfile::TempDir,
    pub dir: PathBuf,
    pub key: Key,
    pub receipts: Vec<Receipt>,
}

pub fn build(appended: usize) -> Fixture {
    build_with(appended, &small_config())
}

pub fn build_with(appended: usize, config: &AuditConfig) -> Fixture {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("audit");
    let (mut writer, key) = Writer::initialize(
        &dir,
        config,
        Timestamp::from_unix_millis(1_000),
        &Actor::system("test"),
    )
    .unwrap();
    let mut receipts = Vec::new();
    for index in 0..appended {
        let at = Timestamp::from_unix_millis(2_000 + u64::try_from(index).unwrap());
        receipts.push(writer.append(at, &Actor::agent("agent-1"), &event(index)).unwrap());
    }
    drop(writer);
    Fixture { base, dir, key, receipts }
}

pub fn segment_path(dir: &Path, number: u32) -> PathBuf {
    dir.join(format!("segment-{number:06}.jsonl"))
}

pub fn segment_numbers(dir: &Path) -> Vec<u32> {
    let mut numbers: Vec<u32> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.strip_prefix("segment-")?.strip_suffix(".jsonl")?.parse().ok()
        })
        .collect();
    numbers.sort_unstable();
    numbers
}

pub type Segments = Vec<(u32, Vec<Vec<u8>>)>;

pub fn read_segments(dir: &Path) -> Segments {
    segment_numbers(dir)
        .into_iter()
        .map(|number| {
            let bytes = fs::read(segment_path(dir, number)).unwrap();
            let lines = bytes.split_inclusive(|byte| *byte == b'\n').map(<[u8]>::to_vec).collect();
            (number, lines)
        })
        .collect()
}

pub fn write_segments(dir: &Path, segments: &Segments) {
    for number in segment_numbers(dir) {
        fs::remove_file(segment_path(dir, number)).unwrap();
    }
    for (number, lines) in segments {
        fs::write(segment_path(dir, *number), lines.concat()).unwrap();
    }
}

pub fn copy_of(fixture: &Fixture) -> (tempfile::TempDir, PathBuf) {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("audit");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o750)).unwrap();
    for entry in fs::read_dir(&fixture.dir).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
    }
    (base, dir)
}

pub fn seeds() -> u64 {
    std::env::var("SYSORA_ROBUSTNESS_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(200)
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }
}
