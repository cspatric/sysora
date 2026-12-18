use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Serialize;
use sysora_telemetry::Timestamp;

use crate::class::{DataClass, Sensitivity};
use crate::error::ErrorKind;
use crate::gate::Reason;
use crate::message::{PartCounts, Usage};

pub const DEFAULT_CAPACITY: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Refused { blocked: u32, reasons: Vec<Reason> },
    Succeeded,
    Failed { kind: ErrorKind },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditRecord {
    pub sequence: u64,
    pub at: Timestamp,
    pub role: Option<String>,
    pub provider: String,
    pub model: String,
    pub class: DataClass,
    pub ceiling: Sensitivity,
    pub attempt: u32,
    pub fallback_from: Option<String>,
    pub outcome: Outcome,
    pub parts: PartCounts,
    pub request_bytes: u64,
    pub estimated_input_tokens: u32,
    pub request_digest: String,
    pub usage: Usage,
    pub latency_millis: Option<u64>,
}

#[derive(Debug)]
struct Inner {
    records: VecDeque<AuditRecord>,
    next: u64,
    evicted: u64,
}

#[derive(Debug)]
pub struct AuditLog {
    capacity: usize,
    inner: Mutex<Inner>,
}

impl AuditLog {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(Inner { records: VecDeque::new(), next: 1, evicted: 0 }),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn record(&self, mut record: AuditRecord) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let sequence = inner.next;
        inner.next += 1;
        if inner.records.len() >= self.capacity {
            inner.records.pop_front();
            inner.evicted += 1;
        }
        record.sequence = sequence;
        inner.records.push_back(record);
        sequence
    }

    pub fn snapshot(&self) -> Vec<AuditRecord> {
        let inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.records.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn evicted(&self) -> u64 {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).evicted
    }
}

impl Default for AuditLog {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{AuditLog, AuditRecord, Outcome};
    use crate::class::{DataClass, Sensitivity};
    use crate::message::{PartCounts, Usage};

    fn draft(model: &str) -> AuditRecord {
        AuditRecord {
            sequence: 0,
            at: Timestamp::from_unix_millis(1_000),
            role: Some("reasoner".to_owned()),
            provider: "local".to_owned(),
            model: model.to_owned(),
            class: DataClass::Local,
            ceiling: Sensitivity::Restricted,
            attempt: 1,
            fallback_from: None,
            outcome: Outcome::Succeeded,
            parts: PartCounts::default(),
            request_bytes: 10,
            estimated_input_tokens: 4,
            request_digest: "00".repeat(32),
            usage: Usage::default(),
            latency_millis: Some(12),
        }
    }

    #[test]
    fn records_get_increasing_sequence_numbers() {
        let log = AuditLog::new(8);
        assert!(log.is_empty());
        assert_eq!(log.record(draft("a")), 1);
        assert_eq!(log.record(draft("b")), 2);
        let records = log.snapshot();
        assert_eq!(records.iter().map(|record| record.sequence).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(records[1].model, "b");
    }

    #[test]
    fn the_log_is_bounded_and_counts_what_it_dropped() {
        let log = AuditLog::new(3);
        for index in 0..10 {
            log.record(draft(&format!("m{index}")));
        }
        assert_eq!(log.len(), 3);
        assert_eq!(log.evicted(), 7);
        let models: Vec<String> = log.snapshot().into_iter().map(|record| record.model).collect();
        assert_eq!(models, ["m7", "m8", "m9"]);
    }

    #[test]
    fn a_zero_capacity_still_keeps_one_record() {
        let log = AuditLog::new(0);
        assert_eq!(log.capacity(), 1);
        log.record(draft("a"));
        log.record(draft("b"));
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn a_record_serializes_without_any_content_field() {
        let log = AuditLog::default();
        log.record(draft("a"));
        let json = serde_json::to_string(&log.snapshot()[0]).unwrap();
        for forbidden in ["text", "content", "arguments", "prompt", "message"] {
            assert!(!json.contains(&format!("\"{forbidden}\"")), "{json}");
        }
        assert!(json.contains("\"request_digest\""));
    }

    #[test]
    fn the_log_is_shared_safely_between_threads() {
        let log = std::sync::Arc::new(AuditLog::new(64));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let log = std::sync::Arc::clone(&log);
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        log.record(draft("t"));
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(log.len(), 64);
        assert_eq!(log.evicted(), 200 - 64);
        let sequences: Vec<u64> = log.snapshot().iter().map(|record| record.sequence).collect();
        assert!(sequences.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
