use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;
use sysora_agent::{RECORD_SCHEMA, Record};
use sysora_observers::{Finding, Incident, IncidentChange, Severity};
use sysora_telemetry::Timestamp;
use thiserror::Error;

const MAX_ROTATED: u32 = 64;
const STEP_LIMIT: usize = 1_000;
const FINDING_LIMIT: usize = 1_000;
const LATEST_LIMIT: usize = 4_096;
const LINE_LIMIT: u64 = 4 * 1024 * 1024;
const INCIDENT_MARK: &str = "\"record\":\"incident\"";
const FINDING_MARK: &str = "\"record\":\"finding\"";

#[derive(Debug, Error)]
#[error("cannot read {}", .path.display())]
pub struct RecordsError {
    pub path: PathBuf,
    #[source]
    pub source: io::Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Step {
    pub at: Timestamp,
    pub change: IncidentChange,
    pub severity: Severity,
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Story {
    pub incident: Incident,
    pub steps: Vec<Step>,
    pub steps_dropped: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Folded {
    pub incidents: BTreeMap<String, Story>,
    pub skipped: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Collected {
    pub findings: Vec<Finding>,
    pub dropped: u64,
}

#[derive(Debug, Default)]
pub(crate) struct Latest {
    pub findings: BTreeMap<String, Finding>,
    pub dropped: u64,
}

pub(crate) fn record_files(path: &Path) -> Vec<PathBuf> {
    let mut rotated = Vec::new();
    for index in 1..=MAX_ROTATED {
        let candidate = numbered(path, index);
        if !candidate.is_file() {
            break;
        }
        rotated.push(candidate);
    }
    rotated.reverse();
    if path.is_file() {
        rotated.push(path.to_path_buf());
    }
    rotated
}

fn numbered(path: &Path, index: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

fn next_line(reader: &mut impl BufRead, buffer: &mut Vec<u8>) -> io::Result<Option<bool>> {
    buffer.clear();
    let read = reader.by_ref().take(LINE_LIMIT + 1).read_until(b'\n', buffer)?;
    if read == 0 {
        return Ok(None);
    }
    let complete =
        buffer.last() == Some(&b'\n') || u64::try_from(read).unwrap_or(u64::MAX) <= LINE_LIMIT;
    if !complete {
        discard_rest(reader)?;
    }
    Ok(Some(complete))
}

fn discard_rest(reader: &mut impl BufRead) -> io::Result<()> {
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(());
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let length = available.len();
        match newline {
            Some(index) => {
                reader.consume(index + 1);
                return Ok(());
            }
            None => reader.consume(length),
        }
    }
}

fn each_line(files: &[PathBuf], mut visit: impl FnMut(Option<&str>)) -> Result<(), RecordsError> {
    let mut buffer = Vec::new();
    for path in files {
        let fail = |source: io::Error| RecordsError { path: path.clone(), source };
        let mut reader = BufReader::new(File::open(path).map_err(fail)?);
        while let Some(complete) = next_line(&mut reader, &mut buffer).map_err(fail)? {
            visit(if complete { std::str::from_utf8(&buffer).ok() } else { None });
        }
    }
    Ok(())
}

pub(crate) fn fold(files: &[PathBuf], steps_of: Option<&str>) -> Result<Folded, RecordsError> {
    let mut folded = Folded::default();
    each_line(files, |line| match line {
        None => folded.skipped += 1,
        Some(text) if text.trim().is_empty() => {}
        Some(text) if !text.contains(INCIDENT_MARK) => {
            if !text.contains(FINDING_MARK) {
                folded.skipped += 1;
            }
        }
        Some(text) => match serde_json::from_str::<Record>(text) {
            Ok(record) if record.header().schema > RECORD_SCHEMA => folded.skipped += 1,
            Ok(Record::Incident { event, .. }) => {
                folded.apply(event.change, event.incident, steps_of);
            }
            Ok(Record::Finding { .. } | Record::Shadow { .. }) => {}
            Err(_) => folded.skipped += 1,
        },
    })?;
    Ok(folded)
}

impl Folded {
    pub(crate) fn adopt(&mut self, incident: Incident) {
        self.newest(incident);
    }

    fn newest(&mut self, incident: Incident) -> &mut Story {
        let story = self.incidents.entry(incident.id.clone()).or_insert_with(|| Story {
            incident: incident.clone(),
            steps: Vec::new(),
            steps_dropped: 0,
        });
        if incident.updated_at.as_unix_millis() >= story.incident.updated_at.as_unix_millis() {
            story.incident = incident;
        }
        story
    }

    fn apply(&mut self, change: IncidentChange, incident: Incident, steps_of: Option<&str>) {
        let step = Step {
            at: incident.updated_at,
            change,
            severity: incident.severity,
            active: incident.active_count(),
        };
        let keep = steps_of == Some(incident.id.as_str());
        let story = self.newest(incident);
        if !keep {
            return;
        }
        if story.steps.len() < STEP_LIMIT {
            story.steps.push(step);
        } else {
            story.steps_dropped += 1;
        }
    }
}

pub(crate) fn findings_of(
    files: &[PathBuf],
    ids: &BTreeSet<String>,
    from: Timestamp,
    until: Option<Timestamp>,
) -> Result<Collected, RecordsError> {
    let mut collected = Collected::default();
    each_line(files, |line| {
        let Some(text) = line.filter(|text| text.contains(FINDING_MARK)) else {
            return;
        };
        let Ok(Record::Finding { finding, header, .. }) = serde_json::from_str::<Record>(text)
        else {
            return;
        };
        let at = finding.at.as_unix_millis();
        let early = at < from.as_unix_millis();
        let late = until.is_some_and(|until| at > until.as_unix_millis());
        if header.schema > RECORD_SCHEMA || early || late || !ids.contains(&finding.id()) {
            return;
        }
        if collected.findings.len() < FINDING_LIMIT {
            collected.findings.push(finding);
        } else {
            collected.dropped += 1;
        }
    })?;
    collected.findings.sort_by_key(|finding| finding.at.as_unix_millis());
    Ok(collected)
}

pub(crate) fn latest_findings(files: &[PathBuf], observer: &str) -> Result<Latest, RecordsError> {
    let mut latest = Latest::default();
    each_line(files, |line| {
        let Some(text) = line.filter(|text| text.contains(FINDING_MARK)) else {
            return;
        };
        let Ok(Record::Finding { finding, header, .. }) = serde_json::from_str::<Record>(text)
        else {
            return;
        };
        if header.schema > RECORD_SCHEMA || finding.observer != observer {
            return;
        }
        let id = finding.id();
        let kept = latest.findings.get(&id).map(|kept| kept.at);
        match kept {
            Some(at) if at > finding.at => {}
            None if latest.findings.len() >= LATEST_LIMIT => latest.dropped += 1,
            _ => {
                latest.findings.insert(id, finding);
            }
        }
    })?;
    Ok(latest)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::io::Cursor;
    use std::path::{Path, PathBuf};

    use sysora_agent::{Header, Record};
    use sysora_observers::{
        Domain, Finding, Incident, IncidentChange, IncidentEvent, Member, Phase, Severity, Subject,
    };
    use sysora_telemetry::Timestamp;

    use super::{
        Collected, LATEST_LIMIT, LINE_LIMIT, RecordsError, Step, discard_rest, findings_of, fold,
        latest_findings, next_line, record_files,
    };

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(1_700_000_000_000 + seconds * 1_000)
    }

    fn subject() -> Subject {
        Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() }
    }

    fn finding(seconds: u64, rule: &str, phase: Phase) -> Finding {
        Finding {
            at: at(seconds),
            observer: "threshold".to_owned(),
            rule: rule.to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase,
            subject: subject(),
            summary: "Memory usage is high".to_owned(),
            evidence: BTreeMap::from([("value".to_owned(), 93.0)]),
            windows: Vec::new(),
        }
    }

    fn incident(id: &str, updated: u64, resolved: Option<u64>, active: bool) -> Incident {
        Incident {
            id: id.to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            peak_severity: Severity::Warning,
            opened_at: at(0),
            updated_at: at(updated),
            resolved_at: resolved.map(at),
            members: vec![Member {
                finding: finding(0, "memory.high", Phase::Raised).id(),
                rule: "memory.high".to_owned(),
                subject: subject(),
                severity: Severity::Warning,
                summary: "Memory usage is high".to_owned(),
                since: at(0),
                cleared_at: (!active).then(|| at(updated)),
                occurrences: 1,
                last_raised_at: Some(at(0)),
            }],
        }
    }

    fn line_of_incident(change: IncidentChange, incident: Incident) -> String {
        let record = Record::Incident {
            header: Header::new("boot", 1),
            resource: BTreeMap::new(),
            event: IncidentEvent { change, incident },
        };
        serde_json::to_string(&record).unwrap()
    }

    fn line_of_finding(finding: Finding) -> String {
        let record =
            Record::Finding { header: Header::new("boot", 1), resource: BTreeMap::new(), finding };
        serde_json::to_string(&record).unwrap()
    }

    fn write(dir: &Path, name: &str, lines: &[String]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        path
    }

    #[test]
    fn rotated_files_come_oldest_first_and_the_chain_stops_at_the_first_gap() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("records.jsonl");
        assert_eq!(record_files(&base), Vec::<PathBuf>::new());
        for name in ["records.jsonl", "records.jsonl.1", "records.jsonl.2", "records.jsonl.4"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let names: Vec<String> = record_files(&base)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["records.jsonl.2", "records.jsonl.1", "records.jsonl"]);
    }

    #[test]
    fn the_latest_event_of_an_incident_is_its_current_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true)),
                line_of_finding(finding(0, "memory.high", Phase::Raised)),
                line_of_incident(IncidentChange::Updated, incident("memory-1", 30, None, true)),
                line_of_incident(
                    IncidentChange::Resolved,
                    incident("memory-1", 300, Some(300), false),
                ),
                line_of_incident(IncidentChange::Opened, incident("memory-2", 400, None, true)),
            ],
        );
        let folded = fold(&[path], Some("memory-1")).unwrap();
        assert_eq!(folded.skipped, 0);
        let first = &folded.incidents["memory-1"];
        assert_eq!(first.incident.resolved_at, Some(at(300)));
        let changes: Vec<IncidentChange> = first.steps.iter().map(|step| step.change).collect();
        assert_eq!(
            changes,
            [IncidentChange::Opened, IncidentChange::Updated, IncidentChange::Resolved]
        );
        assert_eq!(first.steps[0].active, 1);
        assert_eq!(first.steps[2].active, 0);
        assert!(folded.incidents["memory-2"].incident.resolved_at.is_none());
        assert_eq!(folded.incidents["memory-2"].steps, Vec::<Step>::new());
    }

    #[test]
    fn steps_are_only_kept_for_the_incident_that_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true)),
                line_of_incident(IncidentChange::Updated, incident("memory-1", 30, None, true)),
            ],
        );
        let steps = |wanted: Option<&str>| {
            fold(std::slice::from_ref(&path), wanted).unwrap().incidents["memory-1"].steps.len()
        };
        assert_eq!(steps(None), 0);
        assert_eq!(steps(Some("other")), 0);
        assert_eq!(steps(Some("memory-1")), 2);
    }

    #[test]
    fn an_older_event_never_replaces_a_newer_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                line_of_incident(
                    IncidentChange::Resolved,
                    incident("memory-1", 300, Some(300), false),
                ),
                line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true)),
            ],
        );
        let folded = fold(&[path], None).unwrap();
        assert_eq!(folded.incidents["memory-1"].incident.resolved_at, Some(at(300)));
    }

    #[test]
    fn adopting_an_incident_keeps_the_newest_state_and_adds_the_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[line_of_incident(IncidentChange::Updated, incident("memory-1", 30, None, true))],
        );
        let mut folded = fold(&[path], None).unwrap();
        folded.adopt(incident("memory-1", 10, None, true));
        assert_eq!(folded.incidents["memory-1"].incident.updated_at, at(30));
        folded.adopt(incident("memory-1", 60, None, true));
        assert_eq!(folded.incidents["memory-1"].incident.updated_at, at(60));
        folded.adopt(incident("memory-9", 5, None, true));
        assert_eq!(folded.incidents.len(), 2);
    }

    #[test]
    fn lines_that_are_not_records_of_this_version_are_counted_and_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let mut future = serde_json::to_value(Record::Incident {
            header: Header::new("boot", 1),
            resource: BTreeMap::new(),
            event: IncidentEvent {
                change: IncidentChange::Opened,
                incident: incident("memory-7", 0, None, true),
            },
        })
        .unwrap();
        future["schema"] = 99.into();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                "not json at all".to_owned(),
                r#"{"record":"incident","schema":99}"#.to_owned(),
                future.to_string(),
                String::new(),
                line_of_finding(finding(0, "memory.high", Phase::Raised)),
                line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true)),
                line_of_incident(IncidentChange::Updated, incident("memory-1", 10, None, true))
                    [..40]
                    .to_owned(),
            ],
        );
        let folded = fold(&[path], None).unwrap();
        assert_eq!(folded.skipped, 4);
        assert_eq!(folded.incidents.keys().collect::<Vec<_>>(), ["memory-1"]);
    }

    #[test]
    fn bytes_that_are_not_text_do_not_stop_the_reading() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.jsonl");
        let mut bytes = vec![0xff, 0xfe, b'\n'];
        bytes.extend_from_slice(
            line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true))
                .as_bytes(),
        );
        bytes.push(b'\n');
        fs::write(&path, bytes).unwrap();
        let folded = fold(&[path], None).unwrap();
        assert_eq!(folded.skipped, 1);
        assert_eq!(folded.incidents.len(), 1);
    }

    #[test]
    fn a_line_without_a_final_newline_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.jsonl");
        fs::write(
            &path,
            line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true)),
        )
        .unwrap();
        assert_eq!(fold(&[path], None).unwrap().incidents.len(), 1);
    }

    #[test]
    fn a_line_over_the_limit_is_skipped_without_being_held_in_memory_and_reading_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.jsonl");
        let mut bytes = vec![b'x'; usize::try_from(LINE_LIMIT).unwrap() + 10];
        bytes.push(b'\n');
        bytes.extend_from_slice(
            line_of_incident(IncidentChange::Opened, incident("memory-1", 0, None, true))
                .as_bytes(),
        );
        bytes.push(b'\n');
        fs::write(&path, bytes).unwrap();
        let folded = fold(&[path], None).unwrap();
        assert_eq!(folded.skipped, 1);
        assert_eq!(folded.incidents.len(), 1);
    }

    #[test]
    fn the_limit_applies_to_the_text_of_the_line_and_not_to_its_newline() {
        let at_the_limit = usize::try_from(LINE_LIMIT).unwrap();
        let mut buffer = Vec::new();

        let mut exact = vec![b'a'; at_the_limit];
        exact.push(b'\n');
        let mut reader = Cursor::new(exact);
        assert_eq!(next_line(&mut reader, &mut buffer).unwrap(), Some(true));
        assert_eq!(buffer.len(), at_the_limit + 1);
        assert_eq!(next_line(&mut reader, &mut buffer).unwrap(), None);

        let mut over = vec![b'a'; at_the_limit + 1];
        over.push(b'\n');
        over.extend_from_slice(b"next\n");
        let mut reader = Cursor::new(over);
        assert_eq!(next_line(&mut reader, &mut buffer).unwrap(), Some(false));
        assert_eq!(next_line(&mut reader, &mut buffer).unwrap(), Some(true));
        assert_eq!(buffer, b"next\n");

        let mut unterminated = Cursor::new(vec![b'a'; at_the_limit + 1]);
        assert_eq!(next_line(&mut unterminated, &mut buffer).unwrap(), Some(false));
        assert_eq!(next_line(&mut unterminated, &mut buffer).unwrap(), None);
    }

    #[test]
    fn discarding_the_rest_of_a_line_stops_after_its_newline_or_at_the_end() {
        let mut reader = Cursor::new(b"abc\ndef".to_vec());
        discard_rest(&mut reader).unwrap();
        let mut left = String::new();
        std::io::Read::read_to_string(&mut reader, &mut left).unwrap();
        assert_eq!(left, "def");
        let mut empty = Cursor::new(Vec::new());
        discard_rest(&mut empty).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error_that_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent.jsonl");
        let error = fold(std::slice::from_ref(&missing), None).unwrap_err();
        let RecordsError { path, .. } = &error;
        assert_eq!(path, &missing);
        assert!(error.to_string().starts_with("cannot read "), "{error}");
        let other = findings_of(&[missing], &BTreeSet::new(), at(0), None).unwrap_err();
        assert!(other.to_string().contains("absent.jsonl"), "{other}");
    }

    #[test]
    fn only_the_findings_of_the_wanted_members_inside_the_window_are_collected_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = finding(0, "memory.high", Phase::Raised).id();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                line_of_finding(finding(40, "memory.high", Phase::Updated)),
                line_of_finding(finding(5, "other.rule", Phase::Raised)),
                line_of_finding(finding(10, "memory.high", Phase::Raised)),
                line_of_finding(finding(1, "memory.high", Phase::Raised)),
                line_of_finding(finding(90, "memory.high", Phase::Raised)),
                line_of_incident(IncidentChange::Opened, incident("memory-1", 10, None, true)),
            ],
        );
        let ids = BTreeSet::from([wanted]);
        let Collected { findings, dropped } =
            findings_of(std::slice::from_ref(&path), &ids, at(5), Some(at(60))).unwrap();
        assert_eq!(dropped, 0);
        let times: Vec<u64> = findings.iter().map(|finding| finding.at.as_unix_millis()).collect();
        assert_eq!(times, [at(10).as_unix_millis(), at(40).as_unix_millis()]);
        let open_ended = findings_of(&[path], &ids, at(5), None).unwrap();
        assert_eq!(open_ended.findings.len(), 3);
    }

    fn forecast_finding(seconds: u64, rule: &str, phase: Phase) -> Finding {
        Finding { observer: "forecast".to_owned(), ..finding(seconds, rule, phase) }
    }

    #[test]
    fn the_latest_finding_of_each_rule_and_series_is_kept_for_one_observer() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "records.jsonl",
            &[
                line_of_finding(forecast_finding(10, "storage.fs", Phase::Raised)),
                line_of_finding(finding(15, "memory.high", Phase::Raised)),
                line_of_finding(forecast_finding(30, "storage.fs", Phase::Cleared)),
                line_of_finding(forecast_finding(20, "storage.fs", Phase::Updated)),
                line_of_finding(forecast_finding(25, "storage.inodes", Phase::Raised)),
                "not a record".to_owned(),
            ],
        );
        let latest = latest_findings(&[path], "forecast").unwrap();
        assert_eq!(latest.dropped, 0);
        assert_eq!(latest.findings.len(), 2);
        let fs = latest.findings.values().find(|finding| finding.rule == "storage.fs").unwrap();
        assert_eq!((fs.phase, fs.at), (Phase::Cleared, at(30)));
    }

    #[test]
    fn the_number_of_kept_findings_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let lines: Vec<String> = (0..=LATEST_LIMIT)
            .map(|index| {
                let mut finding = forecast_finding(1, "storage.fs", Phase::Raised);
                finding.subject.metric = format!("fs.series_{index}");
                line_of_finding(finding)
            })
            .collect();
        let path = write(dir.path(), "records.jsonl", &lines);
        let latest = latest_findings(&[path], "forecast").unwrap();
        assert_eq!(latest.findings.len(), LATEST_LIMIT);
        assert_eq!(latest.dropped, 1);
    }
}
