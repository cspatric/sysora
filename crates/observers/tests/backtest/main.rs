#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

mod recorded;
mod score;
mod synthetic;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use recorded::{Plan, Recorded, Tally as Replayed, evaluate, read};
use score::{Forecaster, Tally, call, fraction, median, percent, rate};
use synthetic::{Class, HORIZON};
use sysora_observers::trend::{Settings, exhaustion_limit};

const QUICK_CASES: u64 = 6;
const FULL_CASES: u64 = 400;
const SEED_STRIDE: u64 = 1_000_003;

struct Row {
    class: Class,
    tallies: Vec<(Forecaster, Tally)>,
    exhausting: usize,
}

impl Row {
    fn of(&self, who: Forecaster) -> &Tally {
        &self.tallies.iter().find(|(candidate, _)| *candidate == who).unwrap().1
    }
}

fn seed_of(class: Class, index: u64) -> u64 {
    let position = Class::ALL.iter().position(|candidate| *candidate == class).unwrap();
    (position as u64 + 1) * SEED_STRIDE + index
}

fn run(classes: &[Class], cases: u64) -> Vec<Row> {
    let horizon = Duration::from_secs_f64(HORIZON);
    classes
        .iter()
        .map(|&class| {
            let mut tallies: Vec<(Forecaster, Tally)> =
                Forecaster::ALL.iter().map(|who| (*who, Tally::default())).collect();
            let mut exhausting = 0;
            for index in 0..cases {
                let case = class.make(seed_of(class, index));
                exhausting +=
                    usize::from(case.truth.seconds.is_some_and(|seconds| seconds <= HORIZON));
                for (who, tally) in &mut tallies {
                    let answer = call(*who, &case, horizon);
                    tally.add(&case, &answer, HORIZON);
                }
            }
            Row { class, tallies, exhausting }
        })
        .collect()
}

fn coverage(hits: usize, cases: usize) -> String {
    if cases == 0 {
        return "-".to_owned();
    }
    format!("{} (n={cases})", percent(rate(hits, cases)))
}

fn table(text: &mut String, title: &str, header: &[&str], rows: &[Vec<String>]) {
    writeln!(text, "\n{title}\n").unwrap();
    writeln!(text, "| {} |", header.join(" | ")).unwrap();
    writeln!(text, "|{}", " --- |".repeat(header.len())).unwrap();
    for row in rows {
        writeln!(text, "| {} |", row.join(" | ")).unwrap();
    }
}

const AUTO_ROBUST_DAMPED: [Forecaster; 3] =
    [Forecaster::Auto, Forecaster::Robust, Forecaster::Damped];

fn answers(text: &mut String, rows: &[Row]) {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let auto = row.of(Forecaster::Auto);
            let accelerating = auto.curvature.get("accelerating").copied().unwrap_or(0);
            vec![
                row.class.name().to_owned(),
                auto.cases.to_string(),
                percent(rate(row.exhausting, auto.cases)),
                percent(rate(auto.state("forecast"), auto.cases)),
                percent(rate(auto.state("not_exhausting_within_horizon"), auto.cases)),
                percent(rate(auto.state("no_trend"), auto.cases)),
                percent(rate(auto.cases - auto.answered(), auto.cases)),
                percent(rate(accelerating, auto.answered())),
            ]
        })
        .collect();
    let header = [
        "class",
        "cases",
        "truly exhausting",
        "forecast",
        "not exhausting",
        "no trend",
        "no answer",
        "flagged accelerating",
    ];
    table(text, "answers of the default method (auto)", &header, &cells);
}

fn intervals(text: &mut String, rows: &[Row]) {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut cells = vec![row.class.name().to_owned()];
            for who in AUTO_ROBUST_DAMPED {
                let tally = row.of(who);
                cells.push(coverage(tally.interval_hits, tally.interval_cases));
            }
            for who in AUTO_ROBUST_DAMPED {
                let tally = row.of(who);
                cells.push(coverage(tally.horizon_hits, tally.horizon_cases));
            }
            cells
        })
        .collect();
    let header = [
        "class",
        "time to limit: auto",
        "robust",
        "damped",
        "value at horizon: auto",
        "robust",
        "damped",
    ];
    table(text, "how often the truth fell inside the 80% interval (target 80%)", &header, &cells);
}

fn calls(text: &mut String, rows: &[Row]) {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut cells = vec![row.class.name().to_owned()];
            for who in
                [Forecaster::Auto, Forecaster::Robust, Forecaster::Damped, Forecaster::LinearFit]
            {
                cells.push(percent(row.of(who).alarms.false_alarm_rate()));
            }
            for who in Forecaster::ALL {
                cells.push(percent(row.of(who).alarms.miss_rate()));
            }
            cells
        })
        .collect();
    let header = [
        "class",
        "false alarms: auto",
        "robust",
        "damped",
        "linear fit",
        "misses: auto",
        "robust",
        "damped",
        "linear fit",
        "last value",
    ];
    let title = "exhaustion inside the horizon: false alarms among the cases that do not exhaust, misses among those that do";
    table(text, title, &header, &cells);
}

fn errors(text: &mut String, rows: &[Row]) {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut cells = vec![row.class.name().to_owned()];
            for who in [Forecaster::Auto, Forecaster::LinearFit] {
                cells.push(fraction(median(&row.of(who).time_errors)));
            }
            for who in [Forecaster::Auto, Forecaster::LinearFit, Forecaster::LastValue] {
                cells.push(fraction(median(&row.of(who).value_errors)));
            }
            cells
        })
        .collect();
    let header = ["class", "time: auto", "linear fit", "value: auto", "linear fit", "last value"];
    let title = "median error: time to limit as a fraction of the true time, value at the horizon as a fraction of the headroom";
    table(text, title, &header, &cells);
}

fn render(cases: u64, rows: &[Row]) -> String {
    let mut text = format!(
        "synthetic backtest: {cases} cases per class, horizon 24 h, 6 h of history (3 d for the daily classes)\n"
    );
    answers(&mut text, rows);
    intervals(&mut text, rows);
    calls(&mut text, rows);
    errors(&mut text, rows);
    let header = ["label", "cases", "covered by the 80% interval", "median time error"];
    let title = "confidence label of the default method against what happened, over every class with a true time to limit";
    table(&mut text, title, &header, &calibration(rows));
    text
}

fn calibration(rows: &[Row]) -> Vec<Vec<String>> {
    ["high", "medium", "low"]
        .iter()
        .map(|label| {
            let (mut cases, mut covered, mut errors) = (0, 0, Vec::new());
            for row in rows {
                if let Some(entry) = row.of(Forecaster::Auto).confidence.get(label) {
                    cases += entry.cases;
                    covered += entry.covered;
                    errors.extend_from_slice(&entry.errors);
                }
            }
            vec![
                (*label).to_owned(),
                cases.to_string(),
                coverage(covered, cases),
                fraction(median(&errors)),
            ]
        })
        .collect()
}

fn row(rows: &[Row], class: Class) -> &Row {
    rows.iter().find(|row| row.class == class).unwrap()
}

#[test]
fn the_generators_are_deterministic_and_say_what_the_truth_is() {
    for class in Class::ALL {
        let first = class.make(7);
        let second = class.make(7);
        assert_eq!(first.points, second.points, "{}", class.name());
        assert_eq!(first.truth, second.truth, "{}", class.name());
        assert_ne!(first.points, class.make(8).points, "{}", class.name());
    }
    for index in 0..25 {
        let linear = Class::LinearFill.make(seed_of(Class::LinearFill, index));
        let seconds = linear.truth.seconds.unwrap();
        assert!((0.25 * HORIZON..=4.0 * HORIZON).contains(&seconds), "{seconds}");
        for class in [Class::Saturating, Class::Sawtooth, Class::DailyCycle, Class::StepFlat] {
            assert_eq!(class.make(seed_of(class, index)).truth.seconds, None, "{}", class.name());
        }
        for class in [Class::Exponential, Class::StepThenClimb, Class::CounterReset] {
            let seconds = class.make(seed_of(class, index)).truth.seconds.unwrap();
            assert!(
                (0.25 * HORIZON * 0.99..=4.0 * HORIZON * 1.01).contains(&seconds),
                "{}",
                class.name()
            );
        }
        let reset = Class::CounterReset.make(seed_of(Class::CounterReset, index));
        assert!(reset.history.cut.is_some());
        assert!(reset.history.points.len() < reset.points.len());
    }
}

#[test]
fn the_baselines_are_what_they_say() {
    let case = Class::LinearFill.make(3);
    let exact = score::least_squares(&case.points).unwrap();
    let truth = case.truth.seconds.unwrap();
    let horizon = Duration::from_secs_f64(HORIZON);
    let fit = call(Forecaster::LinearFit, &case, horizon);
    let seconds = fit.median.unwrap();
    assert!((seconds - truth).abs() / truth < 0.2, "{seconds} against {truth}");
    assert!(exact.1 < 0.0);
    let last = call(Forecaster::LastValue, &case, horizon);
    assert!(!last.alarm);
    assert_eq!(last.horizon_value, case.points.last().map(|point| point.value));
    assert_eq!(last.median, None);
}

#[test]
fn the_quick_backtest_is_reproducible_and_covers_every_class() {
    let first = run(&Class::ALL, QUICK_CASES);
    let text = render(QUICK_CASES, &first);
    assert_eq!(text, render(QUICK_CASES, &run(&Class::ALL, QUICK_CASES)));
    assert_eq!(first.len(), Class::ALL.len());
    for row in &first {
        for (_, tally) in &row.tallies {
            assert_eq!(tally.cases, usize::try_from(QUICK_CASES).unwrap());
        }
    }
    println!("{text}");
}

#[test]
fn a_clean_linear_fill_is_forecast_with_an_honest_interval() {
    let rows = run(&[Class::LinearFill], 40);
    let linear = row(&rows, Class::LinearFill);
    let auto = linear.of(Forecaster::Auto);
    let covered = rate(auto.interval_hits, auto.interval_cases).unwrap();
    assert!((0.6..=0.97).contains(&covered), "{covered}");
    let error = median(&auto.time_errors).unwrap();
    let naive = median(&linear.of(Forecaster::LastValue).value_errors).unwrap();
    let ours = median(&auto.value_errors).unwrap();
    assert!(error < 0.15, "{error}");
    assert!(ours < naive, "{ours} against {naive}");
}

#[test]
fn a_saturating_series_is_not_called_exhausting_and_a_straight_line_calls_it() {
    let rows = run(&[Class::Saturating], 40);
    let saturating = row(&rows, Class::Saturating);
    let auto = saturating.of(Forecaster::Auto).alarms.false_alarm_rate().unwrap();
    let line = saturating.of(Forecaster::LinearFit).alarms.false_alarm_rate().unwrap();
    assert!(auto <= 0.25, "{auto}");
    assert!(line >= 0.75, "{line}");
}

#[test]
fn a_flagged_reset_is_never_averaged_into_the_trend() {
    let rows = run(&[Class::CounterReset], 40);
    let reset = row(&rows, Class::CounterReset);
    let auto = reset.of(Forecaster::Auto);
    assert_eq!(auto.alarms.false_alarms, 0);
    let ours = auto.alarms.miss_rate().unwrap();
    let line = reset.of(Forecaster::LinearFit).alarms.miss_rate().unwrap();
    assert!(ours < line, "{ours} against {line}");
    assert!(auto.cases > auto.answered());
}

#[test]
fn a_series_without_a_trend_keeps_the_value_it_has() {
    let rows = run(&[Class::DailyCycle, Class::Sawtooth], 20);
    for class in [Class::DailyCycle, Class::Sawtooth] {
        let class_row = row(&rows, class);
        let ours = median(&class_row.of(Forecaster::Auto).value_errors).unwrap();
        let line = median(&class_row.of(Forecaster::LinearFit).value_errors).unwrap();
        assert!(ours <= line, "{}: {ours} against {line}", class.name());
    }
}

#[test]
#[ignore = "full scale, run with: cargo test --release -p sysora-observers --test backtest -- --ignored --nocapture"]
fn the_full_synthetic_backtest_reports_every_class() {
    println!("{}", render(FULL_CASES, &run(&Class::ALL, FULL_CASES)));
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

fn replay(series: &[Recorded], plan: &Plan, tallies: &mut BTreeMap<String, Replayed>) {
    for recorded in series {
        if let Some(limit) = exhaustion_limit(&recorded.metric) {
            evaluate(recorded, &limit, plan, tallies.entry(recorded.metric.clone()).or_default());
        }
    }
}

fn ramp(from: f64, per_hour: f64, hours: f64, step_seconds: f64) -> Recorded {
    let count = (hours * 3_600.0 / step_seconds).round() as u64;
    Recorded {
        metric: "mem.used_percent".to_owned(),
        points: (0..=count)
            .map(|index| {
                let seconds = score::count(index) * step_seconds;
                (
                    1_700_000_000_000 + (seconds * 1_000.0) as u64,
                    from + per_hour * seconds / 3_600.0,
                )
            })
            .collect(),
    }
}

#[test]
fn a_recording_is_read_whatever_the_ids_of_its_series_in_each_file() {
    let first = "{\"trace\":\"header\"}\n{\"trace\":\"series\",\"id\":0,\"metric\":\"mem.used_percent\",\"labels\":{}}\n{\"trace\":\"series\",\"id\":1,\"metric\":\"fs.avail_bytes\",\"labels\":{\"mount\":\"/\"}}\n{\"trace\":\"tick\",\"at\":1000,\"values\":[[0,10.0],[1,500.0]]}\nnot json\n{\"trace\":\"tick\",\"at\":2000,\"values\":[[0,11.0],[7,1.0]]}\n";
    let second = "{\"trace\":\"series\",\"id\":0,\"metric\":\"fs.avail_bytes\",\"labels\":{\"mount\":\"/\"}}\n{\"trace\":\"series\",\"id\":5,\"metric\":\"mem.used_percent\",\"labels\":{}}\n{\"trace\":\"tick\",\"at\":3000,\"values\":[[0,490.0],[5,12.0]]}\n";
    let mut by_key = BTreeMap::new();
    recorded::absorb(first, &mut by_key);
    recorded::absorb(second, &mut by_key);
    let memory = by_key.values().find(|series| series.metric == "mem.used_percent").unwrap();
    assert_eq!(memory.points, [(1_000, 10.0), (2_000, 11.0), (3_000, 12.0)]);
    let disk = by_key.values().find(|series| series.metric == "fs.avail_bytes").unwrap();
    assert_eq!(disk.points, [(1_000, 500.0), (3_000, 490.0)]);
    assert_eq!(by_key.len(), 2);
}

#[test]
fn a_rolling_replay_alarms_on_a_ramp_that_reaches_the_limit_and_not_on_a_flat_series() {
    let plan = Plan {
        horizon: 3_600.0,
        lookback: 4.0 * 3_600.0,
        stride: 1_800.0,
        settings: Settings::default(),
    };
    let mut tallies = BTreeMap::new();
    replay(&[ramp(20.0, 8.0, 12.0, 30.0)], &plan, &mut tallies);
    let rising = &tallies["mem.used_percent"];
    assert!(rising.reached > 0);
    assert!(rising.core.hits > 0, "{rising:?}");
    assert_eq!(rising.core.false_alarms, 0);
    let mut flat = BTreeMap::new();
    replay(&[ramp(40.0, 0.0, 12.0, 30.0)], &plan, &mut flat);
    let quiet = &flat["mem.used_percent"];
    assert_eq!(quiet.reached, 0);
    assert_eq!(quiet.core.false_alarms, 0);
    assert_eq!(quiet.state("no_trend"), quiet.origins);
}

#[test]
#[ignore = "needs a recording of a server: SYSORA_BACKTEST_SERVER_TRACE=<path of its trace.jsonl>, run with --release --ignored --nocapture"]
fn a_recording_of_a_real_server_is_replayed_as_a_rolling_backtest() {
    let Some(base) = env_path("SYSORA_BACKTEST_SERVER_TRACE") else {
        println!("skipped: SYSORA_BACKTEST_SERVER_TRACE is not set");
        return;
    };
    let rotated = PathBuf::from(format!("{}.1", base.display()));
    let files: Vec<PathBuf> = if rotated.exists() { vec![rotated, base] } else { vec![base] };
    let series = read(&files);
    let hours = series
        .iter()
        .filter_map(|recorded| Some(recorded.points.last()?.0 - recorded.points.first()?.0))
        .max()
        .map_or(0.0, |millis| score::count(millis) / 3_600_000.0);
    let limited =
        series.iter().filter(|recorded| exhaustion_limit(&recorded.metric).is_some()).count();
    println!(
        "recording of a real server: {hours:.1} h, {} series, {limited} of them with a built-in limit",
        series.len()
    );
    for (title, horizon, lookback, stride) in [
        ("1 h ahead from the last 4 h, every 30 min", 1.0, 4.0, 0.5),
        ("6 h ahead from the last 12 h, every hour", 6.0, 12.0, 1.0),
    ] {
        let plan = Plan {
            horizon: horizon * 3_600.0,
            lookback: lookback * 3_600.0,
            stride: stride * 3_600.0,
            settings: Settings::default(),
        };
        let mut tallies = BTreeMap::new();
        replay(&series, &plan, &mut tallies);
        println!("{}", recorded::render(title, &tallies));
    }
}

#[test]
#[ignore = "needs the Lab recordings: SYSORA_BACKTEST_LAB_RUNS=<directory of the runs>, run with --release --ignored --nocapture"]
fn the_lab_recordings_are_replayed_as_a_rolling_backtest() {
    let Some(dir) = env_path("SYSORA_BACKTEST_LAB_RUNS") else {
        println!("skipped: SYSORA_BACKTEST_LAB_RUNS is not set");
        return;
    };
    let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let run = entry.unwrap().path();
        let trace = run.join("trace.jsonl");
        if !trace.exists() {
            continue;
        }
        let name = run.file_name().unwrap().to_string_lossy().into_owned();
        let group = name.rsplit_once('-').map_or_else(|| name.clone(), |(head, _)| head.to_owned());
        groups.entry(group).or_default().push(trace);
    }
    let plan = Plan {
        horizon: 30.0,
        lookback: 120.0,
        stride: 5.0,
        settings: Settings::default().needing(20, Duration::from_secs(20)),
    };
    for (group, files) in groups {
        let mut tallies = BTreeMap::new();
        for file in &files {
            replay(&read(std::slice::from_ref(file)), &plan, &mut tallies);
        }
        let title = format!(
            "Lab runs of the condition {group}, {} runs, 30 s ahead from the last 2 min",
            files.len()
        );
        println!("{}", recorded::render(&title, &tallies));
    }
}
