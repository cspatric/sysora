#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::time::{Duration, Instant};

use sysora_agent::{TraceHeader, TraceWriter};
use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit};

const ROUNDS: u64 = 2_000;
const SERIES: u64 = 150;

fn samples(round: u64) -> Vec<Sample> {
    let metric = Metric::gauge("host.example_metric", Unit::Count);
    let at = Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000);
    (0..SERIES)
        .map(|series| {
            let value = f64::from(u32::try_from(series * 31 + round % 97).unwrap()) * 1.37;
            Sample::new(&metric, value, at).labeled(Labels::single("series", series.to_string()))
        })
        .collect()
}

#[test]
#[ignore = "timing, run with: cargo test --release -p sysora-agent --test recorder_cost -- --ignored --nocapture"]
fn a_round_of_150_series_is_recorded_in_well_under_a_millisecond() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.jsonl");
    let header = TraceHeader::new(
        "bench",
        "boot",
        Timestamp::from_unix_millis(1_700_000_000_000),
        Duration::from_secs(10),
        [].into(),
    );
    let mut writer = TraceWriter::create(&path, 1 << 30, 1, header).unwrap();
    let rounds: Vec<Vec<Sample>> = (0..ROUNDS).map(samples).collect();
    let started = Instant::now();
    for (round, round_samples) in (0_u64..).zip(&rounds) {
        let at = Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000);
        writer.append(at, round_samples, &[]).unwrap();
    }
    let elapsed = started.elapsed();
    let stats = writer.stats();
    let per_round_micros = elapsed.as_secs_f64() * 1e6 / f64::from(u32::try_from(ROUNDS).unwrap());
    let bytes_per_round = f64::from(u32::try_from(stats.bytes / ROUNDS).unwrap());
    println!(
        "{per_round_micros:.1} us and {bytes_per_round:.0} bytes per round of {SERIES} series"
    );
    assert!(per_round_micros < 1_000.0, "{per_round_micros} us per round");
    assert!(bytes_per_round < 4_096.0, "{bytes_per_round} bytes per round");
}
