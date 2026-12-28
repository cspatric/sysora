use std::collections::BTreeMap;
use std::fmt::Write;

use sha2::{Digest, Sha256};
use sysora_agent::{Record, StatusReport};
use sysora_observers::{Member, Subject};

const MAX_SAFE_LABEL: usize = 64;

pub trait Redactor: Send + Sync {
    fn redact(&self, record: &Record) -> Option<Record>;

    fn redact_status(&self, _report: &mut StatusReport) {}
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Passthrough;

impl Redactor for Passthrough {
    fn redact(&self, record: &Record) -> Option<Record> {
        match record {
            Record::Shadow { .. } => None,
            _ => Some(record.clone()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Strict;

impl Redactor for Strict {
    fn redact(&self, record: &Record) -> Option<Record> {
        if matches!(record, Record::Shadow { .. }) {
            return None;
        }
        let mut record = record.clone();
        match &mut record {
            Record::Finding { finding, .. } => {
                finding.summary.clear();
                mask_subject(&mut finding.subject);
                for window in &mut finding.windows {
                    mask_subject(&mut window.subject);
                }
            }
            Record::Incident { event, .. } => {
                for member in &mut event.incident.members {
                    strip_member(member);
                }
            }
            Record::Shadow { .. } => {}
        }
        Some(record)
    }

    fn redact_status(&self, report: &mut StatusReport) {
        for incident in &mut report.incidents {
            for member in &mut incident.members {
                strip_member(member);
            }
        }
    }
}

fn strip_member(member: &mut Member) {
    member.summary.clear();
    if mask_subject(&mut member.subject) {
        let observer = member.finding.split_once('/').map_or("", |(observer, _)| observer);
        member.finding = format!("{observer}/{}/{}", member.rule, member.subject);
    }
}

fn mask_subject(subject: &mut Subject) -> bool {
    mask_labels(&mut subject.labels)
}

pub(crate) fn mask_labels(labels: &mut BTreeMap<String, String>) -> bool {
    let mut changed = false;
    for value in labels.values_mut() {
        if !is_safe(value) {
            *value = pseudonym(value);
            changed = true;
        }
    }
    changed
}

pub(crate) fn is_safe(value: &str) -> bool {
    value.len() <= MAX_SAFE_LABEL
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/' | b'@')
        })
}

pub(crate) fn pseudonym(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::from("h:");
    for byte in digest.iter().take(8) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_agent::{Header, Record};
    use sysora_observers::{
        Domain, EvidenceWindow, Finding, Incident, IncidentChange, IncidentEvent, Member, Phase,
        Severity, Subject,
    };
    use sysora_telemetry::Timestamp;

    use super::{Passthrough, Redactor, Strict, is_safe, pseudonym};

    fn subject(value: &str) -> Subject {
        Subject {
            metric: "proc.cpu_percent".to_owned(),
            labels: BTreeMap::from([("command".to_owned(), value.to_owned())]),
        }
    }

    fn finding(value: &str) -> Finding {
        Finding {
            at: Timestamp::from_unix_millis(1_000),
            observer: "threshold".to_owned(),
            rule: "cpu.high".to_owned(),
            domain: Domain::Cpu,
            severity: Severity::Warning,
            phase: Phase::Raised,
            subject: subject(value),
            summary: format!("process {value} uses too much cpu"),
            evidence: BTreeMap::from([("value".to_owned(), 97.0)]),
            windows: vec![EvidenceWindow {
                subject: subject(value),
                from: Timestamp::from_unix_millis(0),
                to: Timestamp::from_unix_millis(1_000),
                points: 3,
                bounded_by: None,
            }],
        }
    }

    fn finding_record(value: &str) -> Record {
        Record::Finding {
            header: Header::new("boot", 1),
            resource: BTreeMap::from([("host.name".to_owned(), "node-1".to_owned())]),
            finding: finding(value),
        }
    }

    fn incident_record(value: &str) -> Record {
        let source = finding(value);
        let member = Member {
            finding: source.id(),
            rule: source.rule.clone(),
            subject: source.subject.clone(),
            severity: Severity::Warning,
            summary: source.summary.clone(),
            since: Timestamp::from_unix_millis(1_000),
            cleared_at: None,
            occurrences: 1,
            last_raised_at: None,
        };
        Record::Incident {
            header: Header::new("boot", 2),
            resource: BTreeMap::new(),
            event: IncidentEvent {
                change: IncidentChange::Opened,
                incident: Incident {
                    id: "cpu-1000".to_owned(),
                    domain: Domain::Cpu,
                    severity: Severity::Warning,
                    peak_severity: Severity::Warning,
                    opened_at: Timestamp::from_unix_millis(1_000),
                    updated_at: Timestamp::from_unix_millis(1_000),
                    resolved_at: None,
                    members: vec![member],
                },
            },
        }
    }

    #[test]
    fn the_strict_default_drops_free_text_from_findings() {
        let redacted = Strict.redact(&finding_record("nginx")).unwrap();
        let Record::Finding { finding, .. } = redacted else { panic!("not a finding") };
        assert_eq!(finding.summary, "");
        assert_eq!(finding.subject.labels["command"], "nginx");
        assert_eq!(finding.evidence["value"], 97.0);
        assert_eq!(finding.windows.len(), 1);
    }

    #[test]
    fn the_strict_default_drops_member_summaries_from_incidents() {
        let redacted = Strict.redact(&incident_record("nginx")).unwrap();
        let Record::Incident { event, .. } = redacted else { panic!("not an incident") };
        assert_eq!(event.incident.members[0].summary, "");
        assert_eq!(event.incident.id, "cpu-1000");
    }

    #[test]
    fn labels_that_look_like_command_lines_or_urls_are_replaced_by_a_stable_pseudonym() {
        let secret = "curl -H 'Authorization: Bearer abc123' https://example.com/x?token=1";
        let redacted = Strict.redact(&finding_record(secret)).unwrap();
        let text = serde_json::to_string(&redacted).unwrap();
        assert!(!text.contains("Bearer"));
        assert!(!text.contains("token"));
        assert!(!text.contains("example.com"));
        let Record::Finding { finding, .. } = redacted else { panic!("not a finding") };
        assert_eq!(finding.subject.labels["command"], pseudonym(secret));
        assert_eq!(finding.windows[0].subject.labels["command"], pseudonym(secret));
        assert_ne!(pseudonym(secret), pseudonym("another"));
    }

    #[test]
    fn a_masked_label_keeps_the_incident_member_identity_consistent() {
        let secret = "python app.py --password hunter2";
        let redacted = Strict.redact(&incident_record(secret)).unwrap();
        let text = serde_json::to_string(&redacted).unwrap();
        assert!(!text.contains("hunter2"));
        let Record::Incident { event, .. } = redacted else { panic!("not an incident") };
        let member = &event.incident.members[0];
        assert_eq!(member.finding, format!("threshold/cpu.high/{}", member.subject));
    }

    #[test]
    fn identifier_like_values_are_kept() {
        for value in ["/", "/var/lib", "sda", "eth0", "nginx", "docker-1a2b.scope", "a@b:c_d-e"] {
            assert!(is_safe(value), "{value}");
        }
        for value in ["a b", "a=b", "a?b", "a;b", "$HOME", "ü", &"x".repeat(65)] {
            assert!(!is_safe(value), "{value}");
        }
    }

    #[test]
    fn the_passthrough_redactor_keeps_everything() {
        let original = finding_record("python app.py --password hunter2");
        assert_eq!(Passthrough.redact(&original).unwrap(), original);
    }

    #[test]
    fn a_pseudonym_is_short_and_reveals_nothing_readable() {
        let name = pseudonym("secret value");
        assert_eq!(name.len(), 18);
        assert!(name.starts_with("h:"));
        assert!(!name.contains("secret"));
    }
}
