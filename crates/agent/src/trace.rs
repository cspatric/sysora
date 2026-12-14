use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_collectors::Discontinuity;
use sysora_telemetry::{GapReason, Labels, Metric, MetricKind, Sample, SeriesKey, Timestamp, Unit};

use crate::{Resource, RotatingFile, TraceError};

pub const TRACE_SCHEMA: u32 = 1;

const DICTIONARY_LIMIT: usize = 65_536;
const READ_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceHeader {
    pub schema: u32,
    pub version: String,
    pub boot_id: String,
    pub started_at: Timestamp,
    pub interval_ms: u64,
    pub resource: Resource,
}

impl TraceHeader {
    pub fn new(
        version: impl Into<String>,
        boot_id: impl Into<String>,
        started_at: Timestamp,
        interval: Duration,
        resource: Resource,
    ) -> Self {
        Self {
            schema: TRACE_SCHEMA,
            version: version.into(),
            boot_id: boot_id.into(),
            started_at,
            interval_ms: u64::try_from(interval.as_millis()).unwrap_or(u64::MAX),
            resource,
        }
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub at: Timestamp,
    pub samples: Vec<Sample>,
    pub discontinuities: Vec<Discontinuity>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceStats {
    pub rounds: u64,
    pub values: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub segments: u64,
}

#[derive(Serialize)]
#[serde(tag = "trace", rename_all = "snake_case")]
enum LineRef<'a> {
    Header(&'a TraceHeader),
    Series(SeriesRef<'a>),
    Tick(TickRef<'a>),
}

#[derive(Serialize)]
struct SeriesRef<'a> {
    id: u32,
    metric: &'a str,
    unit: Unit,
    kind: MetricKind,
    labels: &'a Labels,
}

#[derive(Serialize)]
struct TickRef<'a> {
    at: Timestamp,
    values: &'a [(u32, f64)],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    interruptions: &'a [InterruptionRef<'a>],
}

#[derive(Serialize)]
struct InterruptionRef<'a> {
    metric: &'a str,
    labels: &'a Labels,
    reason: GapReason,
}

#[derive(Deserialize)]
#[serde(tag = "trace", rename_all = "snake_case")]
enum LineOwned {
    Header(TraceHeader),
    Series(SeriesOwned),
    Tick(TickOwned),
}

#[derive(Deserialize)]
struct SeriesOwned {
    id: u32,
    metric: String,
    unit: Unit,
    kind: MetricKind,
    labels: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct TickOwned {
    at: Timestamp,
    values: Vec<(u32, f64)>,
    #[serde(default)]
    interruptions: Vec<InterruptionOwned>,
}

#[derive(Deserialize)]
struct InterruptionOwned {
    metric: String,
    labels: BTreeMap<String, String>,
    reason: GapReason,
}

#[derive(Debug)]
pub struct TraceWriter {
    file: RotatingFile,
    target: String,
    header: TraceHeader,
    dictionary: HashMap<SeriesKey, u32>,
    dictionary_limit: usize,
    buffer: Vec<u8>,
    values: Vec<(u32, f64)>,
    stats: TraceStats,
    damaged: bool,
}

impl TraceWriter {
    pub fn create(
        path: impl Into<PathBuf>,
        max_bytes: u64,
        keep: u32,
        header: TraceHeader,
    ) -> Result<Self, TraceError> {
        let path = path.into();
        let target = path.display().to_string();
        let write_error = |source| TraceError::Write { target: target.clone(), source };
        let mut file = RotatingFile::open(path, max_bytes, keep).map_err(write_error)?;
        if !file.is_empty() {
            file.rotate().map_err(write_error)?;
        }
        Ok(Self {
            file,
            target,
            header,
            dictionary: HashMap::new(),
            dictionary_limit: DICTIONARY_LIMIT,
            buffer: Vec::new(),
            values: Vec::new(),
            stats: TraceStats::default(),
            damaged: false,
        })
    }

    #[must_use]
    pub fn dictionary_limit(mut self, limit: usize) -> Self {
        self.dictionary_limit = limit.max(1);
        self
    }

    pub fn header(&self) -> &TraceHeader {
        &self.header
    }

    pub fn stats(&self) -> TraceStats {
        self.stats
    }

    pub fn append(
        &mut self,
        at: Timestamp,
        samples: &[Sample],
        discontinuities: &[Discontinuity],
    ) -> Result<(), TraceError> {
        let mut starts_segment = self.file.is_empty();
        if self.damaged && !starts_segment {
            self.file.rotate().map_err(|source| self.write_error(source))?;
            starts_segment = true;
        }
        let mut skipped = self.encode(at, samples, discontinuities, starts_segment)?;
        if !starts_segment && self.file.would_rotate(self.buffer.len()) {
            self.file.rotate().map_err(|source| self.write_error(source))?;
            starts_segment = true;
            skipped = self.encode(at, samples, discontinuities, true)?;
        }
        if let Err(source) = self.file.append(&self.buffer) {
            self.damaged = true;
            return Err(self.write_error(source));
        }
        self.damaged = false;
        if starts_segment {
            self.stats.segments += 1;
        }
        self.stats.rounds += 1;
        self.stats.values += u64::try_from(self.values.len()).unwrap_or(u64::MAX);
        self.stats.skipped += skipped;
        self.stats.bytes += u64::try_from(self.buffer.len()).unwrap_or(u64::MAX);
        Ok(())
    }

    fn write_error(&self, source: std::io::Error) -> TraceError {
        TraceError::Write { target: self.target.clone(), source }
    }

    fn encode(
        &mut self,
        at: Timestamp,
        samples: &[Sample],
        discontinuities: &[Discontinuity],
        starts_segment: bool,
    ) -> Result<u64, TraceError> {
        self.buffer.clear();
        self.values.clear();
        if starts_segment
            || self.dictionary.len().saturating_add(samples.len()) > self.dictionary_limit
        {
            self.dictionary.clear();
        }
        if starts_segment {
            push_line(&mut self.buffer, &LineRef::Header(&self.header))?;
        }
        let mut skipped = 0;
        for sample in samples {
            if !sample.value.is_finite() {
                skipped += 1;
                continue;
            }
            let key = sample.key();
            let id = if let Some(id) = self.dictionary.get(&key) {
                *id
            } else {
                let id = u32::try_from(self.dictionary.len()).unwrap_or(u32::MAX);
                let series = SeriesRef {
                    id,
                    metric: sample.metric.name(),
                    unit: sample.metric.unit(),
                    kind: sample.metric.kind(),
                    labels: &sample.labels,
                };
                push_line(&mut self.buffer, &LineRef::Series(series))?;
                self.dictionary.insert(key, id);
                id
            };
            self.values.push((id, sample.value));
        }
        let interruptions: Vec<InterruptionRef<'_>> = discontinuities
            .iter()
            .map(|discontinuity| InterruptionRef {
                metric: discontinuity.key.name(),
                labels: discontinuity.key.labels(),
                reason: discontinuity.reason,
            })
            .collect();
        let tick = TickRef { at, values: &self.values, interruptions: &interruptions };
        push_line(&mut self.buffer, &LineRef::Tick(tick))?;
        Ok(skipped)
    }
}

fn push_line(buffer: &mut Vec<u8>, line: &LineRef<'_>) -> Result<(), TraceError> {
    serde_json::to_writer(&mut *buffer, line).map_err(TraceError::Encode)?;
    buffer.push(b'\n');
    Ok(())
}

#[derive(Debug)]
struct Declared {
    metric: Metric,
    labels: Labels,
}

#[derive(Debug)]
pub struct TraceReader<R> {
    reader: R,
    header: TraceHeader,
    series: HashMap<u32, Declared>,
    line: usize,
    text: String,
    truncated: bool,
    finished: bool,
}

impl TraceReader<BufReader<File>> {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, TraceError> {
        let path = path.as_ref();
        let file = File::open(path)
            .map_err(|source| TraceError::Read { path: path.to_path_buf(), source })?;
        Self::new(BufReader::with_capacity(READ_BUFFER_BYTES, file))
    }
}

impl<R: BufRead> TraceReader<R> {
    pub fn new(mut reader: R) -> Result<Self, TraceError> {
        let mut text = String::new();
        if reader.read_line(&mut text)? == 0 {
            return Err(TraceError::Empty);
        }
        let header = match serde_json::from_str::<LineOwned>(text.trim_end()) {
            Ok(LineOwned::Header(header)) => header,
            Ok(_) => return Err(TraceError::MissingHeader),
            Err(source) => return Err(TraceError::Decode { line: 1, source }),
        };
        if header.schema != TRACE_SCHEMA {
            return Err(TraceError::Schema { found: header.schema, supported: TRACE_SCHEMA });
        }
        Ok(Self {
            reader,
            header,
            series: HashMap::new(),
            line: 1,
            text,
            truncated: false,
            finished: false,
        })
    }

    pub fn header(&self) -> &TraceHeader {
        &self.header
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn next_observation(&mut self) -> Result<Option<Observation>, TraceError> {
        loop {
            self.text.clear();
            if self.reader.read_line(&mut self.text)? == 0 {
                return Ok(None);
            }
            self.line += 1;
            let complete = self.text.ends_with('\n');
            let text = self.text.trim_end();
            if text.is_empty() {
                continue;
            }
            let line = match serde_json::from_str::<LineOwned>(text) {
                Ok(line) => line,
                Err(_) if !complete => {
                    self.truncated = true;
                    return Ok(None);
                }
                Err(source) => return Err(TraceError::Decode { line: self.line, source }),
            };
            match line {
                LineOwned::Header(_) => {
                    return Err(TraceError::RepeatedHeader { line: self.line });
                }
                LineOwned::Series(series) => self.declare(series),
                LineOwned::Tick(tick) => return self.observe(tick).map(Some),
            }
        }
    }

    fn declare(&mut self, series: SeriesOwned) {
        let declared = Declared {
            metric: Metric::owned(series.metric, series.unit, series.kind),
            labels: Labels::from_pairs(series.labels),
        };
        self.series.insert(series.id, declared);
    }

    fn observe(&self, tick: TickOwned) -> Result<Observation, TraceError> {
        let mut samples = Vec::with_capacity(tick.values.len());
        for (id, value) in tick.values {
            let declared =
                self.series.get(&id).ok_or(TraceError::UnknownSeries { line: self.line, id })?;
            samples.push(Sample {
                metric: declared.metric.clone(),
                labels: declared.labels.clone(),
                value,
                at: tick.at,
            });
        }
        let discontinuities = tick
            .interruptions
            .into_iter()
            .map(|interruption| Discontinuity {
                key: SeriesKey::new(interruption.metric, Labels::from_pairs(interruption.labels)),
                reason: interruption.reason,
            })
            .collect();
        Ok(Observation { at: tick.at, samples, discontinuities })
    }
}

impl<R: BufRead> Iterator for TraceReader<R> {
    type Item = Result<Observation, TraceError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        match self.next_observation() {
            Ok(Some(observation)) => Some(Ok(observation)),
            Ok(None) => {
                self.finished = true;
                None
            }
            Err(error) => {
                self.finished = true;
                Some(Err(error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;
    use std::time::Duration;

    use sysora_collectors::Discontinuity;
    use sysora_telemetry::{
        GapReason, Labels, Metric, MetricKind, Sample, SeriesKey, Timestamp, Unit,
    };

    use super::{TRACE_SCHEMA, TraceHeader, TraceReader, TraceWriter};
    use crate::TraceError;

    const MEM_USED: Metric = Metric::gauge("mem.used_percent", Unit::Percent);
    const NET_RX: Metric = Metric::counter("net.rx_bytes_total", Unit::Bytes);

    fn header() -> TraceHeader {
        TraceHeader::new(
            "0.1.0-dev",
            "boot-a",
            Timestamp::from_unix_millis(1_000),
            Duration::from_secs(10),
            [("host.name".to_owned(), "node-1".to_owned())].into(),
        )
    }

    fn at(round: u64) -> Timestamp {
        Timestamp::from_unix_millis(1_000 + round * 10_000)
    }

    fn level(round: u64) -> f64 {
        f64::from(u32::try_from(round).unwrap())
    }

    fn mem(value: f64, round: u64) -> Sample {
        Sample::new(&MEM_USED, value, at(round))
    }

    fn rx(device: &'static str, value: f64, round: u64) -> Sample {
        Sample::new(&NET_RX, value, at(round)).labeled(Labels::single("device", device))
    }

    fn lines(path: &std::path::Path) -> Vec<serde_json::Value> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn read_all(path: &std::path::Path) -> Vec<super::Observation> {
        TraceReader::open(path).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
    }

    #[test]
    fn a_trace_reads_back_exactly_what_was_written() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        let first = vec![mem(41.5, 0), rx("eth0", 1_000.0, 0), rx("lo", 7.0, 0)];
        let second = vec![mem(42.25, 1), rx("eth0", 2_000.0, 1), rx("lo", 9.0, 1)];
        writer.append(at(0), &first, &[]).unwrap();
        writer.append(at(1), &second, &[]).unwrap();
        let reader = TraceReader::open(&path).unwrap();
        assert_eq!(reader.header(), &header());
        let rounds: Vec<_> = reader.collect::<Result<_, _>>().unwrap();
        assert_eq!(rounds.len(), 2);
        assert_eq!(rounds[0].samples, first);
        assert_eq!(rounds[1].samples, second);
        assert_eq!(rounds[1].samples[1].metric.kind(), MetricKind::Counter);
        assert_eq!(rounds[1].at, at(1));
    }

    #[test]
    fn a_series_is_declared_once_per_segment() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        for round in 0..4 {
            writer.append(at(round), &[mem(1.0, round), rx("eth0", 5.0, round)], &[]).unwrap();
        }
        let kinds: Vec<String> =
            lines(&path).iter().map(|line| line["trace"].as_str().unwrap().to_owned()).collect();
        assert_eq!(kinds.iter().filter(|kind| *kind == "header").count(), 1);
        assert_eq!(kinds.iter().filter(|kind| *kind == "series").count(), 2);
        assert_eq!(kinds.iter().filter(|kind| *kind == "tick").count(), 4);
        assert_eq!(kinds[0], "header");
    }

    #[test]
    fn a_series_that_appears_later_is_declared_when_it_first_appears() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        writer.append(at(0), &[mem(1.0, 0)], &[]).unwrap();
        writer.append(at(1), &[mem(2.0, 1), rx("eth0", 5.0, 1)], &[]).unwrap();
        let rounds = read_all(&path);
        assert_eq!(rounds[0].samples.len(), 1);
        assert_eq!(rounds[1].samples.len(), 2);
        assert_eq!(rounds[1].samples[1].labels.get("device"), Some("eth0"));
    }

    #[test]
    fn awkward_floating_point_values_survive_unchanged() {
        let values = [
            0.1 + 0.2,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
            -0.0,
            1e-300,
            123_456_789.125,
            9_007_199_254_740_992.0,
        ];
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        let samples: Vec<Sample> = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                Sample::new(&MEM_USED, *value, at(0))
                    .labeled(Labels::single("n", index.to_string()))
            })
            .collect();
        writer.append(at(0), &samples, &[]).unwrap();
        let rounds = read_all(&path);
        for (read, written) in rounds[0].samples.iter().zip(&values) {
            assert_eq!(read.value.to_bits(), written.to_bits());
        }
    }

    #[test]
    fn values_that_are_not_finite_are_skipped_and_counted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        let samples = vec![mem(1.0, 0), rx("eth0", f64::NAN, 0), rx("lo", f64::INFINITY, 0)];
        writer.append(at(0), &samples, &[]).unwrap();
        assert_eq!(writer.stats().skipped, 2);
        assert_eq!(writer.stats().values, 1);
        assert_eq!(read_all(&path)[0].samples.len(), 1);
    }

    #[test]
    fn interruptions_are_stored_with_the_round_that_saw_them() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        let key = SeriesKey::new("net.rx_bytes_per_second", Labels::single("device", "eth0"));
        let discontinuity = Discontinuity { key, reason: GapReason::CounterReset };
        writer.append(at(0), &[mem(1.0, 0)], &[]).unwrap();
        writer.append(at(1), &[mem(1.0, 1)], std::slice::from_ref(&discontinuity)).unwrap();
        let rounds = read_all(&path);
        assert_eq!(rounds[0].discontinuities, Vec::new());
        assert_eq!(rounds[1].discontinuities, vec![discontinuity]);
    }

    #[test]
    fn a_full_file_rotates_and_the_new_file_is_a_complete_segment() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 600, 3, header()).unwrap();
        for round in 0..12 {
            let samples = [mem(level(round), round), rx("eth0", level(round), round)];
            writer.append(at(round), &samples, &[]).unwrap();
        }
        assert!(writer.stats().segments > 1);
        let newest = read_all(&path);
        assert_ne!(newest.len(), 0);
        for sample in newest.iter().flat_map(|round| &round.samples) {
            assert!(["mem.used_percent", "net.rx_bytes_total"].contains(&sample.metric.name()));
        }
        let rotated = TraceReader::open(directory.path().join("trace.jsonl.1")).unwrap();
        assert_eq!(rotated.header(), &header());
        let kept = fs::read_dir(directory.path()).unwrap().count();
        assert!(kept <= 4, "{kept} files");
    }

    #[test]
    fn a_tick_larger_than_the_limit_is_still_written_whole() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 50, 1, header()).unwrap();
        writer.append(at(0), &[mem(1.0, 0)], &[]).unwrap();
        writer.append(at(1), &[mem(2.0, 1)], &[]).unwrap();
        let rounds = read_all(&path);
        assert_eq!(rounds.len(), 1);
        assert_eq!(rounds[0].samples[0].value.to_bits(), 2.0_f64.to_bits());
    }

    #[test]
    fn a_new_run_never_appends_to_the_trace_of_an_earlier_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        TraceWriter::create(&path, 1 << 20, 2, header())
            .unwrap()
            .append(at(0), &[mem(1.0, 0)], &[])
            .unwrap();
        let mut later = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        later.append(at(5), &[mem(9.0, 5)], &[]).unwrap();
        let current = read_all(&path);
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].at, at(5));
        assert_eq!(read_all(&directory.path().join("trace.jsonl.1")).len(), 1);
    }

    #[test]
    fn a_dictionary_that_outgrows_its_limit_is_redeclared() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer =
            TraceWriter::create(&path, 1 << 20, 2, header()).unwrap().dictionary_limit(3);
        let devices = ["a", "b", "c", "d", "e"];
        for (round, device) in (0_u64..).zip(devices) {
            let samples = [mem(level(round), round), rx(device, level(round), round)];
            writer.append(at(round), &samples, &[]).unwrap();
        }
        let rounds = read_all(&path);
        assert_eq!(rounds.len(), devices.len());
        for (round, device) in rounds.iter().zip(devices) {
            assert_eq!(round.samples[1].labels.get("device"), Some(device));
            assert_eq!(round.samples[0].metric.name(), "mem.used_percent");
        }
    }

    #[test]
    fn a_torn_last_line_ends_the_trace_instead_of_failing_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        writer.append(at(0), &[mem(1.0, 0)], &[]).unwrap();
        writer.append(at(1), &[mem(2.0, 1)], &[]).unwrap();
        let mut text = fs::read_to_string(&path).unwrap();
        text.truncate(text.len() - 12);
        fs::write(&path, text).unwrap();
        let mut reader = TraceReader::open(&path).unwrap();
        assert!(reader.next_observation().unwrap().is_some());
        assert!(reader.next_observation().unwrap().is_none());
        assert!(reader.truncated());
    }

    #[test]
    fn a_damaged_line_in_the_middle_is_an_error_with_its_number() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut writer = TraceWriter::create(&path, 1 << 20, 2, header()).unwrap();
        for round in 0..3 {
            writer.append(at(round), &[mem(1.0, round)], &[]).unwrap();
        }
        let mut all: Vec<String> =
            fs::read_to_string(&path).unwrap().lines().map(str::to_owned).collect();
        all[3] = "{\"trace\":\"tick\",\"at\":".to_owned();
        fs::write(&path, all.join("\n") + "\n").unwrap();
        let outcome: Result<Vec<_>, _> = TraceReader::open(&path).unwrap().collect();
        assert!(matches!(outcome, Err(TraceError::Decode { line: 4, .. })));
    }

    #[test]
    fn a_value_for_an_undeclared_series_is_rejected() {
        let text = format!(
            "{}\n{{\"trace\":\"tick\",\"at\":5,\"values\":[[9,1.0]]}}\n",
            serde_json::to_string(&serde_json::json!({
                "trace": "header", "schema": TRACE_SCHEMA, "version": "x", "boot_id": "b",
                "started_at": 1, "interval_ms": 1000, "resource": {}
            }))
            .unwrap()
        );
        let outcome: Result<Vec<_>, _> = TraceReader::new(Cursor::new(text)).unwrap().collect();
        assert!(matches!(outcome, Err(TraceError::UnknownSeries { line: 2, id: 9 })));
    }

    #[test]
    fn a_trace_must_start_with_a_supported_header() {
        assert!(matches!(TraceReader::new(Cursor::new("")), Err(TraceError::Empty)));
        assert!(matches!(
            TraceReader::new(Cursor::new("{\"trace\":\"tick\",\"at\":1,\"values\":[]}\n")),
            Err(TraceError::MissingHeader)
        ));
        let newer = serde_json::json!({
            "trace": "header", "schema": TRACE_SCHEMA + 1, "version": "x", "boot_id": "b",
            "started_at": 1, "interval_ms": 1000, "resource": {}
        });
        assert!(matches!(
            TraceReader::new(Cursor::new(format!("{newer}\n"))),
            Err(TraceError::Schema { found, supported })
                if found == TRACE_SCHEMA + 1 && supported == TRACE_SCHEMA
        ));
        assert!(matches!(
            TraceReader::new(Cursor::new("garbage\n")),
            Err(TraceError::Decode { line: 1, .. })
        ));
    }

    #[test]
    fn a_second_header_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        TraceWriter::create(&path, 1 << 20, 2, header())
            .unwrap()
            .append(at(0), &[mem(1.0, 0)], &[])
            .unwrap();
        let first = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{first}{first}")).unwrap();
        let outcome: Result<Vec<_>, _> = TraceReader::open(&path).unwrap().collect();
        assert!(matches!(outcome, Err(TraceError::RepeatedHeader { .. })));
    }

    #[test]
    fn a_missing_file_names_its_path() {
        let directory = tempfile::tempdir().unwrap();
        let error = TraceReader::open(directory.path().join("absent")).unwrap_err();
        assert!(error.to_string().contains("absent"));
    }

    #[test]
    fn the_header_keeps_the_interval_in_milliseconds() {
        let header = header();
        assert_eq!(header.interval(), Duration::from_secs(10));
        assert_eq!(header.schema, TRACE_SCHEMA);
    }
}
