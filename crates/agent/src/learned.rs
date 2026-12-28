use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_observers::{
    CalibrationReport, CalibrationState, LEARNED_SCHEMA, LearnedEntry, MAX_LEARNED_ENTRIES,
    Restored,
};
use sysora_telemetry::Timestamp;

use crate::{CalibrationMode, ModelsConfig};

pub const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;
pub const SAVE_EVERY: Duration = Duration::from_secs(600);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateFile {
    schema: u32,
    saved_at: Timestamp,
    entries: Vec<LearnedEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StateFileStatus {
    Disabled,
    Missing,
    Loaded { entries: usize, saved_at: Timestamp },
    Ignored { reason: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationStatus {
    pub mode: CalibrationMode,
    pub file: StateFileStatus,
    pub ignored_entries: u64,
    pub saves: u64,
    pub last_error: Option<String>,
    pub outputs: Vec<CalibrationReport>,
}

impl CalibrationStatus {
    pub fn summary(&self) -> String {
        let warming: Vec<f64> = self
            .outputs
            .iter()
            .filter(|output| output.state == CalibrationState::Warming)
            .map(|output| output.progress)
            .collect();
        let learned = self.outputs.len() - warming.len();
        let mut parts = vec![format!("host, {learned} learned, {} warming", warming.len())];
        if let Some(slowest) = warming.iter().copied().reduce(f64::min) {
            parts.push(format!("the slowest at {:.0}%, findings held back", slowest * 100.0));
        }
        if self.ignored_entries > 0 {
            parts.push(format!("{} saved entries ignored", self.ignored_entries));
        }
        parts.join(", ")
    }
}

#[derive(Debug)]
pub(crate) struct Persistence {
    path: Option<PathBuf>,
    mode: CalibrationMode,
    file: StateFileStatus,
    ignored: u64,
    saves: u64,
    last_error: Option<String>,
    last_save: Option<Timestamp>,
}

impl Persistence {
    pub(crate) fn start(config: &ModelsConfig, replaying: bool) -> (Self, Vec<LearnedEntry>) {
        let hosted = config.calibration == CalibrationMode::Host && !replaying;
        let mut persistence = Self {
            path: hosted.then(|| config.state.clone()),
            mode: config.calibration,
            file: StateFileStatus::Disabled,
            ignored: 0,
            saves: 0,
            last_error: None,
            last_save: None,
        };
        let Some(path) = persistence.path.clone() else {
            return (persistence, Vec::new());
        };
        let (file, entries) = read(&path);
        if matches!(file, StateFileStatus::Ignored { .. }) {
            persistence.ignored += 1;
        }
        persistence.file = file;
        (persistence, entries)
    }

    pub(crate) fn reconfigure(&mut self, config: &ModelsConfig, replaying: bool) {
        let hosted = config.calibration == CalibrationMode::Host && !replaying;
        self.path = hosted.then(|| config.state.clone());
        self.mode = config.calibration;
        if !hosted {
            self.file = StateFileStatus::Disabled;
        }
    }

    pub(crate) fn note(&mut self, restored: Restored) {
        self.ignored = self.ignored.saturating_add(restored.ignored() as u64);
    }

    pub(crate) fn hosts(&self) -> bool {
        self.mode == CalibrationMode::Host
    }

    pub(crate) fn save_if_due(
        &mut self,
        at: Timestamp,
        entries: impl FnOnce() -> Vec<LearnedEntry>,
    ) {
        let due = self.last_save.is_none_or(|last| at.duration_since(last) >= SAVE_EVERY);
        if due && self.path.is_some() {
            self.save(at, entries());
        }
    }

    pub(crate) fn save(&mut self, at: Timestamp, entries: Vec<LearnedEntry>) {
        let Some(path) = &self.path else { return };
        if entries.is_empty() {
            return;
        }
        self.last_save = Some(at);
        match write(path, at, entries) {
            Ok(()) => {
                self.saves += 1;
                self.last_error = None;
            }
            Err(error) => self.last_error = Some(error.to_string()),
        }
    }

    pub(crate) fn status(&self, outputs: Vec<CalibrationReport>) -> Option<CalibrationStatus> {
        self.hosts().then(|| CalibrationStatus {
            mode: self.mode,
            file: self.file.clone(),
            ignored_entries: self.ignored,
            saves: self.saves,
            last_error: self.last_error.clone(),
            outputs,
        })
    }
}

fn read(path: &Path) -> (StateFileStatus, Vec<LearnedEntry>) {
    let ignored = |reason: String| (StateFileStatus::Ignored { reason }, Vec::new());
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (StateFileStatus::Missing, Vec::new());
        }
        Err(error) => return ignored(format!("it cannot be read: {error}")),
    };
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_STATE_BYTES + 1).read_to_end(&mut bytes) {
        return ignored(format!("it cannot be read: {error}"));
    }
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return ignored(format!("it is larger than {MAX_STATE_BYTES} bytes"));
    }
    let state: StateFile = match serde_json::from_slice(&bytes) {
        Ok(state) => state,
        Err(error) => return ignored(format!("it is damaged: {error}")),
    };
    if state.schema != LEARNED_SCHEMA {
        return ignored(format!(
            "it has schema {}, this agent reads {LEARNED_SCHEMA}",
            state.schema
        ));
    }
    if state.entries.len() > MAX_LEARNED_ENTRIES {
        return ignored(format!("it holds more than {MAX_LEARNED_ENTRIES} entries"));
    }
    (
        StateFileStatus::Loaded { entries: state.entries.len(), saved_at: state.saved_at },
        state.entries,
    )
}

fn write(path: &Path, at: Timestamp, entries: Vec<LearnedEntry>) -> io::Result<()> {
    let mut entries = entries;
    entries.truncate(MAX_LEARNED_ENTRIES);
    let state = StateFile { schema: LEARNED_SCHEMA, saved_at: at, entries };
    let bytes = serde_json::to_vec(&state).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_STATE_BYTES {
        return Err(io::Error::other(format!("the state would take {} bytes", bytes.len())));
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use sysora_observers::{LearnedEntry, Restored};
    use sysora_telemetry::Timestamp;

    use super::{MAX_STATE_BYTES, Persistence, SAVE_EVERY, StateFileStatus, read, write};
    use crate::{CalibrationMode, ModelsConfig};

    fn entry(key: &str) -> LearnedEntry {
        LearnedEntry {
            key: key.to_owned(),
            warmup_ms: 600_000,
            quantile: 0.99,
            progress_ms: 600_000,
            observations: 60,
            learned: Some(0.42),
            chunks: Vec::new(),
        }
    }

    fn config(path: &std::path::Path) -> ModelsConfig {
        ModelsConfig {
            calibration: CalibrationMode::Host,
            state: path.to_path_buf(),
            ..ModelsConfig::default()
        }
    }

    #[test]
    fn a_state_file_round_trips_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        write(&path, Timestamp::from_unix_millis(5), vec![entry("abc:")]).unwrap();
        let (status, entries) = read(&path);
        assert_eq!(
            status,
            StateFileStatus::Loaded { entries: 1, saved_at: Timestamp::from_unix_millis(5) }
        );
        assert_eq!(entries, vec![entry("abc:")]);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn the_file_holds_only_keys_and_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        write(&path, Timestamp::from_unix_millis(5), vec![entry("0123abcd:burst")]).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let host = fs::read_to_string("/etc/hostname").unwrap_or_default();
        if !host.trim().is_empty() {
            assert!(!text.contains(host.trim()));
        }
        assert!(text.contains("0123abcd:burst"));
    }

    #[test]
    fn a_missing_file_is_reported_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(&dir.path().join("none.json")).0, StateFileStatus::Missing);
    }

    #[test]
    fn damaged_oversized_or_foreign_files_are_ignored_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("damaged", b"{not json".to_vec()),
            ("empty", Vec::new()),
            ("schema", br#"{"schema":99,"saved_at":1,"entries":[]}"#.to_vec()),
            ("unknown key", br#"{"schema":1,"saved_at":1,"entries":[],"x":1}"#.to_vec()),
            ("oversized", vec![b' '; usize::try_from(MAX_STATE_BYTES).unwrap() + 10]),
        ];
        for (name, bytes) in cases {
            fs::write(&path, bytes).unwrap();
            let (persistence, entries) = Persistence::start(&config(&path), false);
            assert_eq!(entries.len(), 0, "{name}");
            assert!(matches!(persistence.file, StateFileStatus::Ignored { .. }), "{name}");
            assert_eq!(persistence.ignored, 1, "{name}");
        }
    }

    #[test]
    fn too_many_entries_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let entries: Vec<String> = (0..300)
            .map(|index| serde_json::to_string(&entry(&format!("k{index}:"))).unwrap())
            .collect();
        fs::write(
            &path,
            format!(r#"{{"schema":1,"saved_at":1,"entries":[{}]}}"#, entries.join(",")),
        )
        .unwrap();
        assert!(matches!(read(&path).0, StateFileStatus::Ignored { .. }));
    }

    #[test]
    fn saves_are_spaced_and_a_failure_is_recorded_without_stopping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let (mut persistence, _) = Persistence::start(&config(&path), false);
        let t0 = Timestamp::from_unix_millis(1_000_000);
        persistence.save_if_due(t0, || vec![entry("a:")]);
        persistence.save_if_due(t0.saturating_add(Duration::from_secs(5)), || vec![entry("b:")]);
        assert_eq!(persistence.saves, 1);
        persistence.save_if_due(t0.saturating_add(SAVE_EVERY), || vec![entry("c:")]);
        assert_eq!(persistence.saves, 2);
        let blocked = dir.path().join("missing-dir").join("state.json");
        let (mut failing, _) = Persistence::start(&config(&blocked), false);
        failing.save(t0, vec![entry("a:")]);
        assert_eq!(failing.saves, 0);
        assert!(failing.last_error.is_some());
    }

    #[test]
    fn pack_mode_and_replays_never_touch_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let pack = ModelsConfig { state: path.clone(), ..ModelsConfig::default() };
        let (mut persistence, entries) = Persistence::start(&pack, false);
        persistence.save(Timestamp::from_unix_millis(1), vec![entry("a:")]);
        assert_eq!(entries.len(), 0);
        assert!(persistence.status(Vec::new()).is_none());
        let (mut replay, _) = Persistence::start(&config(&path), true);
        replay.save(Timestamp::from_unix_millis(1), vec![entry("a:")]);
        assert!(!path.exists());
    }

    #[test]
    fn what_was_not_restored_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut persistence, _) = Persistence::start(&config(&dir.path().join("s.json")), false);
        persistence.note(Restored { restored: 2, settings_changed: 1, invalid: 1, unmatched: 3 });
        assert_eq!(persistence.ignored, 5);
    }
}
