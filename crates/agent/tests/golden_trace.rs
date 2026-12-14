#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::{TraceHeader, TraceReader, TraceWriter};
use sysora_collectors::Discontinuity;
use sysora_telemetry::{GapReason, Labels, Metric, Sample, SeriesKey, Timestamp, Unit};

const MEMORY: Metric = Metric::gauge("mem.used_percent", Unit::Percent);
const FILESYSTEM: Metric = Metric::gauge("fs.used_percent", Unit::Percent);
const RECEIVED: Metric = Metric::counter("net.rx_bytes_total", Unit::Bytes);
const UPDATE_VARIABLE: &str = "SYSORA_UPDATE_GOLDEN";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/trace-v1.jsonl")
}

fn at(round: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000)
}

fn header() -> TraceHeader {
    TraceHeader::new(
        "0.1.0-dev",
        "boot-golden",
        at(0),
        Duration::from_secs(10),
        [("host.name".to_owned(), "node-1".to_owned())].into(),
    )
}

fn round(index: u64, memory: f64, received: f64) -> Vec<Sample> {
    vec![
        Sample::new(&MEMORY, memory, at(index)),
        Sample::new(&FILESYSTEM, 71.5, at(index)).labeled(Labels::single("mount", "/")),
        Sample::new(&RECEIVED, received, at(index)).labeled(Labels::single("device", "eth0")),
    ]
}

fn write_trace(path: &Path) {
    let mut writer = TraceWriter::create(path, 1 << 20, 1, header()).unwrap();
    writer.append(at(0), &round(0, 40.0, 1_000.0), &[]).unwrap();
    writer.append(at(1), &round(1, 41.25, 2_500.0), &[]).unwrap();
    let reset = Discontinuity {
        key: SeriesKey::new("net.rx_bytes_total", Labels::single("device", "eth0")),
        reason: GapReason::CounterReset,
    };
    writer.append(at(2), &round(2, 42.5, 300.0), &[reset]).unwrap();
}

#[test]
fn the_writer_still_produces_the_committed_trace() {
    let directory = tempfile::tempdir().unwrap();
    let written = directory.path().join("trace.jsonl");
    write_trace(&written);
    if std::env::var_os(UPDATE_VARIABLE).is_some() {
        fs::create_dir_all(fixture().parent().unwrap()).unwrap();
        fs::copy(&written, fixture()).unwrap();
    }
    assert_eq!(
        fs::read_to_string(&written).unwrap(),
        fs::read_to_string(fixture()).unwrap(),
        "the trace format changed: bump TRACE_SCHEMA and regenerate with {UPDATE_VARIABLE}=1"
    );
}

#[test]
fn the_committed_trace_reads_back() {
    let reader = TraceReader::open(fixture()).unwrap();
    assert_eq!(reader.header(), &header());
    let rounds: Vec<_> = reader.collect::<Result<_, _>>().unwrap();
    assert_eq!(rounds.len(), 3);
    assert_eq!(rounds[2].samples, round(2, 42.5, 300.0));
    assert_eq!(rounds[2].discontinuities.len(), 1);
}
