use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_event_engine::{
    Bucket, Imported, Point, SeriesTiers, TierConfig, TierError, TierSpec, TierStore,
};
use sysora_models::sha256_hex;
use sysora_telemetry::{Labels, Sample, SeriesKey, Timestamp};

pub const BASELINE_SCHEMA: u32 = 1;
pub const BASELINE_MAGIC: &str = "sysora-baselines";
pub const MAX_BASELINE_BYTES: u64 = 32 * 1024 * 1024;
pub const MINIMUM_SAVE_EVERY: Duration = Duration::from_secs(60);

const DEFAULT_METRICS: [&str; 9] = [
    "mem.available_bytes",
    "mem.used_percent",
    "swap.used_percent",
    "fs.avail_bytes",
    "fs.used_percent",
    "fs.inodes_used_percent",
    "cpu.usage_percent",
    "load.per_core_1m",
    "agent.memory_rss_bytes",
];

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TierSettings {
    pub enabled: bool,
    pub metrics: Vec<String>,
    pub max_series: usize,
}

impl Default for TierSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            metrics: DEFAULT_METRICS.iter().map(|metric| (*metric).to_owned()).collect(),
            max_series: 64,
        }
    }
}

impl TierSettings {
    pub fn tier_config(&self) -> TierConfig {
        TierConfig {
            specs: vec![TierSpec::MINUTE, TierSpec::TEN_MINUTES],
            metrics: self.metrics.iter().cloned().collect::<BTreeSet<_>>(),
            max_series: self.max_series,
        }
    }

    pub fn validate(&self) -> Result<(), TierError> {
        self.tier_config().validate()
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BaselineSettings {
    pub enabled: bool,
    pub path: PathBuf,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub save_every: Duration,
}

impl Default for BaselineSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            path: PathBuf::from("/var/lib/sysora/baselines.bin"),
            save_every: Duration::from_secs(600),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BaselineStatus {
    Disabled,
    Missing,
    Loaded { series: usize, buckets: usize, saved_at: Timestamp },
    Ignored { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStatus {
    pub tiers_series: usize,
    pub tiers_buckets: usize,
    pub tiers_bytes: u64,
    pub tiers_declared_bytes: u64,
    pub tiers_suspended: bool,
    pub baselines: BaselineStatus,
    pub baseline_saves: u64,
    pub baseline_last_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredBucket(u64, f64, f64, f64, u32);

#[derive(Debug, Serialize, Deserialize)]
struct StoredSeries {
    name: String,
    labels: BTreeMap<String, String>,
    tiers: Vec<Vec<StoredBucket>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredBaselines {
    schema: u32,
    saved_at: u64,
    layout: Vec<(u32, usize)>,
    series: Vec<StoredSeries>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum BaselineError {
    #[error("the file is larger than the {MAX_BASELINE_BYTES} bytes that are read")]
    TooLarge,
    #[error("the file does not start with the baseline header")]
    NotBaselines,
    #[error("the file was written by schema {found}, this agent reads schema {BASELINE_SCHEMA}")]
    OtherSchema { found: String },
    #[error("the content does not match its checksum, the file is damaged")]
    Damaged,
    #[error("the content cannot be read: {0}")]
    Unreadable(String),
    #[error("the file holds resolutions {found:?}, this agent keeps {wanted:?}")]
    OtherLayout { found: Vec<(u32, usize)>, wanted: Vec<(u32, usize)> },
    #[error("the file holds history that cannot be used: {0}")]
    Rejected(String),
}

fn layout_of(store: &TierStore) -> Vec<(u32, usize)> {
    store.specs().iter().map(|spec| (spec.width_seconds, spec.capacity)).collect()
}

pub fn encode(store: &TierStore, saved_at: Timestamp) -> std::io::Result<Vec<u8>> {
    let series = store
        .export()
        .into_iter()
        .map(|entry| StoredSeries {
            name: entry.key.name().to_owned(),
            labels: entry
                .key
                .labels()
                .iter()
                .map(|label| (label.key().to_owned(), label.value().to_owned()))
                .collect(),
            tiers: entry
                .tiers
                .iter()
                .map(|buckets| {
                    buckets
                        .iter()
                        .map(|bucket| {
                            StoredBucket(
                                bucket.start.as_unix_millis(),
                                bucket.min,
                                bucket.max,
                                bucket.sum,
                                bucket.count,
                            )
                        })
                        .collect()
                })
                .collect(),
        })
        .collect();
    let stored = StoredBaselines {
        schema: BASELINE_SCHEMA,
        saved_at: saved_at.as_unix_millis(),
        layout: layout_of(store),
        series,
    };
    let body = serde_json::to_string(&stored).map_err(std::io::Error::other)?;
    Ok(format!("{BASELINE_MAGIC} {BASELINE_SCHEMA} {}\n{body}", sha256_hex(body.as_bytes()))
        .into_bytes())
}

pub fn decode(bytes: &[u8], store: &mut TierStore) -> Result<(Imported, Timestamp), BaselineError> {
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_BASELINE_BYTES {
        return Err(BaselineError::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| BaselineError::NotBaselines)?;
    let (header, body) = text.split_once('\n').ok_or(BaselineError::NotBaselines)?;
    let mut fields = header.split(' ');
    if fields.next() != Some(BASELINE_MAGIC) {
        return Err(BaselineError::NotBaselines);
    }
    let schema = fields.next().unwrap_or_default();
    if schema != BASELINE_SCHEMA.to_string() {
        return Err(BaselineError::OtherSchema { found: schema.to_owned() });
    }
    let digest = fields.next().unwrap_or_default();
    if !digest.eq_ignore_ascii_case(&sha256_hex(body.as_bytes())) {
        return Err(BaselineError::Damaged);
    }
    let stored: StoredBaselines =
        serde_json::from_str(body).map_err(|error| BaselineError::Unreadable(error.to_string()))?;
    let wanted = layout_of(store);
    if stored.layout != wanted {
        return Err(BaselineError::OtherLayout { found: stored.layout, wanted });
    }
    let imported = stored
        .series
        .into_iter()
        .map(|series| SeriesTiers {
            key: SeriesKey::new(series.name, Labels::from_pairs(series.labels)),
            tiers: series
                .tiers
                .into_iter()
                .zip(&wanted)
                .map(|(buckets, (width, _))| {
                    buckets
                        .into_iter()
                        .map(|StoredBucket(start, min, max, sum, count)| Bucket {
                            start: Timestamp::from_unix_millis(start),
                            width_seconds: *width,
                            min,
                            max,
                            sum,
                            count,
                        })
                        .collect()
                })
                .collect(),
        })
        .collect();
    let report =
        store.import(imported).map_err(|error| BaselineError::Rejected(error.to_string()))?;
    Ok((report, Timestamp::from_unix_millis(stored.saved_at)))
}

pub fn read(path: &Path, store: &mut TierStore) -> BaselineStatus {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return BaselineStatus::Missing;
        }
        Err(error) => return BaselineStatus::Ignored { reason: error.to_string() },
    };
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_BASELINE_BYTES + 1).read_to_end(&mut bytes) {
        return BaselineStatus::Ignored { reason: error.to_string() };
    }
    match decode(&bytes, store) {
        Ok((report, saved_at)) => {
            BaselineStatus::Loaded { series: report.series, buckets: report.buckets, saved_at }
        }
        Err(error) => BaselineStatus::Ignored { reason: error.to_string() },
    }
}

pub fn write(path: &Path, store: &TierStore, saved_at: Timestamp) -> std::io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let bytes = encode(store, saved_at)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_BASELINE_BYTES {
        return Err(std::io::Error::other(
            "the baselines are larger than the limit that is read back",
        ));
    }
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}

#[derive(Debug)]
pub(crate) struct Baselines {
    settings: Option<BaselineSettings>,
    status: BaselineStatus,
    saves: u64,
    last_error: Option<String>,
    last_saved: Option<Timestamp>,
}

impl Baselines {
    pub(crate) fn start(
        settings: &BaselineSettings,
        tiers: Option<&mut TierStore>,
        at: Timestamp,
    ) -> Self {
        let (Some(tiers), true) = (tiers, settings.enabled) else {
            return Self {
                settings: None,
                status: BaselineStatus::Disabled,
                saves: 0,
                last_error: None,
                last_saved: None,
            };
        };
        let status = read(&settings.path, tiers);
        Self {
            settings: Some(settings.clone()),
            status,
            saves: 0,
            last_error: None,
            last_saved: Some(at),
        }
    }

    pub(crate) fn saves(&self) -> Option<u64> {
        self.settings.as_ref().map(|_| self.saves)
    }

    pub(crate) fn save_if_due(&mut self, tiers: &TierStore, at: Timestamp) {
        let Some(settings) = &self.settings else {
            return;
        };
        let due = self.last_saved.is_none_or(|last| at.duration_since(last) >= settings.save_every);
        if due {
            self.save(tiers, at);
        }
    }

    pub(crate) fn save(&mut self, tiers: &TierStore, at: Timestamp) {
        let Some(settings) = &self.settings else {
            return;
        };
        if tiers.is_suspended() {
            return;
        }
        self.last_saved = Some(at);
        match write(&settings.path, tiers, at) {
            Ok(()) => {
                self.saves += 1;
                self.last_error = None;
            }
            Err(error) => {
                if self.last_error.is_none() {
                    tracing::warn!(path = %settings.path.display(), %error, "the baselines cannot be saved");
                }
                self.last_error = Some(error.to_string());
            }
        }
    }

    pub(crate) fn report(&self, tiers: &TierStore) -> HistoryStatus {
        HistoryStatus {
            tiers_series: tiers.series_count(),
            tiers_buckets: tiers.bucket_count(),
            tiers_bytes: u64::try_from(tiers.used_bytes()).unwrap_or(u64::MAX),
            tiers_declared_bytes: u64::try_from(tiers.declared_bytes()).unwrap_or(u64::MAX),
            tiers_suspended: tiers.is_suspended(),
            baselines: self.status.clone(),
            baseline_saves: self.saves,
            baseline_last_error: self.last_error.clone(),
        }
    }
}

pub fn record(store: &mut TierStore, samples: &[Sample]) {
    for sample in samples {
        if store.tracks(sample.metric.name()) {
            store.record(&sample.key(), Point { at: sample.at, value: sample.value });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sysora_event_engine::{Point, TierConfig, TierStore};
    use sysora_telemetry::{Labels, SeriesKey, Timestamp};

    use super::{
        BaselineError, BaselineSettings, BaselineStatus, Baselines, TierSettings, decode, encode,
        read, write,
    };

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(1_700_000_000_000 + seconds * 1_000)
    }

    fn store() -> TierStore {
        let config = TierSettings {
            metrics: vec!["mem.used_percent".to_owned()],
            ..TierSettings::default()
        };
        TierStore::new(config.tier_config()).unwrap()
    }

    fn filled() -> TierStore {
        let mut tiers = store();
        let key = SeriesKey::new("mem.used_percent", Labels::single("host", "a"));
        for second in 0..400 {
            tiers.record(
                &key,
                Point {
                    at: at(second * 10),
                    value: 40.0 + f64::from(u32::try_from(second % 7).unwrap()),
                },
            );
        }
        tiers
    }

    #[test]
    fn what_is_saved_is_loaded_back_with_the_same_buckets() {
        let tiers = filled();
        let bytes = encode(&tiers, at(5_000)).unwrap();
        let mut fresh = store();
        let (report, saved_at) = decode(&bytes, &mut fresh).unwrap();
        assert_eq!(saved_at, at(5_000));
        assert_eq!(report.series, 1);
        assert_eq!(report.buckets, tiers.bucket_count());
        assert_eq!(fresh.export(), tiers.export());
    }

    #[test]
    fn a_changed_byte_is_noticed_and_nothing_is_loaded() {
        let mut bytes = encode(&filled(), at(5_000)).unwrap();
        let last = bytes.len() - 3;
        bytes[last] = if bytes[last] == b'1' { b'2' } else { b'1' };
        let mut fresh = store();
        assert_eq!(decode(&bytes, &mut fresh).unwrap_err(), BaselineError::Damaged);
        assert_eq!(fresh.series_count(), 0);
    }

    #[test]
    fn another_schema_another_layout_and_a_foreign_file_are_refused_with_the_reason() {
        let bytes = encode(&filled(), at(5_000)).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        let other_schema = text.replacen("sysora-baselines 1 ", "sysora-baselines 2 ", 1);
        let mut fresh = store();
        assert!(matches!(
            decode(other_schema.as_bytes(), &mut fresh),
            Err(BaselineError::OtherSchema { .. })
        ));
        assert_eq!(
            decode(b"not a baseline file", &mut fresh).unwrap_err(),
            BaselineError::NotBaselines
        );
        assert_eq!(decode(&[0xff, 0xfe], &mut fresh).unwrap_err(), BaselineError::NotBaselines);
        let config = TierConfig {
            specs: vec![sysora_event_engine::TierSpec::MINUTE],
            ..store().config().clone()
        };
        let mut other = TierStore::new(config).unwrap();
        assert!(matches!(decode(&bytes, &mut other), Err(BaselineError::OtherLayout { .. })));
    }

    #[test]
    fn a_full_set_of_tiers_fits_in_the_file_that_is_read_back() {
        let config = TierSettings {
            metrics: vec!["m".to_owned()],
            max_series: 64,
            ..TierSettings::default()
        };
        let mut tiers = TierStore::new(config.tier_config()).unwrap();
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        for index in 0..64 {
            let key = SeriesKey::new("m", Labels::single("n", index.to_string()));
            for minute in 0..10_200_u64 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let value = f64::from(u32::try_from(seed >> 40).unwrap()) / 977.0;
                tiers.record(&key, Point { at: at(minute * 60), value });
            }
        }
        assert_eq!(tiers.series_count(), 64);
        let bytes = encode(&tiers, at(0)).unwrap();
        let size = u64::try_from(bytes.len()).unwrap();
        assert!(size < super::MAX_BASELINE_BYTES, "{size}");
        let mut fresh = TierStore::new(config.tier_config()).unwrap();
        let (report, _) = decode(&bytes, &mut fresh).unwrap();
        assert_eq!(report.buckets, tiers.bucket_count());
    }

    #[test]
    fn a_file_over_the_read_limit_is_not_parsed() {
        let big = vec![b'x'; usize::try_from(super::MAX_BASELINE_BYTES).unwrap() + 1];
        assert_eq!(decode(&big, &mut store()).unwrap_err(), BaselineError::TooLarge);
    }

    #[test]
    fn random_damage_never_loads_and_never_panics() {
        let bytes = encode(&filled(), at(5_000)).unwrap();
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..300 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut damaged = bytes.clone();
            let index = usize::try_from(seed % u64::try_from(damaged.len()).unwrap()).unwrap();
            damaged[index] = damaged[index].wrapping_add(1 + u8::try_from(seed % 200).unwrap());
            let mut fresh = store();
            if decode(&damaged, &mut fresh).is_ok() {
                assert_eq!(fresh.export(), filled().export());
            }
        }
        for length in [0, 1, 17, bytes.len() / 2] {
            assert!(decode(&bytes[..length], &mut store()).is_err());
        }
    }

    #[test]
    fn reading_a_path_reports_missing_loaded_and_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baselines.bin");
        assert_eq!(read(&path, &mut store()), BaselineStatus::Missing);
        write(&path, &filled(), at(5_000)).unwrap();
        let mut fresh = store();
        assert!(matches!(read(&path, &mut fresh), BaselineStatus::Loaded { series: 1, .. }));
        assert!(!dir.path().join("baselines.bin.tmp").exists());
        fs::write(&path, "garbage").unwrap();
        match read(&path, &mut store()) {
            BaselineStatus::Ignored { reason } => assert!(reason.contains("header"), "{reason}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn baselines_are_saved_when_due_never_while_suspended_and_failures_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baselines.bin");
        let settings =
            BaselineSettings { enabled: true, path: path.clone(), ..BaselineSettings::default() };
        let mut tiers = filled();
        let mut baselines = Baselines::start(&settings, Some(&mut tiers), at(0));
        assert_eq!(baselines.report(&tiers).baselines, BaselineStatus::Missing);
        baselines.save_if_due(&tiers, at(30));
        assert!(!path.exists());
        baselines.save_if_due(&tiers, at(601));
        assert!(path.exists());
        assert_eq!(baselines.saves(), Some(1));
        tiers.suspend();
        fs::remove_file(&path).unwrap();
        baselines.save_if_due(&tiers, at(2_000));
        assert!(!path.exists());
        tiers.resume();
        let blocked = BaselineSettings { path: dir.path().join("none/baselines.bin"), ..settings };
        let mut failing = Baselines::start(&blocked, Some(&mut tiers), at(0));
        failing.save(&tiers, at(700));
        let report = failing.report(&tiers);
        assert!(report.baseline_last_error.is_some());
        assert_eq!(report.baseline_saves, 0);
        let off = Baselines::start(&BaselineSettings::default(), Some(&mut tiers), at(0));
        assert_eq!(off.saves(), None);
        assert_eq!(off.report(&tiers).baselines, BaselineStatus::Disabled);
    }

    #[test]
    fn the_default_settings_are_valid_and_a_zero_series_limit_is_not() {
        assert!(TierSettings::default().validate().is_ok());
        assert!(TierSettings { max_series: 0, ..TierSettings::default() }.validate().is_err());
    }
}
