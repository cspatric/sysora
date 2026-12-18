#![allow(clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use sysora_observers::{
    Signal, default_anomaly_rules, default_forecast_rules, default_threshold_rules,
};
use sysora_telemetry::MetricKind;

const MIB: f64 = 1024.0 * 1024.0;
const DEFAULT_HYSTERESIS: (u32, u32) = (3, 3);

fn guide(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs").join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn cells(line: &str) -> Vec<&str> {
    let inner = line.trim().trim_start_matches('|').trim_end_matches('|');
    inner.split('|').map(str::trim).collect()
}

fn unquote(cell: &str) -> &str {
    cell.trim().trim_start_matches('`').trim_end_matches('`')
}

fn table_after(text: &str, heading: &str) -> Vec<Vec<String>> {
    let mut lines = text.lines().skip_while(|line| line.trim() != heading);
    assert!(lines.next().is_some(), "no heading {heading}");
    lines
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|line| cells(line).into_iter().map(str::to_owned).collect())
        .collect()
}

fn number(cell: &str) -> Option<f64> {
    let cell = cell.trim();
    if cell == "none" {
        return None;
    }
    if let Some(mebibytes) = cell.strip_suffix(" MiB") {
        return mebibytes.parse::<f64>().ok().map(|value| value * MIB);
    }
    Some(cell.parse().unwrap_or_else(|_| panic!("{cell:?} is not a number")))
}

fn duration(cell: &str) -> Duration {
    let cell = unquote(cell);
    let (digits, unit) = cell.split_at(cell.len() - 1);
    let amount: u64 = digits.parse().unwrap_or_else(|_| panic!("{cell:?} is not a duration"));
    let seconds = match unit {
        "h" => 3_600,
        "m" => 60,
        "s" => 1,
        _ => panic!("{cell:?} has an unknown unit"),
    };
    Duration::from_secs(amount * seconds)
}

fn pairs(notes: &str) -> (BTreeMap<String, String>, Signal, (u32, u32)) {
    let mut labels = BTreeMap::new();
    let mut signal = Signal::Latest;
    let mut hysteresis = DEFAULT_HYSTERESIS;
    for part in notes.split(';').map(str::trim).filter(|part| !part.is_empty()) {
        if part == "increase per round" {
            signal = Signal::Delta;
        } else if part == "at onset" {
            signal = Signal::Onset;
        } else if let Some(rest) = part.strip_prefix("labels ") {
            for pair in rest.split(',') {
                let (key, value) = unquote(pair).split_once('=').expect("a label is key=value");
                labels.insert(key.to_owned(), value.to_owned());
            }
        } else if let Some(rest) = part.strip_prefix("raise ") {
            let (raise, clear) = rest.split_once(", clear ").expect("raise N, clear M");
            hysteresis = (raise.parse().expect("raise"), clear.parse().expect("clear"));
        } else {
            panic!("unrecognized note {part:?}");
        }
    }
    (labels, signal, hysteresis)
}

#[test]
fn the_observability_guide_lists_every_metric_with_its_kind_and_unit() {
    let produced: BTreeMap<String, (String, String)> = sysora_collectors::catalog()
        .iter()
        .chain(sysora_collectors::optional_catalog())
        .chain(sysora_agent::metric::catalog())
        .map(|metric| {
            let kind = match metric.kind() {
                MetricKind::Gauge => "gauge",
                MetricKind::Counter => "counter",
            };
            (metric.name().to_owned(), (kind.to_owned(), metric.unit().as_str().to_owned()))
        })
        .collect();

    let mut documented = BTreeMap::new();
    for line in guide("observability.md").lines().filter(|line| line.starts_with('|')) {
        let row = cells(line);
        for (index, cell) in row.iter().enumerate() {
            let name = unquote(cell);
            let quoted = cell.starts_with('`') && name.contains('.');
            let (Some(kind), Some(unit)) = (row.get(index + 1), row.get(index + 2)) else {
                continue;
            };
            if quoted && matches!(*kind, "gauge" | "counter") {
                documented.insert(name.to_owned(), ((*kind).to_owned(), unquote(unit).to_owned()));
                break;
            }
        }
    }

    let names = |map: &BTreeMap<String, (String, String)>| -> BTreeSet<String> {
        map.keys().cloned().collect()
    };
    let missing: Vec<_> = names(&produced).difference(&names(&documented)).cloned().collect();
    let unknown: Vec<_> = names(&documented).difference(&names(&produced)).cloned().collect();
    let different: Vec<_> = produced
        .iter()
        .filter(|(name, facts)| documented.get(*name).is_some_and(|found| found != *facts))
        .map(|(name, facts)| {
            format!("{name}: the code has {facts:?}, the guide {:?}", documented[name])
        })
        .collect();
    assert_eq!(missing, Vec::<String>::new(), "metrics the guide does not list");
    assert_eq!(unknown, Vec::<String>::new(), "metrics the guide lists and nobody produces");
    assert_eq!(different, Vec::<String>::new(), "metrics whose kind or unit differ");
}

#[test]
fn the_configuration_guide_states_how_many_rules_start_with_the_agent() {
    let text = guide("configuration.md");
    let thresholds = default_threshold_rules().len();
    let forecasts = default_forecast_rules().len();
    let anomalies = default_anomaly_rules().len();
    let sentence = format!(
        "The agent starts with {} rules: {thresholds} threshold rules, {forecasts} forecast rules \
         and {anomalies} anomaly rules.",
        thresholds + forecasts + anomalies
    );
    assert!(text.contains(&sentence), "the guide does not say: {sentence}");
}

#[test]
fn the_configuration_guide_lists_the_default_threshold_rules_as_the_code_defines_them() {
    let text = guide("configuration.md");
    let documented: Vec<String> = table_after(&text, "### Default threshold rules")
        .iter()
        .map(|row| {
            let (labels, signal, hysteresis) = pairs(&row[5]);
            format!(
                "{} {} {} {:?} {:?} {signal:?} {labels:?} {hysteresis:?}",
                unquote(&row[0]),
                unquote(&row[1]),
                row[2],
                number(&row[3]),
                number(&row[4]),
            )
        })
        .collect();
    let defined: Vec<String> = default_threshold_rules()
        .into_iter()
        .map(|rule| {
            format!(
                "{} {} {} {:?} {:?} {:?} {:?} {:?}",
                rule.id,
                rule.metric,
                rule.domain.as_str(),
                rule.warning,
                rule.critical,
                rule.signal,
                rule.labels,
                (rule.raise_after, rule.clear_after),
            )
        })
        .collect();
    assert_eq!(documented, defined);
}

#[test]
fn the_configuration_guide_lists_the_default_forecast_and_anomaly_rules() {
    let text = guide("configuration.md");
    let documented: Vec<String> = table_after(&text, "### Default forecast rules")
        .iter()
        .map(|row| {
            format!(
                "{} {} {} {:?} {:?} {:?}",
                unquote(&row[0]),
                unquote(&row[1]),
                row[2],
                number(&row[3]),
                duration(&row[4]),
                duration(&row[5]),
            )
        })
        .collect();
    let defined: Vec<String> = default_forecast_rules()
        .into_iter()
        .map(|rule| {
            format!(
                "{} {} {} {:?} {:?} {:?}",
                rule.id,
                rule.metric,
                rule.domain.as_str(),
                Some(rule.limit),
                rule.warning_within,
                rule.critical_within,
            )
        })
        .collect();
    assert_eq!(documented, defined);

    let documented: Vec<String> = table_after(&text, "### Default anomaly rules")
        .iter()
        .map(|row| {
            format!("{} {} {} {:?}", unquote(&row[0]), unquote(&row[1]), row[2], number(&row[3]))
        })
        .collect();
    let defined: Vec<String> = default_anomaly_rules()
        .into_iter()
        .map(|rule| {
            format!(
                "{} {} {} {:?}",
                rule.id,
                rule.metric,
                rule.domain.as_str(),
                Some(rule.min_scale)
            )
        })
        .collect();
    assert_eq!(documented, defined);
}
