#![allow(
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_agent::{Agent, CalibrationMode, Config, MemorySink, ModelsConfig, Record, TraceReader};
use sysora_observers::{CalibrationState, Finding, Phase};
use sysora_telemetry::{Labels, SeriesKey, Timestamp};

const OOM_METRICS: [&str; 2] = ["vm.oom_kills_total", "cgroup.memory_oom_kills_total"];
const LOOKBACK: Duration = Duration::from_secs(600);
const HOUR_MS: f64 = 3_600_000.0;

struct Arm {
    name: String,
    models: ModelsConfig,
}

struct Run {
    findings: Vec<Finding>,
    memory: HashMap<u64, f64>,
    oom_events: BTreeSet<u64>,
    first: u64,
    last: u64,
    final_states: Vec<(String, CalibrationState, Option<f64>, u64)>,
    evaluated: BTreeMap<String, (u64, u64)>,
    loaded: usize,
    rejected: usize,
    scores: BTreeMap<String, Vec<f64>>,
}

fn pack_dir() -> PathBuf {
    env::var("SYSORA_EVAL_PACK").map_or_else(
        |_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/sysora-trained"),
        PathBuf::from,
    )
}

fn traces() -> Vec<PathBuf> {
    env::var("SYSORA_EVAL_TRACES")
        .unwrap_or_default()
        .split(':')
        .filter(|part| !part.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn warmups() -> Vec<Duration> {
    env::var("SYSORA_EVAL_WARMUPS")
        .unwrap_or_else(|_| "6h,12h".to_owned())
        .split(',')
        .map(|text| sysora_telemetry::duration::parse(text.trim()).unwrap())
        .collect()
}

fn margins() -> Vec<f64> {
    env::var("SYSORA_EVAL_MARGINS")
        .unwrap_or_else(|_| "1.0".to_owned())
        .split(',')
        .map(|text| text.trim().parse().unwrap())
        .collect()
}

fn quantiles() -> Vec<f64> {
    env::var("SYSORA_EVAL_QUANTILES")
        .unwrap_or_else(|_| "0.99".to_owned())
        .split(',')
        .map(|text| text.trim().parse().unwrap())
        .collect()
}

fn models(
    calibration: CalibrationMode,
    warmup: Duration,
    quantile: f64,
    margin: f64,
) -> ModelsConfig {
    ModelsConfig {
        enabled: true,
        dir: pack_dir(),
        calibration,
        warmup,
        host_quantile: quantile,
        host_margin: margin,
        ..ModelsConfig::default()
    }
}

fn arms() -> Vec<Arm> {
    let mut arms = vec![Arm {
        name: "pack".to_owned(),
        models: models(CalibrationMode::Pack, Duration::from_secs(3_600), 0.99, 1.0),
    }];
    for warmup in warmups() {
        for quantile in quantiles() {
            for margin in margins() {
                arms.push(Arm {
                    name: format!(
                        "host warmup={}h quantile={quantile} margin={margin}",
                        warmup.as_secs() / 3_600
                    ),
                    models: models(CalibrationMode::Host, warmup, quantile, margin),
                });
            }
        }
    }
    arms
}

fn replay(files: &[PathBuf], arm: &Arm) -> Run {
    let mut readers: Vec<_> = files.iter().map(|path| TraceReader::open(path).unwrap()).collect();
    let header = readers[0].header().clone();
    let sink = MemorySink::new();
    let config = Config { models: arm.models.clone(), ..Config::default() };
    let mut agent = Agent::builder(config).replaying(&header).sink(sink.clone()).build().unwrap();
    let (loaded, rejected) = (agent.models().loaded_count(), agent.models().rejected_count());
    let mut memory = HashMap::new();
    let mut oom_events = BTreeSet::new();
    let mut counters: HashMap<String, f64> = HashMap::new();
    let mut scores: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let (mut first, mut last) = (0, 0);
    for reader in &mut readers {
        while let Some(observation) = reader.next_observation().unwrap() {
            let at = observation.at.as_unix_millis();
            if first == 0 {
                first = at;
            }
            last = at;
            for sample in &observation.samples {
                let name = sample.metric.name();
                if name == "mem.used_percent" {
                    memory.insert(at, sample.value);
                }
                if OOM_METRICS.contains(&name) {
                    let key = format!("{name}{:?}", sample.labels);
                    if let Some(before) = counters.insert(key, sample.value)
                        && sample.value > before
                    {
                        oom_events.insert(at);
                    }
                }
            }
            agent.replay(&observation);
            for id in ["nano-cpu", "nano-io", "nano-memory"] {
                let key = SeriesKey::new("model.score", Labels::single("model", id));
                if let Some(score) = agent.store().latest_value(&key) {
                    scores.entry(id.to_owned()).or_default().push(score);
                }
            }
        }
    }
    let status = agent.status(Timestamp::from_unix_millis(last));
    let final_states = status
        .calibration
        .iter()
        .flat_map(|calibration| calibration.outputs.iter())
        .map(|output| (output.model.clone(), output.state, output.learned, output.held_back))
        .collect();
    let evaluated = status
        .observers
        .iter()
        .filter(|observer| observer.name.starts_with("model:"))
        .map(|observer| (observer.name.clone(), (observer.evaluated, observer.insufficient)))
        .collect();
    agent.stop();
    let findings = sink
        .take()
        .into_iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } => Some(finding),
            _ => None,
        })
        .collect();
    Run {
        findings,
        memory,
        oom_events,
        first,
        last,
        final_states,
        evaluated,
        loaded,
        rejected,
        scores,
    }
}

fn open_intervals(findings: &[Finding], model: bool, end: u64) -> Vec<(u64, u64)> {
    let mut open: HashMap<String, u64> = HashMap::new();
    let mut spans = Vec::new();
    for finding in findings.iter().filter(|finding| (finding.observer == "model") == model) {
        let key = format!("{}|{}|{:?}", finding.observer, finding.rule, finding.subject.labels);
        let at = finding.at.as_unix_millis();
        match finding.phase {
            Phase::Raised => {
                open.entry(key).or_insert(at);
            }
            Phase::Cleared => {
                if let Some(start) = open.remove(&key) {
                    spans.push((start, at));
                }
            }
            Phase::Updated => {}
        }
    }
    spans.extend(open.into_values().map(|start| (start, end)));
    spans
}

fn covered(spans: &[(u64, u64)], event: u64) -> bool {
    let from = event.saturating_sub(u64::try_from(LOOKBACK.as_millis()).unwrap());
    spans.iter().any(|(start, end)| *start <= event && *end >= from)
}

fn report(arm: &str, run: &Run, cutoff: u64, label: &str) {
    let hours = (run.last.saturating_sub(cutoff)) as f64 / HOUR_MS;
    let mut raised: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for finding in &run.findings {
        let at = finding.at.as_unix_millis();
        if finding.observer != "model" || finding.phase != Phase::Raised || at < cutoff {
            continue;
        }
        let entry = raised.entry(finding.rule.as_str()).or_default();
        entry.0 += 1;
        let below = run.memory.get(&at).is_some_and(|used| *used < 50.0);
        entry.1 += u64::from(below);
    }
    let total: u64 = raised.values().map(|entry| entry.0).sum();
    let below_total: u64 = raised.values().map(|entry| entry.1).sum();
    println!(
        "EVAL {label} | {arm} | segment {hours:.2} h | model findings raised {total} ({:.2}/h), {below_total} while memory use was below 50% ({})",
        total as f64 / hours.max(1e-9),
        share(below_total, total)
    );
    for (model, (count, below)) in &raised {
        println!(
            "EVAL {label} | {arm} |   {model}: {count} raised ({:.2}/h), {below} below 50% ({})",
            *count as f64 / hours.max(1e-9),
            share(*below, *count)
        );
    }
    let events: Vec<u64> = run.oom_events.iter().copied().filter(|at| *at >= cutoff).collect();
    let models = open_intervals(&run.findings, true, run.last);
    let others = open_intervals(&run.findings, false, run.last);
    let by_model = events.iter().filter(|at| covered(&models, **at)).count();
    let by_other = events.iter().filter(|at| covered(&others, **at)).count();
    let by_any =
        events.iter().filter(|at| covered(&models, **at) || covered(&others, **at)).count();
    let span = (run.last.saturating_sub(cutoff)).max(1) as f64;
    let open: f64 = models
        .iter()
        .map(|(start, end)| (*end).min(run.last).saturating_sub((*start).max(cutoff)) as f64)
        .fold(0.0, |total, part| total + part);
    println!(
        "EVAL {label} | {arm} | model findings were open {:.1}% of the segment",
        open * 100.0 / span
    );
    println!(
        "EVAL {label} | {arm} | OOM-kill events in the segment {}: covered by a model finding {by_model}, by another observer {by_other}, by either {by_any}",
        events.len()
    );
}

fn share(part: u64, total: u64) -> String {
    if total == 0 {
        "n/a".to_owned()
    } else {
        format!("{:.1}%", part as f64 * 100.0 / total as f64)
    }
}

#[test]
#[ignore = "reads recordings given in SYSORA_EVAL_TRACES"]
fn evaluate_host_calibration_on_a_recording() {
    let files = traces();
    assert!(!files.is_empty(), "set SYSORA_EVAL_TRACES to a colon separated list of trace files");
    let label = env::var("SYSORA_EVAL_LABEL").unwrap_or_else(|_| "recording".to_owned());
    let warmup_list = warmups();
    for arm in arms() {
        let run = replay(&files, &arm);
        println!(
            "EVAL {label} | {} | {} rounds over {:.2} h, {} models loaded, {} rejected",
            arm.name,
            run.memory.len(),
            (run.last - run.first) as f64 / HOUR_MS,
            run.loaded,
            run.rejected
        );
        for (name, (evaluated, insufficient)) in &run.evaluated {
            println!(
                "EVAL {label} | {} |   {name}: evaluated {evaluated}, insufficient {insufficient}",
                arm.name
            );
        }
        if arm.name == "pack" {
            for (model, values) in &run.scores {
                let mut sorted = values.clone();
                sorted.sort_by(f64::total_cmp);
                let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
                println!(
                    "EVAL {label} | scores of {model}: {} readings, p50 {:.3}, p90 {:.3}, p99 {:.3}, p99.9 {:.3}, max {:.3}",
                    sorted.len(),
                    at(0.5),
                    at(0.9),
                    at(0.99),
                    at(0.999),
                    at(1.0)
                );
            }
        }
        if arm.models.calibration == CalibrationMode::Host {
            for (model, state, learned, held) in &run.final_states {
                println!(
                    "EVAL {label} | {} |   {model}: {state:?}, learned {learned:?}, held back {held}",
                    arm.name
                );
            }
            report(&arm.name, &run, run.first + arm.models.warmup.as_millis() as u64, &label);
        } else {
            report(&format!("{} (whole run)", arm.name), &run, run.first, &label);
            for warmup in &warmup_list {
                let cutoff = run.first + warmup.as_millis() as u64;
                report(
                    &format!("{} (after {}s)", arm.name, warmup.as_secs()),
                    &run,
                    cutoff,
                    &label,
                );
            }
        }
    }
}

#[test]
#[ignore = "reads the production records given in SYSORA_EVAL_RECORDS"]
fn count_the_findings_a_pack_raised_in_production() {
    let files: Vec<PathBuf> = env::var("SYSORA_EVAL_RECORDS")
        .unwrap_or_default()
        .split(':')
        .filter(|part| !part.is_empty())
        .map(PathBuf::from)
        .collect();
    let mut raised: BTreeMap<String, u64> = BTreeMap::new();
    let (mut first, mut last) = (u64::MAX, 0);
    for path in files {
        for line in fs::read_to_string(path).unwrap().lines() {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            if value["observer"] != "model" || value["phase"] != "raised" {
                continue;
            }
            let at = value["at"].as_u64().unwrap();
            first = first.min(at);
            last = last.max(at);
            *raised.entry(value["rule"].as_str().unwrap().to_owned()).or_default() += 1;
        }
    }
    println!("EVAL production | model findings raised {raised:?} between {first} and {last}");
}

fn exact(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() - 1) as f64 * q) as usize]
}

fn learned_gate(scores: &[f64], q: f64) -> f64 {
    let quarter = scores.len() / 4;
    scores.chunks(quarter.max(1)).take(4).map(|chunk| exact(chunk, q)).fold(f64::INFINITY, f64::min)
}

#[test]
#[ignore = "reads recordings given in SYSORA_EVAL_TRACES"]
fn compare_a_frozen_and_a_rolling_baseline_on_the_scores_of_a_recording() {
    let files = traces();
    let label = env::var("SYSORA_EVAL_LABEL").unwrap_or_else(|_| "recording".to_owned());
    let pack = sysora_models::ModelPack::open(pack_dir()).unwrap();
    let thresholds: BTreeMap<String, f64> = pack
        .manifest()
        .models
        .iter()
        .map(|entry| (entry.id.clone(), entry.thresholds.warning))
        .collect();
    let run = replay(&files, &arms()[0]);
    let interval_ms = 10_000_u64;
    let per_hour = (3_600_000 / interval_ms) as usize;
    for warmup in warmups() {
        let window = (warmup.as_secs() / 3_600) as usize * per_hour;
        for q in quantiles() {
            for (model, scores) in &run.scores {
                if scores.len() <= window + per_hour {
                    continue;
                }
                let warning = thresholds[model];
                let frozen = learned_gate(&scores[..window], q);
                let after = &scores[window..];
                let above = after.iter().filter(|score| **score >= warning).count();
                let frozen_kept =
                    after.iter().filter(|score| **score >= warning && **score > frozen).count();
                let mut rolling_kept = 0;
                let mut gate = frozen;
                for (index, score) in after.iter().enumerate() {
                    if index % per_hour == 0 {
                        let end = window + index;
                        gate = learned_gate(&scores[end - window..end], q);
                    }
                    if *score >= warning && *score > gate {
                        rolling_kept += 1;
                    }
                }
                println!(
                    "EVAL {label} | scores of {model}, warm-up {}h, quantile {q}: {} rounds after the warm-up, {above} at or above the pack warning {warning}, {frozen_kept} also above the frozen limit {frozen:.3}, {rolling_kept} also above the rolling limit",
                    warmup.as_secs() / 3_600,
                    after.len()
                );
            }
        }
    }
}
