use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use sysora_event_engine::Point;
use sysora_observers::History;
use sysora_observers::trend::{
    Answer, ExhaustionLimit, Heading, Reach, Settings, Target, Verdict, forecast,
};
use sysora_telemetry::{Timestamp, lossy_f64};

use crate::score::{Confusion, least_squares, median, percent, rate};

const PERCENT_SLACK: f64 = 0.5;
const BYTES_SLACK: f64 = 1_048_576.0;

pub struct Recorded {
    pub metric: String,
    pub points: Vec<(u64, f64)>,
}

pub struct Plan {
    pub horizon: f64,
    pub lookback: f64,
    pub stride: f64,
    pub settings: Settings,
}

pub fn absorb(text: &str, by_key: &mut BTreeMap<String, Recorded>) {
    let mut keys: BTreeMap<u64, String> = BTreeMap::new();
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        match value["trace"].as_str() {
            Some("series") => {
                let (Some(id), Some(metric)) = (value["id"].as_u64(), value["metric"].as_str())
                else {
                    continue;
                };
                let key = format!("{metric}{}", value["labels"]);
                by_key
                    .entry(key.clone())
                    .or_insert_with(|| Recorded { metric: metric.to_owned(), points: Vec::new() });
                keys.insert(id, key);
            }
            Some("tick") => {
                let (Some(at), Some(values)) = (value["at"].as_u64(), value["values"].as_array())
                else {
                    continue;
                };
                for pair in values {
                    let (Some(id), Some(number)) = (pair[0].as_u64(), pair[1].as_f64()) else {
                        continue;
                    };
                    if number.is_finite()
                        && let Some(entry) = keys.get(&id).and_then(|key| by_key.get_mut(key))
                    {
                        entry.points.push((at, number));
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn read(files: &[PathBuf]) -> Vec<Recorded> {
    let mut by_key = BTreeMap::new();
    for path in files {
        absorb(&fs::read_to_string(path).unwrap(), &mut by_key);
    }
    let mut series: Vec<Recorded> = by_key.into_values().collect();
    for recorded in &mut series {
        recorded.points.sort_by_key(|point| point.0);
        recorded.points.dedup_by(|later, earlier| later.0 == earlier.0);
    }
    series
}

#[derive(Debug, Default)]
pub struct Tally {
    pub series: usize,
    pub origins: usize,
    pub at_limit: usize,
    pub states: BTreeMap<&'static str, usize>,
    pub reached: usize,
    pub core: Confusion,
    pub linear: Confusion,
    pub core_better: usize,
    pub last_better: usize,
    pub linear_better: usize,
    pub linear_worse: usize,
    pub ratios: Vec<f64>,
    pub horizon_cases: usize,
    pub horizon_hits: usize,
    pub time_cases: usize,
    pub time_hits: usize,
}

impl Tally {
    pub fn answered(&self) -> usize {
        self.states
            .iter()
            .filter(|(state, _)| {
                !matches!(**state, "insufficient_history" | "series_reset" | "gap_too_large")
            })
            .map(|(_, count)| count)
            .sum()
    }

    pub fn state(&self, name: &str) -> usize {
        self.states.get(name).copied().unwrap_or(0)
    }
}

fn confuse(confusion: &mut Confusion, should: bool, did: bool) {
    let slot = match (should, did) {
        (true, true) => &mut confusion.hits,
        (false, true) => &mut confusion.false_alarms,
        (true, false) => &mut confusion.misses,
        (false, false) => &mut confusion.quiet,
    };
    *slot += 1;
}

fn crossed(value: f64, limit: &ExhaustionLimit) -> bool {
    let slack = if limit.limit == 0.0 { BYTES_SLACK } else { PERCENT_SLACK };
    match limit.heading {
        Heading::Falling => value <= limit.limit + slack,
        Heading::Rising => value >= limit.limit - slack,
    }
}

pub fn evaluate(recorded: &Recorded, limit: &ExhaustionLimit, plan: &Plan, tally: &mut Tally) {
    let (Some(first), Some(last)) = (recorded.points.first(), recorded.points.last()) else {
        return;
    };
    let seconds = |millis: u64| lossy_f64(millis - first.0) / 1_000.0;
    let times: Vec<f64> = recorded.points.iter().map(|(millis, _)| seconds(*millis)).collect();
    let end = seconds(last.0);
    tally.series += 1;
    let mut origin = plan.lookback;
    while origin + plan.horizon <= end {
        let from = times.partition_point(|time| *time <= origin - plan.lookback);
        let upto = times.partition_point(|time| *time <= origin);
        let ahead = times.partition_point(|time| *time <= origin + plan.horizon);
        let (window, future) = (&recorded.points[from..upto], &recorded.points[upto..ahead]);
        origin += plan.stride;
        if window.len() < 2 || future.is_empty() {
            continue;
        }
        step(window, future, limit, plan, tally);
    }
}

fn step(
    window: &[(u64, f64)],
    future: &[(u64, f64)],
    limit: &ExhaustionLimit,
    plan: &Plan,
    tally: &mut Tally,
) {
    let points: Vec<Point> = window
        .iter()
        .map(|(millis, value)| Point { at: Timestamp::from_unix_millis(*millis), value: *value })
        .collect();
    let (Some(newest), Some(realized)) = (points.last().copied(), future.last()) else {
        return;
    };
    tally.origins += 1;
    if crossed(newest.value, limit) {
        tally.at_limit += 1;
        return;
    }
    let horizon = std::time::Duration::from_secs_f64(plan.horizon);
    let target = Target::new(Some(limit.limit), horizon).heading(Some(limit.heading)).at(newest.at);
    let answer = forecast(&History::raw(points.clone()), &target, &plan.settings);
    *tally.states.entry(answer.state()).or_default() += 1;
    let reached_at = future.iter().find(|(_, value)| crossed(*value, limit));
    let should = reached_at.is_some();
    tally.reached += usize::from(should);
    let alarm = matches!(
        &answer,
        Answer::Fitted(prediction)
            if matches!(prediction.verdict, Verdict::Exhausting { reach: Reach::Within, .. })
    );
    confuse(&mut tally.core, should, alarm);
    let fit = least_squares(&points);
    let sign = if limit.heading == Heading::Rising { 1.0 } else { -1.0 };
    let linear_alarm = fit.is_some_and(|(level, slope)| {
        let gap = (limit.limit - level) * sign;
        gap <= 0.0 || (slope * sign > 0.0 && gap / (slope * sign) <= plan.horizon)
    });
    confuse(&mut tally.linear, should, linear_alarm);
    let truth = realized.1;
    let last_error = (newest.value - truth).abs();
    if let Answer::Fitted(prediction) = &answer {
        let core_error = (prediction.at_horizon.median - truth).abs();
        if core_error < last_error {
            tally.core_better += 1;
        } else if core_error > last_error {
            tally.last_better += 1;
        }
        if last_error > 0.0 {
            tally.ratios.push(core_error / last_error);
        }
        tally.horizon_cases += 1;
        tally.horizon_hits +=
            usize::from(prediction.at_horizon.low <= truth && truth <= prediction.at_horizon.high);
        if let (Some((millis, _)), Verdict::Exhausting { time, .. }) =
            (reached_at, prediction.verdict)
        {
            let after = lossy_f64(millis - window.last().map_or(0, |(at, _)| *at)) / 1_000.0;
            tally.time_cases += 1;
            tally.time_hits += usize::from(
                time.earliest_seconds <= after
                    && time.latest_seconds.is_none_or(|latest| after <= latest),
            );
        }
    }
    if let Some((level, slope)) = fit {
        let linear_error = (level + slope * plan.horizon - truth).abs();
        if linear_error < last_error {
            tally.linear_better += 1;
        } else if linear_error > last_error {
            tally.linear_worse += 1;
        }
    }
}

pub fn render(title: &str, tallies: &BTreeMap<String, Tally>) -> String {
    let mut text = format!("\n{title}\n\n");
    writeln!(
        text,
        "| metric | series | origins | answered | no trend | alarms: core | linear fit | limit reached next | false alarms: core | linear fit | missed: core | linear fit | core beats last value | linear fit beats last value | median error ÷ last value | horizon range covered | time range covered |"
    )
    .unwrap();
    writeln!(text, "|{}", " --- |".repeat(17)).unwrap();
    let mut total = Tally::default();
    for (metric, tally) in tallies {
        row(&mut text, metric, tally);
        merge(&mut total, tally);
    }
    row(&mut text, "all", &total);
    text
}

fn merge(total: &mut Tally, tally: &Tally) {
    total.series += tally.series;
    total.origins += tally.origins;
    total.at_limit += tally.at_limit;
    for (state, count) in &tally.states {
        *total.states.entry(state).or_default() += count;
    }
    total.reached += tally.reached;
    for (sum, part) in [(&mut total.core, tally.core), (&mut total.linear, tally.linear)] {
        sum.hits += part.hits;
        sum.false_alarms += part.false_alarms;
        sum.misses += part.misses;
        sum.quiet += part.quiet;
    }
    total.core_better += tally.core_better;
    total.last_better += tally.last_better;
    total.linear_better += tally.linear_better;
    total.linear_worse += tally.linear_worse;
    total.ratios.extend_from_slice(&tally.ratios);
    total.horizon_cases += tally.horizon_cases;
    total.horizon_hits += tally.horizon_hits;
    total.time_cases += tally.time_cases;
    total.time_hits += tally.time_hits;
}

fn row(text: &mut String, metric: &str, tally: &Tally) {
    let evaluated = tally.origins - tally.at_limit;
    let alarms = |confusion: Confusion| confusion.hits + confusion.false_alarms;
    let wins = |better: usize, worse: usize| {
        if better + worse == 0 {
            "-".to_owned()
        } else {
            format!("{} (n={})", percent(rate(better, better + worse)), better + worse)
        }
    };
    let covered = |hits: usize, cases: usize| {
        if cases == 0 {
            "-".to_owned()
        } else {
            format!("{} (n={cases})", percent(rate(hits, cases)))
        }
    };
    writeln!(
        text,
        "| {metric} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        tally.series,
        evaluated,
        percent(rate(tally.answered(), evaluated)),
        percent(rate(tally.state("no_trend"), evaluated)),
        alarms(tally.core),
        alarms(tally.linear),
        tally.reached,
        tally.core.false_alarms,
        tally.linear.false_alarms,
        tally.core.misses,
        tally.linear.misses,
        wins(tally.core_better, tally.last_better),
        wins(tally.linear_better, tally.linear_worse),
        median(&tally.ratios).map_or_else(|| "-".to_owned(), |ratio| format!("{ratio:.2}")),
        covered(tally.horizon_hits, tally.horizon_cases),
        covered(tally.time_hits, tally.time_cases),
    )
    .unwrap();
}
