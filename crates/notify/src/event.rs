use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Warning,
    Critical,
}

impl Level {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "info" => Some(Self::Info),
            "warning" => Some(Self::Warning),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub tenant: String,
    pub host_id: String,
    pub host_name: String,
    pub incident_id: String,
    pub domain: String,
    pub level: Level,
    pub resolved: bool,
    pub opened_ms: u64,
    pub updated_ms: u64,
    pub resolved_ms: Option<u64>,
    pub summary: String,
}

impl Event {
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}\u{1f}{}\u{1f}{}", self.tenant, self.host_id, self.incident_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    Opened,
    Escalated,
    Resolved,
    Test,
    TestResolved,
}

impl Transition {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Escalated => "escalated",
            Self::Resolved => "resolved",
            Self::Test => "test",
            Self::TestResolved => "test_resolved",
        }
    }

    #[must_use]
    pub const fn resolves(self) -> bool {
        matches!(self, Self::Resolved | Self::TestResolved)
    }
}

#[cfg(test)]
mod tests {
    use super::{Level, Transition};

    #[test]
    fn levels_order_by_urgency_and_round_trip_through_their_names() {
        assert!(Level::Info < Level::Warning && Level::Warning < Level::Critical);
        for level in [Level::Info, Level::Warning, Level::Critical] {
            assert_eq!(Level::parse(level.as_str()), Some(level));
        }
        assert_eq!(Level::parse("fatal"), None);
        assert_eq!(Level::parse(""), None);
    }

    #[test]
    fn only_resolutions_resolve() {
        assert!(Transition::Resolved.resolves() && Transition::TestResolved.resolves());
        assert!(!Transition::Opened.resolves() && !Transition::Escalated.resolves());
        assert!(!Transition::Test.resolves());
    }
}
