use sysora_telemetry::Timestamp;

pub const PRIORITIES: [&str; 8] =
    ["emerg", "alert", "crit", "err", "warning", "notice", "info", "debug"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEvent {
    pub at: Timestamp,
    pub priority: u8,
    pub unit: Option<String>,
    pub message: String,
    pub redactions: u64,
    pub entry_micros: Option<u64>,
}

impl JournalEvent {
    pub fn priority_name(&self) -> &'static str {
        PRIORITIES.get(usize::from(self.priority)).copied().unwrap_or("none")
    }

    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = vec![("priority", self.priority_name().to_owned())];
        if let Some(unit) = &self.unit {
            fields.push(("unit", unit.clone()));
        }
        if let Some(micros) = self.entry_micros {
            fields.push(("entry_micros", micros.to_string()));
        }
        fields.push(("redactions", self.redactions.to_string()));
        fields.push(("message", self.message.clone()));
        fields
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::JournalEvent;

    #[test]
    fn an_event_names_its_priority_and_lists_its_fields() {
        let event = JournalEvent {
            at: Timestamp::from_unix_millis(5),
            priority: 3,
            unit: Some("app.service".to_owned()),
            message: "text".to_owned(),
            redactions: 2,
            entry_micros: Some(7),
        };
        assert_eq!(event.priority_name(), "err");
        let fields = event.fields();
        assert!(fields.contains(&("unit", "app.service".to_owned())));
        assert!(fields.contains(&("redactions", "2".to_owned())));
        assert!(fields.contains(&("entry_micros", "7".to_owned())));
        assert_eq!(fields.last(), Some(&("message", "text".to_owned())));
        let bare = JournalEvent { priority: 9, unit: None, entry_micros: None, ..event };
        assert_eq!(bare.priority_name(), "none");
        assert_eq!(bare.fields().len(), 3);
    }
}
