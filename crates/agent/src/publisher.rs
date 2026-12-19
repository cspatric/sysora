use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::{Record, Sink};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinkStatus {
    pub name: String,
    pub failing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

struct Channel {
    sink: Box<dyn Sink>,
    failing: bool,
}

#[derive(Default)]
pub(crate) struct Publisher {
    channels: Vec<Channel>,
    errors: u64,
}

impl Publisher {
    pub(crate) fn new(sinks: Vec<Box<dyn Sink>>) -> Self {
        let channels = sinks.into_iter().map(|sink| Channel { sink, failing: false }).collect();
        Self { channels, errors: 0 }
    }

    pub(crate) fn len(&self) -> usize {
        self.channels.len()
    }

    pub(crate) fn errors(&self) -> u64 {
        self.errors
    }

    pub(crate) fn statuses(&self) -> Vec<SinkStatus> {
        self.channels
            .iter()
            .map(|channel| SinkStatus {
                name: channel.sink.name().to_owned(),
                failing: channel.failing,
                detail: channel.sink.detail(),
            })
            .collect()
    }

    pub(crate) fn publish(&mut self, records: &[Record]) -> usize {
        if records.is_empty() {
            return 0;
        }
        let mut failures = 0;
        for channel in &mut self.channels {
            let outcome = channel.sink.publish(records);
            if settle(channel, outcome) {
                failures += 1;
            }
        }
        self.errors += u64::try_from(failures).unwrap_or(u64::MAX);
        failures
    }

    pub(crate) fn flush(&mut self) {
        for channel in &mut self.channels {
            let outcome = channel.sink.flush();
            settle(channel, outcome);
        }
    }
}

impl std::fmt::Debug for Publisher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Publisher")
            .field("sinks", &self.channels.len())
            .field("errors", &self.errors)
            .finish()
    }
}

fn settle(channel: &mut Channel, outcome: Result<(), crate::SinkError>) -> bool {
    match outcome {
        Ok(()) => {
            if channel.failing {
                info!(sink = channel.sink.name(), "the sink recovered");
                channel.failing = false;
            }
            false
        }
        Err(error) => {
            if !channel.failing {
                warn!(sink = channel.sink.name(), %error, "the sink is failing, records are being dropped");
                channel.failing = true;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
    use sysora_telemetry::Timestamp;

    use super::Publisher;
    use crate::{MemorySink, Record, Sink, SinkError};

    struct Switchable {
        broken: Arc<AtomicBool>,
    }

    impl Sink for Switchable {
        fn name(&self) -> &'static str {
            "switchable"
        }

        fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
            if self.broken.load(Ordering::SeqCst) {
                Err(SinkError::Write {
                    target: "switchable".to_owned(),
                    source: io::Error::other("disk full"),
                })
            } else {
                Ok(())
            }
        }
    }

    fn record() -> Record {
        Record::Finding {
            header: crate::sink::Header::new("boot", 1),
            resource: BTreeMap::new(),
            finding: Finding {
                at: Timestamp::from_unix_millis(1),
                observer: "threshold".to_owned(),
                rule: "memory.high_usage".to_owned(),
                domain: Domain::Memory,
                severity: Severity::Warning,
                phase: Phase::Raised,
                subject: Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() },
                summary: "Memory usage is high".to_owned(),
                evidence: BTreeMap::new(),
                windows: Vec::new(),
            },
        }
    }

    struct Detailed;

    impl Sink for Detailed {
        fn name(&self) -> &'static str {
            "detailed"
        }

        fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
            Ok(())
        }

        fn detail(&self) -> Option<serde_json::Value> {
            Some(serde_json::json!({"state": "connected"}))
        }
    }

    #[test]
    fn a_sink_can_report_detail_and_others_report_none() {
        let publisher = Publisher::new(vec![Box::new(Detailed), Box::new(MemorySink::new())]);
        let statuses = publisher.statuses();
        assert_eq!(statuses[0].detail, Some(serde_json::json!({"state": "connected"})));
        assert_eq!(statuses[1].detail, None);
        let text = serde_json::to_string(&statuses[1]).unwrap();
        assert!(!text.contains("detail"));
    }

    #[test]
    fn records_reach_every_sink() {
        let first = MemorySink::new();
        let second = MemorySink::new();
        let mut publisher = Publisher::new(vec![Box::new(first.clone()), Box::new(second.clone())]);
        assert_eq!(publisher.publish(&[record()]), 0);
        assert_eq!(first.records().len(), 1);
        assert_eq!(second.records().len(), 1);
        assert_eq!(publisher.len(), 2);
    }

    #[test]
    fn an_empty_batch_touches_no_sink() {
        let broken = Arc::new(AtomicBool::new(true));
        let mut publisher = Publisher::new(vec![Box::new(Switchable { broken })]);
        assert_eq!(publisher.publish(&[]), 0);
        assert_eq!(publisher.errors(), 0);
    }

    #[test]
    fn a_failing_sink_does_not_stop_the_others() {
        let broken = Arc::new(AtomicBool::new(true));
        let healthy = MemorySink::new();
        let mut publisher = Publisher::new(vec![
            Box::new(Switchable { broken: Arc::clone(&broken) }),
            Box::new(healthy.clone()),
        ]);
        assert_eq!(publisher.publish(&[record()]), 1);
        assert_eq!(healthy.records().len(), 1);
        assert_eq!(publisher.errors(), 1);
        let statuses = publisher.statuses();
        assert!(statuses[0].failing);
        assert!(!statuses[1].failing);
    }

    #[test]
    fn errors_accumulate_and_a_sink_can_recover() {
        let broken = Arc::new(AtomicBool::new(true));
        let mut publisher =
            Publisher::new(vec![Box::new(Switchable { broken: Arc::clone(&broken) })]);
        publisher.publish(&[record()]);
        publisher.publish(&[record()]);
        assert_eq!(publisher.errors(), 2);
        broken.store(false, Ordering::SeqCst);
        assert_eq!(publisher.publish(&[record()]), 0);
        assert!(!publisher.statuses()[0].failing);
        assert_eq!(publisher.errors(), 2);
    }
}
