use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::{TraceError, TraceReader};
use sysora_event_engine::{SeriesStore, StoreLimits, TierConfig, TierError, TierSpec};
use sysora_telemetry::{Sample, SeriesKey, Timestamp, Unit};
use thiserror::Error;

use super::select::Selection;
use crate::history::record_files;

const TRACE_NAME: &str = "trace.jsonl";
const MOUNT_LABEL: &str = "mount";

pub(super) const MAX_TRACE_BYTES: u64 = 1024 * 1024 * 1024;
pub(super) const MAX_SERIES: usize = 256;
pub(super) const RAW_CAPACITY: usize = 4_320;
pub(super) const REMEMBERED: usize = 64;

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("there is no trace at {}", .path.display())]
    Missing { path: PathBuf },
    #[error("the trace files hold {bytes} bytes, more than the {limit} that predict reads")]
    TooLarge { bytes: u64, limit: u64 },
    #[error("cannot read {}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}", .path.display())]
    Trace {
        path: PathBuf,
        #[source]
        source: TraceError,
    },
    #[error("cannot keep the history of the selected series")]
    Tiers(#[from] TierError),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub max_bytes: u64,
    pub max_series: usize,
    pub raw_capacity: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_bytes: MAX_TRACE_BYTES, max_series: MAX_SERIES, raw_capacity: RAW_CAPACITY }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Found {
    pub key: SeriesKey,
    pub unit: Unit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Coverage {
    pub files: usize,
    pub bytes: u64,
    pub rounds: u64,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    pub interval: Option<Duration>,
    pub truncated: bool,
}

impl Coverage {
    fn observe(&mut self, at: Timestamp) {
        self.rounds += 1;
        self.first = Some(self.first.map_or(at, |first| first.min(at)));
        self.last = Some(self.last.map_or(at, |last| last.max(at)));
    }
}

pub(super) struct Loaded {
    pub store: SeriesStore,
    pub series: Vec<Found>,
    pub named: Vec<bool>,
    pub selected: Vec<bool>,
    pub dropped: usize,
    pub dropped_capped: bool,
    pub mounts: BTreeSet<String>,
    pub coverage: Coverage,
}

pub(super) fn trace_files(path: &Path) -> Result<Vec<PathBuf>, SourceError> {
    let base = if path.is_dir() { path.join(TRACE_NAME) } else { path.to_path_buf() };
    let files = record_files(&base);
    if files.is_empty() { Err(SourceError::Missing { path: base }) } else { Ok(files) }
}

fn total_bytes(files: &[PathBuf]) -> Result<u64, SourceError> {
    let mut total = 0_u64;
    for path in files {
        let length = fs::metadata(path)
            .map_err(|source| SourceError::Read { path: path.clone(), source })?
            .len();
        total = total.saturating_add(length);
    }
    Ok(total)
}

fn empty_store(limits: &Limits) -> Result<SeriesStore, SourceError> {
    let capacity = NonZeroUsize::new(limits.raw_capacity).unwrap_or(NonZeroUsize::MIN);
    let max_series = limits.max_series.max(1);
    let store = SeriesStore::new(StoreLimits { capacity_per_series: capacity, max_series });
    let tiers = TierConfig {
        specs: vec![TierSpec::MINUTE, TierSpec::TEN_MINUTES],
        metrics: BTreeSet::new(),
        max_series,
    };
    Ok(store.with_tiers(tiers)?)
}

pub(super) fn load(
    files: &[PathBuf],
    selection: &Selection,
    limits: &Limits,
) -> Result<Loaded, SourceError> {
    let bytes = total_bytes(files)?;
    if bytes > limits.max_bytes {
        return Err(SourceError::TooLarge { bytes, limit: limits.max_bytes });
    }
    let mut store = empty_store(limits)?;
    let patterns = selection.patterns().len();
    let mut named = vec![false; patterns];
    let mut selected = vec![false; patterns];
    let mut mounts: BTreeSet<String> = BTreeSet::new();
    let mut coverage = Coverage { bytes, ..Coverage::default() };
    let mut found: BTreeMap<SeriesKey, Unit> = BTreeMap::new();
    let mut forgotten: BTreeSet<SeriesKey> = BTreeSet::new();
    let mut dropped_capped = false;
    let mut hits: Vec<usize> = Vec::new();
    let mut batch: Vec<Sample> = Vec::new();
    for path in files {
        let trace_error = |source| SourceError::Trace { path: path.clone(), source };
        let mut reader = TraceReader::open(path).map_err(trace_error)?;
        coverage.files += 1;
        coverage.interval = Some(reader.header().interval());
        while let Some(observation) = reader.next_observation().map_err(trace_error)? {
            coverage.observe(observation.at);
            for discontinuity in &observation.discontinuities {
                store.interrupt(&discontinuity.key, observation.at, discontinuity.reason);
            }
            batch.clear();
            for sample in observation.samples {
                selection.named(sample.metric.name(), &mut hits);
                if hits.is_empty() {
                    continue;
                }
                for &index in &hits {
                    named[index] = true;
                }
                if !selection.allows(&sample.labels) {
                    if let Some(mount) = sample.labels.get(MOUNT_LABEL)
                        && mounts.len() < REMEMBERED
                    {
                        mounts.insert(mount.to_owned());
                    }
                    continue;
                }
                for &index in &hits {
                    selected[index] = true;
                }
                let key = sample.key();
                if !found.contains_key(&key) {
                    if found.len() >= limits.max_series {
                        if forgotten.len() < REMEMBERED * 16 {
                            forgotten.insert(key);
                        } else if !forgotten.contains(&key) {
                            dropped_capped = true;
                        }
                        continue;
                    }
                    if let Some(tiers) = store.tiers_mut() {
                        tiers.track(key.name());
                    }
                    found.insert(key, sample.metric.unit());
                }
                batch.push(sample);
            }
            store.ingest(&batch);
        }
        coverage.truncated |= reader.truncated();
    }
    Ok(Loaded {
        store,
        series: found.into_iter().map(|(key, unit)| Found { key, unit }).collect(),
        named,
        selected,
        dropped: forgotten.len(),
        dropped_capped,
        mounts,
        coverage,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use sysora_agent::{TraceHeader, TraceWriter};
    use sysora_collectors::Discontinuity;
    use sysora_telemetry::{GapReason, Labels, Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::{Limits, SourceError, load, trace_files};
    use crate::commands::predict::select::Selection;

    const BASE: u64 = 1_700_000_000_000;
    const AVAIL: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);
    const FREE: Metric = Metric::gauge("mem.available_bytes", Unit::Bytes);
    const NOISE: Metric = Metric::gauge("cpu.usage_percent", Unit::Percent);

    fn at(second: u64) -> Timestamp {
        Timestamp::from_unix_millis(BASE + second * 1_000)
    }

    fn header() -> TraceHeader {
        TraceHeader::new("0.0.0-test", "boot-test", at(0), Duration::from_secs(10), BTreeMap::new())
    }

    fn mount(path: &str) -> Labels {
        Labels::single("mount", path.to_owned())
    }

    fn write(path: &Path, max_bytes: u64, rounds: u64, with_noise: bool) {
        let mut writer = TraceWriter::create(path, max_bytes, 64, header()).unwrap();
        for round in 0..rounds {
            let when = at(round * 10);
            let mut samples = vec![
                Sample::new(
                    &AVAIL,
                    1.0e9 - 1_000.0 * f64::from(u32::try_from(round).unwrap()),
                    when,
                )
                .labeled(mount("/")),
                Sample::new(&AVAIL, 5.0e8, when).labeled(mount("/var")),
                Sample::new(&FREE, 2.0e9, when),
            ];
            if with_noise {
                samples.push(Sample::new(&NOISE, 12.0, when));
            }
            writer.append(when, &samples, &[]).unwrap();
        }
    }

    fn selection(patterns: &[&str], mounts: &[&str]) -> Selection {
        let patterns: Vec<String> = patterns.iter().map(|text| (*text).to_owned()).collect();
        let mounts: Vec<String> = mounts.iter().map(|text| (*text).to_owned()).collect();
        Selection::new(&patterns, &mounts).unwrap()
    }

    #[test]
    fn a_directory_means_the_trace_file_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("trace.jsonl"), 1 << 20, 3, false);
        let files = trace_files(dir.path()).unwrap();
        assert_eq!(files, [dir.path().join("trace.jsonl")]);
    }

    #[test]
    fn rotated_files_are_read_from_the_oldest_to_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 900, 60, false);
        let files = trace_files(&path).unwrap();
        assert!(files.len() >= 3, "{files:?}");
        assert_eq!(files.last().unwrap(), &path);
        let names: Vec<String> = files
            .iter()
            .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        let numbers: Vec<u32> =
            names.iter().filter_map(|name| name.rsplit('.').next()?.parse().ok()).collect();
        assert!(numbers.windows(2).all(|pair| pair[0] > pair[1]), "{names:?}");
        let loaded =
            load(&files, &selection(&["fs.avail_bytes"], &[]), &Limits::default()).unwrap();
        assert_eq!(loaded.coverage.files, files.len());
        assert_eq!(loaded.coverage.rounds, 60);
        assert_eq!(loaded.coverage.first, Some(at(0)));
        assert_eq!(loaded.coverage.last, Some(at(590)));
        let root = SeriesKey::new("fs.avail_bytes", mount("/"));
        assert_eq!(loaded.store.get(&root).unwrap().len(), 60);
    }

    #[test]
    fn a_missing_trace_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let error = trace_files(&dir.path().join("none.jsonl")).unwrap_err();
        assert!(matches!(error, SourceError::Missing { .. }));
        let empty = trace_files(dir.path()).unwrap_err();
        assert!(matches!(empty, SourceError::Missing { path } if path.ends_with("trace.jsonl")));
    }

    #[test]
    fn only_the_selected_series_are_read_and_the_patterns_that_hit_are_marked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 30, true);
        let chosen = selection(&["fs.avail_bytes", "disk.*", "mem.*"], &["/var"]);
        let loaded = load(&trace_files(&path).unwrap(), &chosen, &Limits::default()).unwrap();
        let keys: Vec<String> = loaded.series.iter().map(|found| found.key.to_string()).collect();
        assert_eq!(keys, [r#"fs.avail_bytes{mount="/var"}"#, "mem.available_bytes"]);
        assert_eq!(loaded.named, [true, false, true]);
        assert_eq!(loaded.selected, [true, false, true]);
        assert_eq!(loaded.series[0].unit, Unit::Bytes);
        assert_eq!(loaded.store.len(), 2);
        assert_eq!(loaded.mounts.iter().map(String::as_str).collect::<Vec<_>>(), ["/"]);
    }

    #[test]
    fn a_mount_filter_that_hits_nothing_leaves_the_name_marked_and_the_series_unmarked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 5, false);
        let chosen = selection(&["fs.avail_bytes"], &["/data"]);
        let loaded = load(&trace_files(&path).unwrap(), &chosen, &Limits::default()).unwrap();
        assert_eq!((loaded.named[0], loaded.selected[0]), (true, false));
        assert!(loaded.series.is_empty());
        assert_eq!(loaded.mounts.len(), 2);
    }

    #[test]
    fn interruptions_in_the_trace_cut_the_series_like_they_cut_it_in_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        let key = SeriesKey::new("fs.avail_bytes", mount("/"));
        for round in 0..20_u64 {
            let when = at(round * 10);
            let cut = if round == 12 {
                vec![Discontinuity { key: key.clone(), reason: GapReason::CounterReset }]
            } else {
                Vec::new()
            };
            let sample = Sample::new(&AVAIL, 1.0e9, when).labeled(mount("/"));
            writer.append(when, &[sample], &cut).unwrap();
        }
        let loaded =
            load(&trace_files(&path).unwrap(), &selection(&["fs.*"], &[]), &Limits::default())
                .unwrap();
        let series = loaded.store.get(&key).unwrap();
        assert_eq!(series.segment_len(), 8);
        assert_eq!(series.last_interruption().unwrap().reason, GapReason::CounterReset);
    }

    #[test]
    fn the_series_that_would_not_fit_are_counted_and_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 10, false);
        let limits = Limits { max_series: 2, ..Limits::default() };
        let loaded = load(&trace_files(&path).unwrap(), &selection(&["*"], &[]), &limits).unwrap();
        assert_eq!(loaded.series.len(), 2);
        assert_eq!(loaded.dropped, 1);
        assert!(!loaded.dropped_capped);
        assert_eq!(loaded.store.len(), 2);
    }

    #[test]
    fn a_trace_over_the_byte_limit_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 30, false);
        let length = fs::metadata(&path).unwrap().len();
        let limits = Limits { max_bytes: length - 1, ..Limits::default() };
        let refused =
            load(&trace_files(&path).unwrap(), &selection(&["*"], &[]), &limits).err().unwrap();
        assert!(
            matches!(refused, SourceError::TooLarge { bytes, limit } if bytes == length && limit == length - 1)
        );
        let limits = Limits { max_bytes: length, ..Limits::default() };
        assert!(load(&trace_files(&path).unwrap(), &selection(&["*"], &[]), &limits).is_ok());
    }

    #[test]
    fn a_damaged_trace_names_the_file_and_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 3, false);
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("not json\n");
        fs::write(&path, text).unwrap();
        let error = load(&trace_files(&path).unwrap(), &selection(&["*"], &[]), &Limits::default())
            .err()
            .unwrap();
        let shown = crate::error::report(&error);
        assert!(
            shown.contains("trace.jsonl") && shown.contains("not a valid trace line"),
            "{shown}"
        );
    }

    #[test]
    fn a_trace_cut_short_by_a_crash_is_read_up_to_the_cut_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        write(&path, 1 << 20, 10, false);
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("{\"tick\":");
        fs::write(&path, text).unwrap();
        let loaded =
            load(&trace_files(&path).unwrap(), &selection(&["*"], &[]), &Limits::default())
                .unwrap();
        assert!(loaded.coverage.truncated);
        assert_eq!(loaded.coverage.rounds, 10);
    }

    #[test]
    fn a_file_that_is_not_a_trace_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        fs::write(&path, "").unwrap();
        let empty = load(std::slice::from_ref(&path), &selection(&["*"], &[]), &Limits::default())
            .err()
            .unwrap();
        assert!(crate::error::report(&empty).contains("empty"), "{empty}");
        fs::write(&path, "{\"hello\":1}\n").unwrap();
        assert!(load(&[path], &selection(&["*"], &[]), &Limits::default()).is_err());
    }
}
