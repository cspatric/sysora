use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_cloud::Environment;
use sysora_collectors::{CollectorHealth, CollectorStatus, CostClass, Pause};
use sysora_event_engine::SeriesStore;
use sysora_observers::{Incident, ObserverStats};
use sysora_telemetry::{CapabilityReport, CapabilityState, Reason, Timestamp};

use sysora_redact::SamplingSnapshot;

use crate::{
    CalibrationStatus, Change, GovernorReport, HistoryStatus, ModelsStatus, PrivacyStatus,
    RecorderStatus, ReloadStatus, SinkFlow, SinkStatus, StageReport, StatusError, TickReport,
};

const STALE_AFTER_INTERVALS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectorState {
    Healthy,
    Degraded,
    Unavailable,
}

impl From<CollectorHealth> for CollectorState {
    fn from(health: CollectorHealth) -> Self {
        match health {
            CollectorHealth::Healthy => Self::Healthy,
            CollectorHealth::Degraded => Self::Degraded,
            CollectorHealth::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollectorReport {
    pub name: String,
    pub state: CollectorState,
    #[serde(default)]
    pub capability: Option<CapabilityState>,
    #[serde(default)]
    pub reason: Option<Reason>,
    pub runs: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
    pub last_duration: Duration,
    pub last_samples: usize,
}

impl From<&CollectorStatus> for CollectorReport {
    fn from(status: &CollectorStatus) -> Self {
        Self {
            name: status.name.to_owned(),
            state: status.health.into(),
            capability: Some(status.capability),
            reason: status.reason.clone(),
            runs: status.runs,
            failures: status.failures,
            consecutive_failures: status.consecutive_failures,
            last_error: status.last_error.clone(),
            last_duration: status.last_duration,
            last_samples: status.last_samples,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceSchedule {
    pub name: String,
    pub class: CostClass,
    pub every: u32,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub period: Duration,
    pub pause: Option<Pause>,
}

impl SourceSchedule {
    pub(crate) fn of(status: &CollectorStatus, interval: Duration) -> Self {
        Self {
            name: status.name.to_owned(),
            class: status.class,
            every: status.every,
            period: interval.saturating_mul(status.every),
            pause: status.pause.clone(),
        }
    }

    pub fn is_paused(&self) -> bool {
        self.pause.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measured {
    pub cpu: bool,
    pub memory: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shed {
    pub models: bool,
    pub tiers: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GovernorStatus {
    #[serde(flatten)]
    pub report: GovernorReport,
    pub measured: Measured,
    pub shed: Shed,
    pub recent: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapReport {
    pub cap: String,
    pub limit: u64,
    pub hits: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreReport {
    pub series: usize,
    pub rejected_by_series_limit: u64,
    pub rejected_not_finite: u64,
    pub rejected_out_of_order: u64,
}

impl StoreReport {
    pub(crate) fn of(store: &SeriesStore) -> Self {
        let totals = store.totals();
        Self {
            series: store.len(),
            rejected_by_series_limit: totals.rejected_by_series_limit,
            rejected_not_finite: totals.rejected_not_finite,
            rejected_out_of_order: totals.rejected_out_of_order,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Liveness {
    Alive,
    Stale,
    Stopped,
}

impl Liveness {
    pub fn is_alive(self) -> bool {
        self == Self::Alive
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusReport {
    pub version: String,
    pub running: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(with = "sysora_telemetry::duration::text")]
    pub interval: Duration,
    pub ticks: u64,
    pub environment: Environment,
    pub last_tick: Option<TickReport>,
    pub collectors: Vec<CollectorReport>,
    #[serde(default)]
    pub capabilities: Vec<CapabilityReport>,
    pub observers: Vec<ObserverStats>,
    pub models: ModelsStatus,
    pub sinks: Vec<SinkStatus>,
    #[serde(default)]
    pub recorder: Option<RecorderStatus>,
    pub store: StoreReport,
    pub incidents: Vec<Incident>,
    #[serde(default)]
    pub governor: Option<GovernorStatus>,
    #[serde(default)]
    pub schedule: Vec<SourceSchedule>,
    #[serde(default)]
    pub flow: Vec<SinkFlow>,
    #[serde(default)]
    pub stages: Vec<StageReport>,
    #[serde(default)]
    pub caps: Vec<CapReport>,
    #[serde(default)]
    pub stopped_reason: Option<String>,
    #[serde(default)]
    pub reload: Option<ReloadStatus>,
    #[serde(default)]
    pub history: Option<HistoryStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationStatus>,
    #[serde(default)]
    pub privacy: PrivacyStatus,
    #[serde(default)]
    pub sampling: SamplingSnapshot,
}

impl StatusReport {
    pub fn liveness(&self, now: Timestamp) -> Liveness {
        if !self.running {
            return Liveness::Stopped;
        }
        let age = now.duration_since(self.updated_at);
        if age > self.interval.saturating_mul(STALE_AFTER_INTERVALS) {
            Liveness::Stale
        } else {
            Liveness::Alive
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusFile {
    path: PathBuf,
}

impl StatusFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, report: &StatusReport) -> Result<(), StatusError> {
        let bytes = serde_json::to_vec_pretty(report)?;
        if let Some(parent) = self.path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| self.write_failure(source))?;
        }
        let temporary = self.temporary_path();
        let mut file = File::create(&temporary).map_err(|source| self.write_failure(source))?;
        file.write_all(&bytes).map_err(|source| self.write_failure(source))?;
        fs::rename(&temporary, &self.path).map_err(|source| self.write_failure(source))
    }

    pub fn read(&self) -> Result<StatusReport, StatusError> {
        let bytes = fs::read(&self.path)
            .map_err(|source| StatusError::Read { path: self.path.clone(), source })?;
        serde_json::from_slice(&bytes)
            .map_err(|source| StatusError::Decode { path: self.path.clone(), source })
    }

    fn write_failure(&self, source: io::Error) -> StatusError {
        StatusError::Write { path: self.path.clone(), source }
    }

    fn temporary_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".tmp");
        PathBuf::from(name)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use sysora_cloud::Environment;
    use sysora_models::LoadSummary;
    use sysora_observers::ObserverStats;
    use sysora_redact::SamplingSnapshot;
    use sysora_telemetry::{CapabilityState, Timestamp};

    use crate::PrivacyStatus;

    use super::{CollectorReport, CollectorState, Liveness, StatusFile, StatusReport, StoreReport};
    use crate::{ModelsStatus, SinkStatus, StatusError, TickReport};

    fn report(running: bool, updated_seconds: u64) -> StatusReport {
        StatusReport {
            version: "0.1.0".to_owned(),
            running,
            pid: Some(4242),
            started_at: Timestamp::from_unix_millis(0),
            updated_at: Timestamp::from_unix_millis(updated_seconds * 1_000),
            interval: Duration::from_secs(10),
            ticks: 4,
            environment: Environment::default(),
            last_tick: Some(TickReport {
                at: Timestamp::from_unix_millis(40_000),
                samples: 90,
                findings: 1,
                incident_events: 1,
                collector_errors: 0,
                discontinuities: 0,
                observer_faults: 0,
                sink_errors: 0,
                duration: Duration::from_millis(12),
            }),
            collectors: vec![CollectorReport {
                name: "memory".to_owned(),
                state: CollectorState::Healthy,
                capability: Some(CapabilityState::Available),
                reason: None,
                runs: 4,
                failures: 0,
                consecutive_failures: 0,
                last_error: None,
                last_duration: Duration::from_micros(300),
                last_samples: 6,
            }],
            capabilities: Vec::new(),
            observers: Vec::new(),
            models: ModelsStatus::Loaded(LoadSummary::default()),
            sinks: vec![SinkStatus { name: "stdout".to_owned(), failing: false, detail: None }],
            recorder: None,
            store: StoreReport { series: 80, ..StoreReport::default() },
            incidents: Vec::new(),
            governor: None,
            schedule: Vec::new(),
            flow: Vec::new(),
            stages: Vec::new(),
            caps: Vec::new(),
            stopped_reason: None,
            reload: None,
            history: None,
            calibration: None,
            privacy: PrivacyStatus::default(),
            sampling: SamplingSnapshot::default(),
        }
    }

    fn now(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    #[test]
    fn a_status_file_from_an_earlier_version_still_loads() {
        let mut current = report(true, 40);
        current.observers.push(ObserverStats {
            name: "threshold".to_owned(),
            runs: 4,
            findings: 0,
            faults: 0,
            evaluated: 3,
            insufficient: 1,
            unavailable: 0,
            last_duration_micros: 9,
            disabled: false,
            last_fault: None,
        });
        let mut value = serde_json::to_value(&current).unwrap();
        let object = |value: &mut serde_json::Value| value.as_object_mut().unwrap().clone();
        let mut root = object(&mut value);
        for key in ["capabilities", "pid", "governor", "schedule", "flow", "stages", "caps"] {
            root.remove(key);
        }
        root.remove("stopped_reason");
        root.remove("reload");
        root.remove("privacy");
        root.remove("sampling");
        let mut collectors = root["collectors"].clone();
        for key in ["capability", "reason"] {
            collectors[0].as_object_mut().unwrap().remove(key);
        }
        root.insert("collectors".to_owned(), collectors);
        let mut tick = root["last_tick"].clone();
        tick.as_object_mut().unwrap().remove("discontinuities");
        root.insert("last_tick".to_owned(), tick);
        let mut observers = root["observers"].clone();
        for key in ["evaluated", "insufficient", "unavailable"] {
            observers[0].as_object_mut().unwrap().remove(key);
        }
        root.insert("observers".to_owned(), observers);
        let parsed: StatusReport = serde_json::from_value(serde_json::Value::Object(root)).unwrap();
        assert_eq!(parsed.capabilities, []);
        assert_eq!(parsed.pid, None);
        assert_eq!(parsed.governor, None);
        assert_eq!(parsed.schedule, []);
        assert_eq!(parsed.flow, []);
        assert_eq!(parsed.stages, []);
        assert_eq!(parsed.caps, []);
        assert_eq!(parsed.stopped_reason, None);
        assert_eq!(parsed.privacy, PrivacyStatus::default());
        assert_eq!(parsed.sampling, SamplingSnapshot::default());
        assert_eq!(parsed.collectors[0].capability, None);
        assert_eq!(parsed.collectors[0].reason, None);
        assert_eq!(parsed.last_tick.map(|tick| tick.discontinuities), Some(0));
        assert_eq!(parsed.observers[0].evaluated, 0);
    }

    #[test]
    fn a_fresh_report_is_alive() {
        assert_eq!(report(true, 100).liveness(now(105)), Liveness::Alive);
        assert!(Liveness::Alive.is_alive());
    }

    #[test]
    fn a_report_older_than_three_intervals_is_stale() {
        assert_eq!(report(true, 100).liveness(now(130)), Liveness::Alive);
        assert_eq!(report(true, 100).liveness(now(131)), Liveness::Stale);
        assert!(!Liveness::Stale.is_alive());
    }

    #[test]
    fn a_stopped_agent_is_never_alive() {
        assert_eq!(report(false, 100).liveness(now(100)), Liveness::Stopped);
    }

    #[test]
    fn a_clock_that_moved_backwards_does_not_make_the_agent_stale() {
        assert_eq!(report(true, 100).liveness(now(50)), Liveness::Alive);
    }

    #[test]
    fn reports_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("run").join("status.json"));
        let written = report(true, 100);
        file.write(&written).unwrap();
        assert_eq!(file.read().unwrap(), written);
    }

    #[test]
    fn writing_leaves_no_temporary_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("status.json"));
        file.write(&report(true, 100)).unwrap();
        file.write(&report(true, 110)).unwrap();
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["status.json"]);
    }

    #[test]
    fn reading_a_missing_file_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = StatusFile::new(dir.path().join("absent.json"));
        let error = file.read().unwrap_err();
        assert!(matches!(error, StatusError::Read { .. }));
        assert!(error.to_string().contains("absent.json"));
    }

    #[test]
    fn reading_garbage_is_a_decode_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        fs::write(&path, "not json").unwrap();
        let error = StatusFile::new(&path).read().unwrap_err();
        assert!(matches!(error, StatusError::Decode { .. }));
    }

    #[test]
    fn writing_into_an_unwritable_place_is_a_write_error() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "x").unwrap();
        let file = StatusFile::new(blocker.join("status.json"));
        let error = file.write(&report(true, 100)).unwrap_err();
        assert!(matches!(error, StatusError::Write { .. }));
    }
}
