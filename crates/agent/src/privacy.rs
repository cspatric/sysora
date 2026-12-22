use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sysora_observers::{Finding, Incident, Subject};
use sysora_redact::{
    Decision, PrivacySettings, Redact, Redactor, Report, SamplingSettings, SharedSampling,
};

use crate::{ConfigProblem, Record, Resource};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyStatus {
    pub redact_secrets: bool,
    pub external_upload: bool,
    pub records_changed: u64,
    #[serde(default)]
    pub masked: BTreeMap<String, u64>,
    #[serde(default)]
    pub truncated_bytes: u64,
}

#[derive(Debug)]
pub(crate) struct Guard {
    redactor: Redactor,
    sampling: SharedSampling,
    redact_secrets: bool,
    external_upload: bool,
    records_changed: u64,
    report: Report,
}

fn text(redactor: &Redactor, value: &mut String, report: &mut Report) {
    let redacted = Redact::redact(redactor, value.as_str(), report);
    if let Cow::Owned(replacement) = redacted {
        *value = replacement;
    }
}

fn field(redactor: &Redactor, key: &str, value: &mut String, report: &mut Report) {
    let redacted = Redact::redact_field(redactor, key, value.as_str(), report);
    if let Cow::Owned(replacement) = redacted {
        *value = replacement;
    }
}

fn subject(redactor: &Redactor, subject: &mut Subject, report: &mut Report) {
    for (key, value) in &mut subject.labels {
        field(redactor, key, value, report);
    }
}

fn resource(redactor: &Redactor, resource: &mut Resource, report: &mut Report) {
    for (key, value) in resource.iter_mut() {
        field(redactor, key, value, report);
    }
}

fn finding(redactor: &Redactor, finding: &mut Finding, report: &mut Report) {
    text(redactor, &mut finding.summary, report);
    subject(redactor, &mut finding.subject, report);
    for window in &mut finding.windows {
        subject(redactor, &mut window.subject, report);
    }
}

fn incident(redactor: &Redactor, incident: &mut Incident, report: &mut Report) {
    for member in &mut incident.members {
        text(redactor, &mut member.finding, report);
        text(redactor, &mut member.summary, report);
        subject(redactor, &mut member.subject, report);
    }
}

impl Guard {
    pub(crate) fn new(
        privacy: &PrivacySettings,
        sampling: &SamplingSettings,
    ) -> Result<Self, ConfigProblem> {
        Ok(Self {
            redactor: Redactor::new(privacy)?,
            sampling: SharedSampling::new(sampling.clone())?,
            redact_secrets: privacy.redact_secrets,
            external_upload: privacy.external_upload,
            records_changed: 0,
            report: Report::default(),
        })
    }

    pub(crate) fn sampling(&self) -> &SharedSampling {
        &self.sampling
    }

    pub(crate) fn admit(&self, finding: &Finding, now: Instant) -> bool {
        self.sampling.offer(&finding.observer, now) == Decision::Accept
    }

    pub(crate) fn scrub(&mut self, record: Record) -> Record {
        let mut report = Report::default();
        let record = match record {
            Record::Finding { header, mut resource, finding: mut found } => {
                self::resource(&self.redactor, &mut resource, &mut report);
                finding(&self.redactor, &mut found, &mut report);
                Record::Finding { header, resource, finding: found }
            }
            Record::Shadow { header, mut resource, finding: mut found } => {
                self::resource(&self.redactor, &mut resource, &mut report);
                finding(&self.redactor, &mut found, &mut report);
                Record::Shadow { header, resource, finding: found }
            }
            Record::Incident { header, mut resource, mut event } => {
                self::resource(&self.redactor, &mut resource, &mut report);
                incident(&self.redactor, &mut event.incident, &mut report);
                Record::Incident { header, resource, event }
            }
        };
        if !report.is_clean() {
            self.records_changed = self.records_changed.saturating_add(1);
            self.report.merge(&report);
        }
        record
    }

    pub(crate) fn scrub_incident(&self, mut open: Incident) -> Incident {
        let mut report = Report::default();
        incident(&self.redactor, &mut open, &mut report);
        open
    }

    pub(crate) fn status(&self) -> PrivacyStatus {
        PrivacyStatus {
            redact_secrets: self.redact_secrets,
            external_upload: self.external_upload,
            records_changed: self.records_changed,
            masked: self
                .report
                .iter()
                .map(|(kind, count)| (kind.name().to_owned(), count))
                .collect(),
            truncated_bytes: self.report.truncated_bytes,
        }
    }
}
