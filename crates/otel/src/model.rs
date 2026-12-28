#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "critical" => Self::Critical,
            "warning" => Self::Warning,
            _ => Self::Info,
        }
    }

    pub(crate) const fn number(self) -> u8 {
        match self {
            Self::Info => 9,
            Self::Warning => 13,
            Self::Critical => 17,
        }
    }

    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Critical => "ERROR",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Id(String),
    Int(i64),
    Bool(bool),
    Double(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub at_ms: u64,
    pub severity: Severity,
    pub event: String,
    pub body: String,
    pub attributes: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MetricPoint {
    pub name: String,
    pub description: String,
    pub unit: String,
    pub at_ms: u64,
    pub value: Value,
    pub attributes: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    Log(LogEntry),
    Metric(MetricPoint),
}
