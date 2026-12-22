use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::trace::Recording;
use crate::error::ReasonerError;

pub const MAX_RUNS: usize = 256;
pub const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
pub const TIMELINE_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub id: String,
    pub mechanism: String,
    pub onset: i64,
    pub end: i64,
    pub domains: Vec<String>,
    pub before_millis: i64,
    pub after_millis: i64,
}

impl Fault {
    #[must_use]
    pub fn admits(&self, finding: &Finding) -> bool {
        finding.at >= self.onset.saturating_sub(self.before_millis)
            && finding.at <= self.end.saturating_add(self.after_millis)
            && (self.domains.is_empty() || self.domains.contains(&finding.domain))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub id: String,
    pub domains: Vec<String>,
    pub metrics: Vec<String>,
    pub labels: BTreeMap<String, String>,
    pub start: Option<i64>,
    pub end: Option<i64>,
}

impl Condition {
    #[must_use]
    pub fn matches(&self, finding: &Finding) -> bool {
        (self.domains.is_empty() || self.domains.contains(&finding.domain))
            && (self.metrics.is_empty() || self.metrics.contains(&finding.metric))
            && self.labels.iter().all(|(key, value)| finding.labels.get(key) == Some(value))
            && self.start.is_none_or(|start| finding.at >= start)
            && self.end.is_none_or(|end| finding.at <= end)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub at: i64,
    pub rule: String,
    pub domain: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct LabRun {
    pub name: String,
    pub faults: Vec<Fault>,
    pub conditions: Vec<Condition>,
    pub findings: Vec<Finding>,
    pub recording: Recording,
}

#[derive(Debug, Default, Deserialize)]
struct Tolerance {
    before_seconds: Option<i64>,
    after_seconds: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct FaultEntry {
    id: String,
    mechanism: String,
    onset: i64,
    end: i64,
    #[serde(default)]
    domains: Vec<String>,
    before_seconds: Option<i64>,
    after_seconds: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ConditionEntry {
    id: String,
    #[serde(default)]
    domains: Vec<String>,
    #[serde(default)]
    metrics: Vec<String>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    start: Option<i64>,
    end: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct Timeline {
    schema: Option<u32>,
    #[serde(default)]
    tolerance: Tolerance,
    #[serde(default)]
    fault: Vec<FaultEntry>,
    #[serde(default)]
    condition: Vec<ConditionEntry>,
}

#[derive(Debug, Deserialize)]
struct AlertLine {
    record: Option<String>,
    at: Option<i64>,
    rule: Option<String>,
    domain: Option<String>,
    phase: Option<String>,
    metric: Option<String>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

fn read_text(path: &Path) -> Result<String, ReasonerError> {
    let size = fs::metadata(path).map(|meta| meta.len()).map_err(|error| {
        ReasonerError::Evaluation(format!("cannot read {}: {}", file_name(path), error.kind()))
    })?;
    if size > MAX_TEXT_BYTES {
        return Err(ReasonerError::Evaluation(format!("{} is too large", file_name(path))));
    }
    fs::read_to_string(path).map_err(|error| {
        ReasonerError::Evaluation(format!("cannot read {}: {}", file_name(path), error.kind()))
    })
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| "a file".to_owned(), |name| name.to_string_lossy().into_owned())
}

fn findings(text: &str) -> Vec<Finding> {
    let mut list: Vec<Finding> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<AlertLine>(line).ok())
        .filter(|line| line.record.as_deref() == Some("finding"))
        .filter(|line| line.phase.as_deref() == Some("raised"))
        .filter_map(|line| {
            Some(Finding {
                at: line.at?,
                rule: line.rule.unwrap_or_default(),
                domain: line.domain.unwrap_or_default(),
                metric: line.metric.unwrap_or_default(),
                labels: line.labels,
            })
        })
        .collect();
    list.sort_by_key(|finding| finding.at);
    list
}

fn evaluation(message: &str) -> ReasonerError {
    ReasonerError::Evaluation(message.to_owned())
}

fn seconds_to_millis(seconds: i64) -> Result<i64, ReasonerError> {
    if seconds < 0 {
        return Err(evaluation("a timeline tolerance is negative"));
    }
    Ok(seconds.saturating_mul(1_000))
}

fn fault(entry: FaultEntry, tolerance: &Tolerance) -> Result<Fault, ReasonerError> {
    if entry.end < entry.onset {
        return Err(evaluation("a fault of the timeline ends before it starts"));
    }
    let before = entry.before_seconds.or(tolerance.before_seconds).unwrap_or(0);
    let after = entry.after_seconds.or(tolerance.after_seconds).unwrap_or(0);
    Ok(Fault {
        id: entry.id,
        mechanism: entry.mechanism,
        onset: entry.onset,
        end: entry.end,
        domains: entry.domains,
        before_millis: seconds_to_millis(before)?,
        after_millis: seconds_to_millis(after)?,
    })
}

fn condition(entry: ConditionEntry) -> Result<Condition, ReasonerError> {
    if entry.domains.is_empty() && entry.metrics.is_empty() {
        return Err(evaluation(
            "a known condition of the timeline names neither a domain nor a metric, so it would hide every finding",
        ));
    }
    if let (Some(start), Some(end)) = (entry.start, entry.end)
        && end < start
    {
        return Err(evaluation("a known condition of the timeline ends before it starts"));
    }
    Ok(Condition {
        id: entry.id,
        domains: entry.domains,
        metrics: entry.metrics,
        labels: entry.labels,
        start: entry.start,
        end: entry.end,
    })
}

impl LabRun {
    pub fn load(directory: &Path) -> Result<Self, ReasonerError> {
        let timeline: Timeline = toml::from_str(&read_text(&directory.join("timeline.toml"))?)
            .map_err(|_| {
                evaluation(
                    "a timeline.toml cannot be read as a timeline (times are unix milliseconds)",
                )
            })?;
        if timeline.schema != Some(TIMELINE_SCHEMA) {
            return Err(evaluation(
                "a timeline.toml does not have the schema this reader supports",
            ));
        }
        let faults = timeline
            .fault
            .into_iter()
            .map(|entry| fault(entry, &timeline.tolerance))
            .collect::<Result<Vec<_>, _>>()?;
        let conditions =
            timeline.condition.into_iter().map(condition).collect::<Result<Vec<_>, _>>()?;
        let alerts = directory.join("alerts.jsonl");
        let findings = if alerts.is_file() { findings(&read_text(&alerts)?) } else { Vec::new() };
        let recording = Recording::read(&directory.join("trace.jsonl"))?;
        Ok(Self { name: file_name(directory), faults, conditions, findings, recording })
    }

    pub fn is_control(&self) -> bool {
        self.faults.is_empty()
    }

    pub fn trigger(&self) -> Option<&Finding> {
        self.findings.iter().find(|finding| {
            !self.conditions.iter().any(|condition| condition.matches(finding))
                && (self.faults.is_empty() || self.faults.iter().any(|fault| fault.admits(finding)))
        })
    }
}

pub fn run_directories(path: &Path) -> Result<Vec<PathBuf>, ReasonerError> {
    if path.join("trace.jsonl").is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let entries = fs::read_dir(path).map_err(|error| {
        ReasonerError::Evaluation(format!("cannot list the runs: {}", error.kind()))
    })?;
    let mut directories: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|candidate| {
            candidate.join("trace.jsonl").is_file() && candidate.join("timeline.toml").is_file()
        })
        .collect();
    directories.sort();
    if directories.len() > MAX_RUNS {
        return Err(ReasonerError::Evaluation(format!("more than {MAX_RUNS} runs in one place")));
    }
    Ok(directories)
}

pub fn runs_in(path: &Path) -> Result<Vec<LabRun>, ReasonerError> {
    run_directories(path)?.iter().map(|directory| LabRun::load(directory)).collect()
}

#[cfg(test)]
mod tests {
    use super::{LabRun, runs_in};

    const TRACE: &str = concat!(
        "{\"trace\":\"header\",\"schema\":1}\n",
        "{\"trace\":\"series\",\"id\":0,\"metric\":\"mem.total_bytes\",\"labels\":{}}\n",
        "{\"trace\":\"tick\",\"at\":1000,\"values\":[[0,100.0]]}\n",
    );

    const FAULT_TIMELINE: &str = "schema = 1\n[tolerance]\nbefore_seconds = 2\nafter_seconds = 10\n[[fault]]\nid = \"f\"\nmechanism = \"cpu_saturation\"\nonset = 10000\nend = 20000\n";

    fn alert(at: i64, phase: &str, record: &str) -> String {
        shaped(at, phase, record, "cpu", "m", "{\"cgroup\":\"a/b\"}")
    }

    fn shaped(
        at: i64,
        phase: &str,
        record: &str,
        domain: &str,
        metric: &str,
        labels: &str,
    ) -> String {
        format!(
            "{{\"record\":\"{record}\",\"at\":{at},\"rule\":\"r\",\"domain\":\"{domain}\",\"phase\":\"{phase}\",\"metric\":\"{metric}\",\"labels\":{labels}}}\n"
        )
    }

    fn run(directory: &std::path::Path, timeline: &str, alerts: &str) {
        std::fs::create_dir_all(directory).unwrap();
        std::fs::write(directory.join("trace.jsonl"), TRACE).unwrap();
        std::fs::write(directory.join("timeline.toml"), timeline).unwrap();
        std::fs::write(directory.join("alerts.jsonl"), alerts).unwrap();
    }

    fn trigger_at(timeline: &str, alerts: &str) -> Option<i64> {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), timeline, alerts);
        LabRun::load(dir.path()).unwrap().trigger().map(|finding| finding.at)
    }

    #[test]
    fn the_trigger_is_the_first_raised_finding_in_the_fault_window() {
        let dir = tempfile::tempdir().unwrap();
        let alerts = [
            alert(5_000, "raised", "finding"),
            alert(8_500, "cleared", "finding"),
            alert(9_000, "raised", "incident"),
            alert(12_000, "raised", "finding"),
            alert(15_000, "raised", "finding"),
        ]
        .concat();
        run(dir.path(), FAULT_TIMELINE, &alerts);
        let run = LabRun::load(dir.path()).unwrap();
        assert!(!run.is_control());
        let trigger = run.trigger().unwrap();
        assert_eq!(trigger.at, 12_000);
        assert_eq!(trigger.labels.get("cgroup").map(String::as_str), Some("a/b"));
    }

    #[test]
    fn a_finding_inside_the_tolerance_before_the_fault_counts_and_one_long_after_does_not() {
        assert_eq!(trigger_at(FAULT_TIMELINE, &alert(8_000, "raised", "finding")), Some(8_000));
        assert_eq!(trigger_at(FAULT_TIMELINE, &alert(40_000, "raised", "finding")), None);
    }

    #[test]
    fn a_fault_can_set_its_own_tolerance_and_the_file_default_applies_to_the_rest() {
        let own = "schema = 1\n[tolerance]\nbefore_seconds = 2\nafter_seconds = 10\n[[fault]]\nid = \"f\"\nmechanism = \"m\"\nonset = 10000\nend = 20000\nafter_seconds = 30\n";
        assert_eq!(trigger_at(own, &alert(45_000, "raised", "finding")), Some(45_000));
        assert_eq!(trigger_at(own, &alert(52_000, "raised", "finding")), None);
        assert_eq!(trigger_at(own, &alert(7_000, "raised", "finding")), None);
        assert_eq!(trigger_at(own, &alert(8_000, "raised", "finding")), Some(8_000));
    }

    #[test]
    fn a_finding_in_a_domain_the_fault_does_not_declare_is_not_attributed_to_it() {
        let timeline = format!("{FAULT_TIMELINE}domains = [\"memory\"]\n");
        let alerts = [
            shaped(12_000, "raised", "finding", "cpu", "m", "{}"),
            shaped(14_000, "raised", "finding", "memory", "m", "{}"),
        ]
        .concat();
        assert_eq!(trigger_at(&timeline, &alerts), Some(14_000));
        assert_eq!(trigger_at(FAULT_TIMELINE, &alerts), Some(12_000));
    }

    #[test]
    fn a_finding_that_matches_a_known_condition_never_opens_a_case() {
        let timeline = format!(
            "{FAULT_TIMELINE}[[condition]]\nid = \"full\"\ndomains = [\"storage\"]\nmetrics = [\"fs.used_percent\"]\n"
        );
        let alerts = [
            shaped(11_000, "raised", "finding", "storage", "fs.used_percent", "{}"),
            shaped(12_000, "raised", "finding", "storage", "fs.avail_bytes", "{}"),
            shaped(13_000, "raised", "finding", "cpu", "fs.used_percent", "{}"),
        ]
        .concat();
        assert_eq!(trigger_at(&timeline, &alerts), Some(12_000));
        assert_eq!(trigger_at(FAULT_TIMELINE, &alerts), Some(11_000));
    }

    #[test]
    fn a_condition_can_also_name_labels_and_a_time_range() {
        let timeline = format!(
            "{FAULT_TIMELINE}[[condition]]\nid = \"root\"\nmetrics = [\"m\"]\nstart = 9000\nend = 12500\n[condition.labels]\nmount = \"/\"\n"
        );
        let alerts = [
            shaped(11_000, "raised", "finding", "storage", "m", "{\"mount\":\"/\"}"),
            shaped(12_000, "raised", "finding", "storage", "m", "{\"mount\":\"/data\"}"),
            shaped(13_000, "raised", "finding", "storage", "m", "{\"mount\":\"/\"}"),
        ]
        .concat();
        assert_eq!(trigger_at(&timeline, &alerts), Some(12_000));
        let later = shaped(13_000, "raised", "finding", "storage", "m", "{\"mount\":\"/\"}");
        assert_eq!(trigger_at(&timeline, &later), Some(13_000));
    }

    #[test]
    fn a_run_without_faults_is_a_control_and_its_trigger_is_any_first_finding() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), "schema = 1\n", &alert(777, "raised", "finding"));
        let run = LabRun::load(dir.path()).unwrap();
        assert!(run.is_control());
        assert_eq!(run.trigger().unwrap().at, 777);
    }

    #[test]
    fn a_control_that_raised_only_known_conditions_has_nothing_to_investigate() {
        let timeline = "schema = 1\n[[condition]]\nid = \"full\"\ndomains = [\"cpu\"]\n";
        let alerts = [alert(777, "raised", "finding"), alert(900, "raised", "finding")].concat();
        assert_eq!(trigger_at(timeline, &alerts), None);
        let other = [alerts, shaped(950, "raised", "finding", "memory", "m", "{}")].concat();
        assert_eq!(trigger_at(timeline, &other), Some(950));
    }

    #[test]
    fn a_timeline_that_would_hide_every_finding_or_cannot_be_trusted_is_refused() {
        let cases = [
            ("schema = 1\n[[condition]]\nid = \"all\"\n", "neither a domain nor a metric"),
            (
                "schema = 1\n[[condition]]\nid = \"c\"\ndomains = [\"a\"]\nstart = 9\nend = 3\n",
                "ends before it starts",
            ),
            (
                "schema = 1\n[[fault]]\nid = \"f\"\nmechanism = \"m\"\nonset = 9\nend = 3\n",
                "ends before it starts",
            ),
            (
                "schema = 1\n[tolerance]\nafter_seconds = -1\n[[fault]]\nid = \"f\"\nmechanism = \"m\"\nonset = 1\nend = 3\n",
                "negative",
            ),
            ("schema = 2\n", "schema"),
            ("[[fault]]\nid = \"f\"\nmechanism = \"m\"\nonset = 1\nend = 3\n", "schema"),
            (
                "schema = 1\n[[fault]]\nid = \"f\"\nmechanism = \"m\"\nonset = 2026-12-14T13:40:00Z\nend = 3\n",
                "unix milliseconds",
            ),
        ];
        for (timeline, expected) in cases {
            let dir = tempfile::tempdir().unwrap();
            run(dir.path(), timeline, "");
            let message = LabRun::load(dir.path()).unwrap_err().to_string();
            assert!(message.contains(expected), "{timeline:?}: {message}");
        }
    }

    #[test]
    fn a_directory_of_runs_is_listed_in_order_and_other_directories_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        run(&dir.path().join("b-run"), FAULT_TIMELINE, "");
        run(&dir.path().join("a-run"), "schema = 1\n", "");
        std::fs::create_dir_all(dir.path().join("empty")).unwrap();
        let runs = runs_in(dir.path()).unwrap();
        let names: Vec<&str> = runs.iter().map(|run| run.name.as_str()).collect();
        assert_eq!(names, ["a-run", "b-run"]);
        assert_eq!(runs_in(&dir.path().join("a-run")).unwrap().len(), 1);
    }

    #[test]
    fn an_unreadable_timeline_is_an_error_and_a_missing_alert_file_is_not() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), "this is = not [toml", "");
        assert!(LabRun::load(dir.path()).is_err());
        std::fs::write(dir.path().join("timeline.toml"), "schema = 1\n").unwrap();
        std::fs::remove_file(dir.path().join("alerts.jsonl")).unwrap();
        assert_eq!(LabRun::load(dir.path()).unwrap().findings.len(), 0);
    }
}
