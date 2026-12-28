#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use support::{Fixture, sysora_with, text};
use sysora_agent::{TraceHeader, TraceWriter};
use sysora_telemetry::{Metric, Sample, Timestamp, Unit, lossy_f64};

const START: u64 = 1_700_000_000_000;

fn write_series(path: &Path, rounds: u64, used: impl Fn(u64) -> f64) {
    let header = TraceHeader::new(
        "0.1.0-dev",
        "boot-test",
        Timestamp::from_unix_millis(START),
        Duration::from_secs(60),
        BTreeMap::new(),
    );
    let mut writer = TraceWriter::create(path, 1 << 22, 1, header).unwrap();
    let metric = Metric::gauge("mem.used_percent", Unit::Percent);
    for round in 0..rounds {
        let at = Timestamp::from_unix_millis(START + round * 60_000);
        writer.append(at, &[Sample::new(&metric, used(round), at)], &[]).unwrap();
    }
}

fn filling(fixture: &Fixture) -> PathBuf {
    let trace = fixture.root().join("trace.jsonl");
    write_series(&trace, 240, |round| 40.0 + 0.2 * lossy_f64(round));
    trace
}

fn predict(fixture: &Fixture, arguments: &[&str]) -> std::process::Output {
    let config = fixture.config("");
    let mut all = vec!["predict"];
    all.extend_from_slice(arguments);
    sysora_with(&config, &all)
}

#[test]
fn a_series_that_runs_out_inside_the_horizon_exits_with_code_three() {
    let fixture = Fixture::new();
    let trace = filling(&fixture);
    let output = predict(
        &fixture,
        &["--trace", trace.to_str().unwrap(), "--series", "mem.used_percent", "--json"],
    );
    assert_eq!(output.status.code(), Some(3), "{}{}", text(&output.stderr), text(&output.stdout));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["exhausting_within_horizon"], 1);
    let series = &report["series"][0];
    assert_eq!(series["series"], "mem.used_percent");
    assert_eq!(series["state"], "forecast");
    let median = series["prediction"]["verdict"]["time"]["median_seconds"].as_f64().unwrap();
    assert!((median - 3_660.0).abs() < 120.0, "{median}");
}

#[test]
fn a_series_that_stays_within_its_limit_for_the_horizon_exits_zero() {
    let fixture = Fixture::new();
    let trace = filling(&fixture);
    let output = predict(
        &fixture,
        &["--trace", trace.to_str().unwrap(), "--series", "mem.used_percent", "--horizon", "30m"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let shown = text(&output.stdout);
    assert!(shown.contains("not_exhausting_within_horizon"), "{shown}");
    assert!(
        shown.contains("0 of 1 series forecast to reach their limit within the horizon"),
        "{shown}"
    );
}

#[test]
fn a_constant_series_exits_zero_and_says_there_is_no_trend() {
    let fixture = Fixture::new();
    let trace = fixture.root().join("flat.jsonl");
    write_series(&trace, 240, |_| 55.0);
    let output =
        predict(&fixture, &["--trace", trace.to_str().unwrap(), "--series", "mem.used_percent"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).contains("no_trend"), "{}", text(&output.stdout));
}

#[test]
fn a_trace_that_does_not_exist_is_an_error_that_names_it() {
    let fixture = Fixture::new();
    let missing = fixture.root().join("absent.jsonl");
    let output = predict(&fixture, &["--trace", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("absent.jsonl"), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "");
}

#[test]
fn a_horizon_outside_its_bounds_is_a_usage_error() {
    let fixture = Fixture::new();
    let trace = filling(&fixture);
    for horizon in ["0s", "31d", "soon"] {
        let output = predict(&fixture, &["--trace", trace.to_str().unwrap(), "--horizon", horizon]);
        assert_eq!(output.status.code(), Some(2), "{horizon}");
        assert_eq!(text(&output.stdout), "");
    }
}

#[test]
fn predicting_never_writes_next_to_the_trace() {
    let fixture = Fixture::new();
    let trace = filling(&fixture);
    let before = fs::read(&trace).unwrap();
    let names = |dir: &Path| {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let config = fixture.config("");
    let listing = names(fixture.root());
    let output = sysora_with(
        &config,
        &["predict", "--trace", trace.to_str().unwrap(), "--series", "mem.used_percent"],
    );
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(fs::read(&trace).unwrap(), before);
    assert_eq!(names(fixture.root()), listing);
}

#[test]
fn the_help_lists_the_exit_codes() {
    let fixture = Fixture::new();
    let output = predict(&fixture, &["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let shown = text(&output.stdout);
    for needle in ["--trace", "--series", "--horizon", "--limit", "--json", "3"] {
        assert!(shown.contains(needle), "{needle} missing from\n{shown}");
    }
}
