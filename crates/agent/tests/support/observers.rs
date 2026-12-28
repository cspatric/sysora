use std::collections::BTreeMap;

use sysora_observers::{Domain, Finding, Observer, Output, Phase, Severity, Subject, Update};
use sysora_telemetry::{Labels, SeriesKey};

#[derive(Default)]
pub struct Canary {
    raised: bool,
}

impl Observer for Canary {
    fn name(&self) -> &'static str {
        "canary"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        if self.raised {
            return;
        }
        self.raised = true;
        output.finding(Finding {
            at: update.at,
            observer: "canary".to_owned(),
            rule: "custom.canary".to_owned(),
            domain: Domain::Other,
            severity: Severity::Warning,
            phase: Phase::Raised,
            subject: Subject::of(&SeriesKey::new("custom.signal", Labels::new())),
            summary: "The canary observer fired".to_owned(),
            evidence: BTreeMap::from([("signal".to_owned(), 1.0)]),
            windows: Vec::new(),
        });
    }
}

pub struct Exploding;

impl Observer for Exploding {
    fn name(&self) -> &'static str {
        "exploding"
    }

    fn observe(&mut self, _update: &Update<'_>, _output: &mut Output) {
        panic!("the custom observer failed");
    }
}

pub struct Chatty {
    pub findings: usize,
    pub summary: String,
    pub label: String,
}

impl Observer for Chatty {
    fn name(&self) -> &'static str {
        "chatty"
    }

    fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
        for index in 0..self.findings {
            output.finding(Finding {
                at: update.at,
                observer: "chatty".to_owned(),
                rule: "custom.chatty".to_owned(),
                domain: Domain::Other,
                severity: Severity::Warning,
                phase: Phase::Raised,
                subject: Subject {
                    metric: format!("custom.signal{index}"),
                    labels: BTreeMap::from([("cmdline".to_owned(), self.label.clone())]),
                },
                summary: self.summary.clone(),
                evidence: BTreeMap::new(),
                windows: Vec::new(),
            });
        }
    }
}
