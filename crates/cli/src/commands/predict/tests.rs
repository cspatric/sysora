use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sysora_agent::{Config, Header, Record, StatusFile, TraceHeader, TraceWriter};
use sysora_collectors::Discontinuity;
use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
use sysora_telemetry::{
    CapabilityReport, CapabilityState, GapReason, Labels, Metric, Reason, ReasonCode, Sample,
    SeriesKey, Timestamp, Unit, lossy_f64,
};

use super::source::Limits;
use super::{PredictError, default_lookback, run};
use crate::args::{Format, MethodChoice, PredictArgs};
use crate::{CliError, Outcome};

const BASE: u64 = 1_700_000_000_000;
const AVAIL: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);
const MEMORY: Metric = Metric::gauge("mem.available_bytes", Unit::Bytes);
const NOISE: Metric = Metric::gauge("cpu.usage_percent", Unit::Percent);
const HOUR: u64 = 3_600;

fn at(second: u64) -> Timestamp {
    Timestamp::from_unix_millis(BASE + second * 1_000)
}

fn mount(path: &str) -> Labels {
    Labels::single("mount", path.to_owned())
}

fn header() -> TraceHeader {
    TraceHeader::new("0.0.0-test", "boot-test", at(0), Duration::from_secs(60), BTreeMap::new())
}

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    fn trace(&self) -> PathBuf {
        self.dir.path().join("trace.jsonl")
    }

    fn config(&self) -> Config {
        let mut config = Config::default();
        config.status.path = self.dir.path().join("status.json");
        config.recorder.path = self.dir.path().join("missing-trace.jsonl");
        config
    }

    fn write_status(&self, capabilities: Vec<CapabilityReport>) {
        let host = crate::testing::Host::new();
        let sample = host.run_agent(&[(30, 3)]);
        let mut report = StatusFile::new(&sample.status.path).read().unwrap();
        report.capabilities = capabilities;
        StatusFile::new(self.dir.path().join("status.json")).write(&report).unwrap();
    }

    fn write_trace(&self, rounds: u64, step: u64, value: impl Fn(u64) -> f64) {
        write_trace(&self.trace(), rounds, step, value);
    }
}

fn write_trace(path: &Path, rounds: u64, step: u64, value: impl Fn(u64) -> f64) {
    let mut writer = TraceWriter::create(path, 1 << 24, 2, header()).unwrap();
    for round in 0..rounds {
        let when = at(round * step);
        let samples = [
            Sample::new(&AVAIL, value(round * step), when).labeled(mount("/")),
            Sample::new(&AVAIL, 5.0e8, when).labeled(mount("/var")),
            Sample::new(&NOISE, 12.0, when),
        ];
        writer.append(when, &samples, &[]).unwrap();
    }
}

fn args(trace: &Path) -> PredictArgs {
    PredictArgs {
        trace: Some(trace.to_path_buf()),
        records: Vec::new(),
        series: vec!["fs.avail_bytes".to_owned()],
        mount: Vec::new(),
        horizon: Duration::from_secs(48 * HOUR),
        lookback: Some(Duration::from_secs(6 * HOUR)),
        limit: None,
        method: MethodChoice::Auto,
        format: Format::Json,
        json: false,
    }
}

fn predict(config: &Config, args: &PredictArgs) -> (Outcome, Value, String) {
    predict_with(config, args, &Limits::default())
}

fn predict_with(config: &Config, args: &PredictArgs, limits: &Limits) -> (Outcome, Value, String) {
    let (outcome, text, notes) = try_predict(config, args, limits).unwrap();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    (outcome, json, notes)
}

fn try_predict(
    config: &Config,
    args: &PredictArgs,
    limits: &Limits,
) -> Result<(Outcome, String, String), CliError> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let outcome = run(config, args, limits, &mut out, &mut err)?;
    Ok((outcome, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap()))
}

fn series<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["series"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["series"] == name)
        .unwrap_or_else(|| panic!("no series {name} in {report}"))
}

const ROOT: &str = r#"fs.avail_bytes{mount="/"}"#;

#[test]
fn a_filling_disk_is_forecast_with_its_range_and_the_run_exits_with_the_exhaustion_code() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let (outcome, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(outcome, Outcome::Exhausting);
    assert_eq!(report["exhausting_within_horizon"], 1);
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "forecast");
    assert_eq!(root["limit"]["source"], "built_in");
    assert_eq!(root["limit"]["value"], 0.0);
    let prediction = &root["prediction"];
    let truth = 100_000.0 - 359.0 * 60.0;
    let median = prediction["verdict"]["time"]["median_seconds"].as_f64().unwrap();
    assert!((median - truth).abs() / truth < 0.02, "{median} against {truth}");
    assert!(prediction["verdict"]["time"]["earliest_seconds"].as_f64().unwrap() <= median);
    assert!(prediction["verdict"]["time"]["latest_seconds"].as_f64().unwrap() >= median);
    assert_eq!(prediction["model"], "theil_sen");
    assert_eq!(prediction["window"]["source"], "raw");
    assert_eq!(prediction["window"]["points"], 360);
    assert_eq!(prediction["assurance"]["confidence"], "medium");
    assert_eq!(prediction["assurance"]["downgrades"][0], "far_extrapolation");
    let other = series(&report, r#"fs.avail_bytes{mount="/var"}"#);
    assert_eq!(other["state"], "no_trend");
    assert_eq!(report["history"]["rounds"], 360);
    assert_eq!(report["history"]["files"], 1);
}

#[test]
fn a_fill_that_ends_inside_the_window_that_was_fitted_has_high_confidence() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 40.0 * lossy_f64(seconds));
    let (outcome, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(outcome, Outcome::Exhausting);
    let assurance = &series(&report, ROOT)["prediction"]["assurance"];
    assert_eq!(assurance["confidence"], "high");
    assert_eq!(assurance["downgrades"].as_array().unwrap().len(), 0);
}

#[test]
fn a_series_that_does_not_reach_its_limit_inside_the_horizon_exits_zero() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.horizon = Duration::from_secs(HOUR);
    let (outcome, report, _) = predict(&fixture.config(), &options);
    assert_eq!(outcome, Outcome::Success);
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "not_exhausting_within_horizon");
    assert_eq!(root["prediction"]["verdict"]["reason"], "beyond_horizon");
    assert!(root["prediction"]["verdict"]["time"]["median_seconds"].as_f64().unwrap() > 3_600.0);
}

#[test]
fn a_rising_series_moves_away_from_a_falling_limit() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 500_000.0 + 10.0 * lossy_f64(seconds));
    let (outcome, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(outcome, Outcome::Success);
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "not_exhausting_within_horizon");
    assert_eq!(root["prediction"]["verdict"]["reason"], "moving_away");
}

#[test]
fn a_short_history_says_how_short() {
    let fixture = Fixture::new();
    fixture.write_trace(12, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let (outcome, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(outcome, Outcome::Success);
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "insufficient_history");
    assert_eq!(root["unfitted"]["found_points"], 12);
    assert_eq!(root["unfitted"]["needed_points"], 30);
    assert!(root["prediction"].is_null());
    assert!(root["detail"].as_str().unwrap().contains("found 12 points"));
}

#[test]
fn a_constant_series_has_no_trend() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |_| 4_200_000.0);
    let (_, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "no_trend");
    assert_eq!(root["prediction"]["verdict"]["reason"], "constant");
}

#[test]
fn a_counter_reset_near_the_end_leaves_a_series_reset() {
    let fixture = Fixture::new();
    let mut writer = TraceWriter::create(fixture.trace(), 1 << 24, 2, header()).unwrap();
    let key = SeriesKey::new("fs.avail_bytes", mount("/"));
    for round in 0..360_u64 {
        let when = at(round * 60);
        let cut = if round == 350 {
            vec![Discontinuity { key: key.clone(), reason: GapReason::CounterReset }]
        } else {
            Vec::new()
        };
        let sample =
            Sample::new(&AVAIL, 1.0e6 - 10.0 * lossy_f64(round * 60), when).labeled(mount("/"));
        writer.append(when, &[sample], &cut).unwrap();
    }
    let (_, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "series_reset");
    assert_eq!(root["unfitted"]["reason"], "counter_reset");
    assert_eq!(root["unfitted"]["found_points"], 10);
}

#[test]
fn a_gap_in_the_history_that_leaves_too_little_is_a_gap_too_large() {
    let fixture = Fixture::new();
    let mut writer = TraceWriter::create(fixture.trace(), 1 << 24, 2, header()).unwrap();
    let seconds: Vec<u64> = (0..100)
        .map(|round| round * 60)
        .chain((0..12).map(|round| 100 * 60 + 6 * HOUR + round * 60))
        .collect();
    for second in seconds {
        let when = at(second);
        let sample =
            Sample::new(&AVAIL, 1.0e6 - 10.0 * lossy_f64(second), when).labeled(mount("/"));
        writer.append(when, &[sample], &[]).unwrap();
    }
    let mut options = args(&fixture.trace());
    options.lookback = Some(Duration::from_secs(12 * HOUR));
    let (_, report, _) = predict(&fixture.config(), &options);
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "gap_too_large");
    assert!(
        root["unfitted"]["gap_seconds"].as_f64().unwrap()
            > root["unfitted"]["allowed_seconds"].as_f64().unwrap()
    );
}

#[test]
fn a_series_that_stopped_before_the_end_of_the_history_is_not_forecast_from_stale_data() {
    let fixture = Fixture::new();
    let mut writer = TraceWriter::create(fixture.trace(), 1 << 24, 2, header()).unwrap();
    for round in 0..400_u64 {
        let when = at(round * 60);
        let mut samples = vec![Sample::new(&MEMORY, 2.0e9, when)];
        if round < 300 {
            samples.push(
                Sample::new(&AVAIL, 1.0e6 - 10.0 * lossy_f64(round * 60), when).labeled(mount("/")),
            );
        }
        writer.append(when, &samples, &[]).unwrap();
    }
    let (_, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    let root = series(&report, ROOT);
    assert_eq!(root["state"], "gap_too_large");
    assert!(root["detail"].as_str().unwrap().contains("before the end of the history"));
}

#[test]
fn the_default_selection_names_every_series_that_is_not_in_the_trace_with_its_reason() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let reason = Reason::new(ReasonCode::NotPresent, "no cgroup v2 hierarchy");
    fixture.write_status(vec![
        CapabilityReport {
            source: "cgroup".to_owned(),
            signal: None,
            state: CapabilityState::Unsupported,
            reason: Some(reason),
            since: at(0),
        },
        CapabilityReport {
            source: "memory".to_owned(),
            signal: None,
            state: CapabilityState::Available,
            reason: None,
            since: at(0),
        },
    ]);
    let mut options = args(&fixture.trace());
    options.series = Vec::new();
    let (outcome, report, _) = predict(&fixture.config(), &options);
    assert_eq!(outcome, Outcome::Exhausting);
    let cgroup = series(&report, "cgroup.memory_used_percent");
    assert_eq!(cgroup["state"], "series_missing");
    assert_eq!(cgroup["missing"]["cause"], "collector_unsupported");
    assert_eq!(cgroup["missing"]["collector"], "cgroup");
    assert!(cgroup["detail"].as_str().unwrap().contains("no cgroup v2 hierarchy"));
    let swap = series(&report, "swap.used_percent");
    assert_eq!(swap["state"], "series_missing");
    assert_eq!(swap["missing"]["cause"], "not_in_trace");
    assert_eq!(swap["missing"]["capability"], "available");
    let states: Vec<&str> = report["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["state"].as_str().unwrap())
        .collect();
    assert_eq!(states.iter().filter(|state| **state == "series_missing").count(), 4);
}

#[test]
fn a_status_file_that_cannot_be_read_does_not_stop_the_forecast() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.series = vec!["fs.avail_bytes".to_owned(), "swap.used_percent".to_owned()];
    let (_, report, notes) = predict(&fixture.config(), &options);
    assert!(notes.contains("status file cannot explain"), "{notes}");
    let swap = series(&report, "swap.used_percent");
    assert_eq!(swap["missing"]["cause"], "not_in_trace");
}

#[test]
fn a_mount_filter_keeps_the_series_of_those_mounts() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.mount = vec!["/var".to_owned()];
    let (outcome, report, _) = predict(&fixture.config(), &options);
    assert_eq!(outcome, Outcome::Success);
    let names: Vec<&str> = report["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["series"].as_str().unwrap())
        .collect();
    assert_eq!(names, [r#"fs.avail_bytes{mount="/var"}"#]);
    options.mount = vec!["/data".to_owned()];
    let (_, report, _) = predict(&fixture.config(), &options);
    let missing = series(&report, "fs.avail_bytes");
    assert_eq!(missing["state"], "series_missing");
    assert_eq!(missing["missing"]["cause"], "no_series_on_mounts");
}

#[test]
fn a_limit_given_on_the_command_line_replaces_the_built_in_one_and_takes_a_unit() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.mount = vec!["/".to_owned()];
    options.limit = Some("500KB".to_owned());
    let (_, report, _) = predict(&fixture.config(), &options);
    let root = series(&report, ROOT);
    assert_eq!(root["limit"]["source"], "option");
    assert_eq!(root["limit"]["value"], 500_000.0);
    assert_eq!(root["limit"]["heading"], "falling");
    let median = root["prediction"]["verdict"]["time"]["median_seconds"].as_f64().unwrap();
    let truth = (1.0e6 - 10.0 * 21_540.0 - 500_000.0) / 10.0;
    assert!((median - truth).abs() / truth < 0.02, "{median} against {truth}");
}

#[test]
fn a_limit_for_a_selection_of_several_metrics_is_refused() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.series = vec!["*".to_owned()];
    options.limit = Some("5".to_owned());
    let error = try_predict(&fixture.config(), &options, &Limits::default()).unwrap_err();
    assert!(
        matches!(error, CliError::Predict(PredictError::LimitNeedsOneMetric { count: 2, .. })),
        "{error}"
    );
    options.series = vec!["fs.avail_bytes".to_owned()];
    options.limit = Some("90%".to_owned());
    let error = try_predict(&fixture.config(), &options, &Limits::default()).unwrap_err();
    assert!(crate::error::report(&error).contains("does not fit fs.avail_bytes"), "{error}");
}

#[test]
fn a_selection_without_any_series_in_the_trace_still_reports_the_history() {
    let fixture = Fixture::new();
    fixture.write_trace(40, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.series = vec!["disk.*".to_owned()];
    options.limit = Some("5".to_owned());
    let error = try_predict(&fixture.config(), &options, &Limits::default()).unwrap_err();
    assert!(matches!(error, CliError::Predict(PredictError::LimitNeedsOneMetric { count: 0, .. })));
    options.limit = None;
    let (outcome, report, _) = predict(&fixture.config(), &options);
    assert_eq!(outcome, Outcome::Success);
    assert_eq!(series(&report, "disk.*")["state"], "series_missing");
    assert_eq!(report["history"]["rounds"], 40);
}

#[test]
fn a_day_of_history_that_the_raw_ring_cannot_hold_is_read_from_the_tier() {
    let fixture = Fixture::new();
    fixture.write_trace(1_800, 60, |seconds| 5.0e9 - 20_000.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.mount = vec!["/".to_owned()];
    options.lookback = Some(Duration::from_secs(24 * HOUR));
    options.horizon = Duration::from_secs(72 * HOUR);
    let narrow = Limits { raw_capacity: 360, ..Limits::default() };
    let (_, tiered, _) = predict_with(&fixture.config(), &options, &narrow);
    let from_tier = series(&tiered, ROOT);
    assert_eq!(from_tier["prediction"]["window"]["source"], "tier");
    assert_eq!(from_tier["prediction"]["window"]["resolution_seconds"], 60);
    let (_, raw, _) = predict(&fixture.config(), &options);
    let from_raw = series(&raw, ROOT);
    assert_eq!(from_raw["prediction"]["window"]["source"], "raw");
    let tier_median =
        from_tier["prediction"]["verdict"]["time"]["median_seconds"].as_f64().unwrap();
    let raw_median = from_raw["prediction"]["verdict"]["time"]["median_seconds"].as_f64().unwrap();
    assert!((tier_median - raw_median).abs() / raw_median < 0.005, "{tier_median} {raw_median}");
}

#[test]
fn two_days_of_a_daily_swing_are_modelled_and_the_report_says_so() {
    let fixture = Fixture::new();
    fixture.write_trace(432, 600, |seconds| {
        let day = lossy_f64(seconds) / 86_400.0;
        1.0e6 - 1.0 * lossy_f64(seconds) + 30_000.0 * (day * std::f64::consts::TAU).sin()
    });
    let mut options = args(&fixture.trace());
    options.mount = vec!["/".to_owned()];
    options.lookback = Some(Duration::from_secs(3 * 24 * HOUR));
    options.horizon = Duration::from_secs(30 * 24 * HOUR);
    let (_, report, _) = predict(&fixture.config(), &options);
    let root = series(&report, ROOT);
    assert_eq!(root["prediction"]["seasonality"]["state"], "applied");
    assert_eq!(root["prediction"]["seasonality"]["period_seconds"], 86_400.0);
}

#[test]
fn the_lookback_defaults_to_four_times_the_horizon_within_one_hour_and_seven_days() {
    assert_eq!(default_lookback(Duration::from_secs(60)), Duration::from_secs(HOUR));
    assert_eq!(default_lookback(Duration::from_secs(6 * HOUR)), Duration::from_secs(24 * HOUR));
    assert_eq!(
        default_lookback(Duration::from_secs(24 * HOUR)),
        Duration::from_secs(4 * 24 * HOUR)
    );
    assert_eq!(
        default_lookback(Duration::from_secs(30 * 24 * HOUR)),
        Duration::from_secs(7 * 24 * HOUR)
    );
}

#[test]
fn the_forecast_rules_of_the_agent_are_shown_beside_the_series_they_judged() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let finding = |observer: &str, rule: &str, metric: &str, phase: Phase, second: u64| Finding {
        at: at(second),
        observer: observer.to_owned(),
        rule: rule.to_owned(),
        domain: Domain::Storage,
        severity: Severity::Warning,
        phase,
        subject: Subject {
            metric: metric.to_owned(),
            labels: BTreeMap::from([("mount".to_owned(), "/".to_owned())]),
        },
        summary: "will reach 0 in about 6h".to_owned(),
        evidence: BTreeMap::from([("seconds_remaining".to_owned(), 21_600.0)]),
        windows: Vec::new(),
    };
    let record = |finding: Finding| {
        serde_json::to_string(&Record::Finding {
            header: Header::new("boot", 1),
            resource: BTreeMap::new(),
            finding,
        })
        .unwrap()
    };
    let lines = [
        record(finding(
            "forecast",
            "storage.filesystem_forecast",
            "fs.avail_bytes",
            Phase::Raised,
            20_000,
        )),
        record(finding("threshold", "storage.full", "fs.avail_bytes", Phase::Raised, 20_100)),
        record(finding(
            "forecast",
            "storage.filesystem_forecast",
            "fs.used_percent",
            Phase::Raised,
            20_200,
        )),
    ];
    let records = fixture.dir.path().join("records.jsonl");
    fs::write(&records, lines.join("\n") + "\n").unwrap();
    let mut options = args(&fixture.trace());
    options.mount = vec!["/".to_owned()];
    options.records = vec![records.clone()];
    let (_, report, _) = predict(&fixture.config(), &options);
    let root = series(&report, ROOT);
    let agent = root["agent"].as_array().unwrap();
    assert_eq!(agent.len(), 1);
    assert_eq!(agent[0]["rule"], "storage.filesystem_forecast");
    assert_eq!(agent[0]["phase"], "raised");
    assert_eq!(agent[0]["seconds_remaining"], 21_600.0);
    options.format = Format::Text;
    let (_, text, _) = try_predict(&fixture.config(), &options, &Limits::default()).unwrap();
    assert!(text.contains("what the agent said, from the records"), "{text}");
    assert!(text.contains("storage.filesystem_forecast raised warning"), "{text}");
    options.records = vec![fixture.dir.path().join("nothing.jsonl")];
    let (_, _, notes) = try_predict(&fixture.config(), &options, &Limits::default()).unwrap();
    assert!(notes.contains("none of the records files exists"), "{notes}");
}

#[test]
fn the_text_report_is_a_table_with_the_reasons_below_it() {
    let fixture = Fixture::new();
    fixture.write_trace(360, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.format = Format::Text;
    options.series = vec!["fs.avail_bytes".to_owned(), "swap.used_percent".to_owned()];
    let (outcome, text, _) = try_predict(&fixture.config(), &options, &Limits::default()).unwrap();
    assert_eq!(outcome, Outcome::Exhausting);
    for needle in [
        "history   1 file, 360 rounds",
        "forecast  up to 2d ahead of the end of the history, fitting the last 6h, method auto",
        "SERIES",
        "TIME TO LIMIT",
        "CONFIDENCE",
        r#"fs.avail_bytes{mount="/"}"#,
        "theil_sen over 5h 59m (360 points, raw samples)",
        "\nwhy\n",
        "swap.used_percent: the trace holds no samples named swap.used_percent",
        "1 of 3 series forecast to reach their limit within the horizon",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
}

#[test]
fn the_json_flag_and_the_format_option_print_the_same_report() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut by_format = args(&fixture.trace());
    by_format.format = Format::Json;
    let mut by_flag = args(&fixture.trace());
    by_flag.format = Format::Text;
    by_flag.json = true;
    let limits = Limits::default();
    let first = try_predict(&fixture.config(), &by_format, &limits).unwrap().1;
    let second = try_predict(&fixture.config(), &by_flag, &limits).unwrap().1;
    assert_eq!(first, second);
    assert!(first.starts_with('{'));
}

#[test]
fn nothing_is_written_next_to_the_trace() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let listing = |dir: &Path| {
        let mut entries: Vec<(String, u64)> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (entry.file_name().to_string_lossy().into_owned(), entry.metadata().unwrap().len())
            })
            .collect();
        entries.sort();
        entries
    };
    let before = listing(fixture.dir.path());
    let _ = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(listing(fixture.dir.path()), before);
}

#[test]
fn without_a_trace_option_the_recorder_of_the_configuration_is_read() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.trace = None;
    let mut config = fixture.config();
    let refused = try_predict(&config, &options, &Limits::default()).unwrap_err();
    assert!(matches!(refused, CliError::Predict(PredictError::NoRecorder)), "{refused}");
    config.recorder.path = fixture.trace();
    let (_, report, _) = predict(&config, &options);
    assert_eq!(report["history"]["rounds"], 60);
    config.recorder.path = fixture.dir.path().join("missing-trace.jsonl");
    config.recorder.enabled = true;
    let missing = try_predict(&config, &options, &Limits::default()).unwrap_err();
    assert!(crate::error::report(&missing).contains("there is no trace at"), "{missing}");
}

#[test]
fn a_directory_is_read_as_the_trace_it_holds() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(fixture.dir.path());
    options.trace = Some(fixture.dir.path().to_path_buf());
    let (_, report, _) = predict(&fixture.config(), &options);
    assert_eq!(report["history"]["rounds"], 60);
}

#[test]
fn series_beyond_the_cap_are_counted_in_a_note() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut options = args(&fixture.trace());
    options.series = vec!["fs.avail_bytes".to_owned()];
    let limits = Limits { max_series: 1, ..Limits::default() };
    let (_, report, _) = predict_with(&fixture.config(), &options, &limits);
    assert_eq!(report["series"].as_array().unwrap().len(), 1);
    let notes = report["notes"].as_array().unwrap();
    assert!(
        notes[0].as_str().unwrap().contains("1 more series matched and were not read"),
        "{notes:?}"
    );
}

#[test]
fn a_trace_cut_short_is_reported_not_refused() {
    let fixture = Fixture::new();
    fixture.write_trace(60, 60, |seconds| 1_000_000.0 - 10.0 * lossy_f64(seconds));
    let mut text = fs::read_to_string(fixture.trace()).unwrap();
    text.push_str("{\"tick\":");
    fs::write(fixture.trace(), text).unwrap();
    let (_, report, _) = predict(&fixture.config(), &args(&fixture.trace()));
    assert_eq!(report["history"]["truncated"], true);
    assert_eq!(report["history"]["rounds"], 60);
}
