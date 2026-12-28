use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_agent::TraceReader;
use sysora_tool::{
    Capability, Cost, Descriptor, EvidenceRef, Execution, ObjectSchema, Origin, RiskClass, Schema,
    Scope, Sensitivity, Tool, ToolError, ToolOutput,
};

pub const MAX_POINTS: i64 = 1_000;
pub const MAX_ROUNDS_SCANNED: u64 = 2_000_000;
const DEFAULT_POINTS: usize = 60;

#[derive(Debug)]
pub struct SeriesSummary {
    descriptor: Descriptor,
    trace: PathBuf,
    max_rounds: u64,
}

impl SeriesSummary {
    pub fn new(trace: PathBuf) -> Self {
        let descriptor = Descriptor {
            name: "evidence.series".to_owned(),
            description: "Summarises the last values of one metric from the recorded trace: count, first and last time, minimum, maximum, mean and the last value. Every label set of the metric is counted together.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(3),
            input: Schema::object(
                ObjectSchema::new()
                    .required("series", Schema::identifier(), "the metric name, for example mem.used_percent")
                    .optional("last_points", Schema::integer(Some(1), Some(MAX_POINTS)), "how many of the newest values to use"),
            ),
            output: Schema::object(
                ObjectSchema::new()
                    .required("series", Schema::identifier(), "the metric name")
                    .required("points", Schema::integer(Some(0), None), "values used")
                    .required("label_sets", Schema::integer(Some(0), None), "label sets seen in those values")
                    .optional("first_at_unix_ms", Schema::integer(Some(0), None), "time of the oldest value")
                    .optional("last_at_unix_ms", Schema::integer(Some(0), None), "time of the newest value")
                    .optional("min", Schema::number(None, None), "smallest value")
                    .optional("max", Schema::number(None, None), "largest value")
                    .optional("mean", Schema::number(None, None), "mean of the values")
                    .optional("last", Schema::number(None, None), "newest value")
                    .required("trace_truncated", Schema::boolean(), "whether the trace ends in a torn line")
                    .required("scan_limited", Schema::boolean(), "whether the scan stopped at its round limit"),
            ),
            output_sensitivity: Sensitivity::Aggregate,
            idempotent: true,
            reversible: false,
            capability_kinds: vec!["series.read".to_owned()],
            max_output_bytes: 2048,
            timeout: Duration::from_secs(30),
            origin: Origin::Builtin,
        };
        Self { descriptor, trace, max_rounds: MAX_ROUNDS_SCANNED }
    }

    #[must_use]
    pub fn scanning_at_most(mut self, rounds: u64) -> Self {
        self.max_rounds = rounds.min(MAX_ROUNDS_SCANNED);
        self
    }
}

impl Tool for SeriesSummary {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, arguments: &Value) -> Result<Vec<Capability>, ToolError> {
        let name = arguments["series"]
            .as_str()
            .ok_or_else(|| ToolError::Failed("the series is missing".to_owned()))?;
        Ok(vec![Capability::new("series.read", Scope::names(&[name]))])
    }

    fn execute(&self, execution: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        let name = execution.arguments["series"]
            .as_str()
            .ok_or_else(|| ToolError::Failed("the series is missing".to_owned()))?;
        if !execution.handle.permits("series.read", name) {
            return Err(ToolError::Denied("the grant does not cover this series".to_owned()));
        }
        let wanted = execution.arguments["last_points"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(DEFAULT_POINTS);
        let mut reader = TraceReader::open(&self.trace)
            .map_err(|_| ToolError::Failed("the trace cannot be read".to_owned()))?;
        let mut newest: VecDeque<(u64, f64, String)> = VecDeque::new();
        let mut rounds = 0_u64;
        let mut limited = false;
        loop {
            if execution.handle.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            if rounds >= self.max_rounds {
                limited = true;
                break;
            }
            let observation = reader
                .next_observation()
                .map_err(|_| ToolError::Failed("the trace cannot be decoded".to_owned()))?;
            let Some(observation) = observation else {
                break;
            };
            rounds += 1;
            for sample in observation.samples.iter().filter(|sample| sample.metric.name() == name) {
                if sample.value.is_finite() {
                    newest.push_back((
                        sample.at.as_unix_millis(),
                        sample.value,
                        format!("{:?}", sample.labels),
                    ));
                    if newest.len() > wanted {
                        newest.pop_front();
                    }
                }
            }
        }
        let truncated = reader.truncated();
        let evidence = vec![EvidenceRef::new("series", name)];
        let mut value = json!({
            "series": name,
            "points": newest.len(),
            "label_sets": newest.iter().map(|entry| entry.2.as_str()).collect::<BTreeSet<_>>().len(),
            "trace_truncated": truncated,
            "scan_limited": limited,
        });
        if let (Some(first), Some(last)) = (newest.front(), newest.back()) {
            let values: Vec<f64> = newest.iter().map(|entry| entry.1).collect();
            let sum: f64 = values.iter().sum();
            let count =
                sysora_telemetry::lossy_f64(u64::try_from(values.len()).unwrap_or(u64::MAX));
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if let Some(object) = value.as_object_mut() {
                object.insert("first_at_unix_ms".to_owned(), json!(first.0));
                object.insert("last_at_unix_ms".to_owned(), json!(last.0));
                object.insert("min".to_owned(), json!(min));
                object.insert("max".to_owned(), json!(max));
                object.insert("mean".to_owned(), json!(sum / count));
                object.insert("last".to_owned(), json!(last.1));
            }
        }
        Ok(ToolOutput { value, evidence })
    }
}
