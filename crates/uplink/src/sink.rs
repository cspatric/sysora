use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use sysora_agent::{Record, Sink, SinkError};
use sysora_protocol::{MAX_BOOT_ID_LEN, MAX_ID_LEN, RecordKind};

use crate::envelope;
use crate::queue::Item;
use crate::redact::Redactor;
use crate::stats::{Description, Shared};

const FLUSH_WAIT: Duration = Duration::from_secs(2);
const JSON: &str = "application/json";

pub struct HubSink {
    shared: Arc<Shared>,
    redactor: Arc<dyn Redactor>,
    max_record_bytes: usize,
}

impl HubSink {
    pub(crate) fn new(
        shared: Arc<Shared>,
        redactor: Arc<dyn Redactor>,
        max_record_bytes: usize,
    ) -> Self {
        Self { shared, redactor, max_record_bytes }
    }

    fn describe(&self, record: &Record) {
        self.shared.describe_if_missing(|| {
            let (header, resource) = match record {
                Record::Finding { header, resource, .. }
                | Record::Incident { header, resource, .. }
                | Record::Shadow { header, resource, .. } => (header, resource),
            };
            Description { boot_id: header.boot_id.clone(), resource: resource.clone() }
        });
    }

    fn convert(&self, record: &Record) -> Option<(u64, Vec<u8>)> {
        let payload = serde_json::to_vec(record).ok()?;
        let (kind, header, at_ms, id) = match record {
            Record::Finding { header, finding, .. } => {
                (RecordKind::Finding, header, finding.at.as_unix_millis(), String::new())
            }
            Record::Incident { header, event, .. } => (
                RecordKind::Incident,
                header,
                event.incident.updated_at.as_unix_millis(),
                event.incident.id.chars().take(MAX_ID_LEN).collect(),
            ),
            Record::Shadow { .. } => return None,
        };
        if payload.len() > self.max_record_bytes {
            return None;
        }
        let converted = sysora_protocol::Record {
            kind,
            schema: header.schema,
            boot_id: header.boot_id.chars().take(MAX_BOOT_ID_LEN).collect(),
            seq: header.seq,
            at_ms,
            content_type: JSON.to_owned(),
            payload,
            id,
        };
        envelope::encode(&converted).map(|bytes| (at_ms, bytes))
    }
}

impl fmt::Debug for HubSink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HubSink")
            .field("max_record_bytes", &self.max_record_bytes)
            .finish_non_exhaustive()
    }
}

impl Sink for HubSink {
    fn name(&self) -> &'static str {
        "hub"
    }

    fn publish(&mut self, records: &[Record]) -> Result<(), SinkError> {
        let mut lost = 0_u64;
        for record in records {
            self.describe(record);
            let Some(redacted) = self.redactor.redact(record) else {
                self.shared.update(|stats| stats.filtered_records += 1);
                continue;
            };
            if let Some((at_ms, envelope)) = self.convert(&redacted) {
                lost += self.shared.queue.push(Item { at_ms, envelope });
            } else {
                self.shared.update(|stats| stats.oversized_records += 1);
                lost += 1;
            }
        }
        if lost == 0 {
            return Ok(());
        }
        Err(SinkError::Write {
            target: "hub queue".to_owned(),
            source: io::Error::other(format!(
                "{lost} records were dropped before reaching the spool"
            )),
        })
    }

    fn flush(&mut self) -> Result<(), SinkError> {
        self.shared.queue.flush(FLUSH_WAIT);
        Ok(())
    }

    fn detail(&self) -> Option<serde_json::Value> {
        Some(self.shared.snapshot().to_json())
    }
}
