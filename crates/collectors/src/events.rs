use sysora_telemetry::Timestamp;

use crate::journal::JournalEvent;
use crate::kernel_log::KernelEvent;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    Kernel(KernelEvent),
    Journal(JournalEvent),
}

impl HostEvent {
    pub fn at(&self) -> Timestamp {
        match self {
            Self::Kernel(event) => event.at,
            Self::Journal(event) => event.at,
        }
    }

    pub const fn source(&self) -> &'static str {
        match self {
            Self::Kernel(_) => "kernel-log",
            Self::Journal(_) => "journal",
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Kernel(event) => event.kind.name(),
            Self::Journal(_) => "journal_entry",
        }
    }

    pub fn fields(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Kernel(event) => event.fields(),
            Self::Journal(event) => event.fields(),
        }
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::HostEvent;
    use crate::kernel_log::{AllocationFailure, Evidence, KernelEvent, KernelEventKind};

    #[test]
    fn a_kernel_event_is_described_by_its_source_kind_time_and_fields() {
        let event = HostEvent::Kernel(KernelEvent {
            at: Timestamp::from_unix_millis(9),
            evidence: Evidence { boot_id: "b".to_owned(), sequence: 3, micros: 4 },
            kind: KernelEventKind::AllocationFailure(AllocationFailure {
                command: "app".to_owned(),
                order: 2,
            }),
        });
        assert_eq!(event.source(), "kernel-log");
        assert_eq!(event.kind(), "allocation_failure");
        assert_eq!(event.at(), Timestamp::from_unix_millis(9));
        assert!(event.fields().contains(&("order", "2".to_owned())));
        assert!(event.fields().contains(&("sequence", "3".to_owned())));
    }
}
