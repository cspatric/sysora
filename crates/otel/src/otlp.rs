use serde_json::{Map, Number, Value as Json, json};
use sysora_redact::Redactor;

use crate::model::{LogEntry, MetricPoint, Value};

pub const SCOPE: &str = "sysora";
const TEXT_CHARS: usize = 2048;
const NAME_CHARS: usize = 128;

pub(crate) struct Resource {
    pub attributes: Vec<(String, String)>,
}

fn nanos(at_ms: u64) -> String {
    (u128::from(at_ms) * 1_000_000).to_string()
}

fn cut(text: &str, limit: usize) -> String {
    let mut out: String =
        text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).take(limit).collect();
    if text.chars().count() > limit {
        out.pop();
        out.push('\u{2026}');
    }
    out
}

fn identifier(text: &str) -> String {
    text.chars()
        .take(NAME_CHARS)
        .map(|c| if c.is_ascii_alphanumeric() || "._:@/+=-".contains(c) { c } else { '_' })
        .collect()
}

fn unit(text: &str) -> String {
    text.chars()
        .take(NAME_CHARS)
        .map(|c| if c.is_ascii_alphanumeric() || "._:@/+=-{}%".contains(c) { c } else { '_' })
        .collect()
}

fn any_value(value: &Value, redactor: &Redactor, key: &str) -> Option<Json> {
    Some(match value {
        Value::Text(text) => {
            json!({ "stringValue": cut(&redactor.redact_field(key, text).text, TEXT_CHARS) })
        }
        Value::Id(text) => json!({ "stringValue": identifier(text) }),
        Value::Int(number) => json!({ "intValue": number.to_string() }),
        Value::Bool(flag) => json!({ "boolValue": flag }),
        Value::Double(number) => json!({ "doubleValue": Number::from_f64(*number)? }),
    })
}

fn attributes(items: &[(String, Value)], redactor: &Redactor) -> Vec<Json> {
    items
        .iter()
        .filter_map(|(key, value)| {
            let value = any_value(value, redactor, key)?;
            Some(json!({ "key": identifier(key), "value": value }))
        })
        .collect()
}

fn resource_json(resource: &Resource) -> Json {
    let attributes: Vec<Json> = resource
        .attributes
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": { "stringValue": value } }))
        .collect();
    json!({ "attributes": attributes })
}

fn scope_json(version: &str) -> Json {
    json!({ "name": SCOPE, "version": version })
}

pub(crate) fn logs_request(
    resource: &Resource,
    version: &str,
    entries: &[LogEntry],
    observed_ms: u64,
    redactor: &Redactor,
) -> Json {
    let records: Vec<Json> = entries
        .iter()
        .map(|entry| {
            let mut attributes = attributes(&entry.attributes, redactor);
            attributes.insert(0, json!({ "key": "event.name", "value": { "stringValue": identifier(&entry.event) } }));
            json!({
                "timeUnixNano": nanos(entry.at_ms),
                "observedTimeUnixNano": nanos(observed_ms),
                "severityNumber": entry.severity.number(),
                "severityText": entry.severity.text(),
                "body": { "stringValue": cut(&redactor.redact_field("body", &entry.body).text, TEXT_CHARS) },
                "attributes": attributes,
            })
        })
        .collect();
    json!({
        "resourceLogs": [{
            "resource": resource_json(resource),
            "scopeLogs": [{ "scope": scope_json(version), "logRecords": records }],
        }],
    })
}

fn data_point(point: &MetricPoint, redactor: &Redactor) -> Option<Json> {
    let mut object = Map::new();
    object.insert("attributes".to_owned(), Json::Array(attributes(&point.attributes, redactor)));
    object.insert("timeUnixNano".to_owned(), Json::String(nanos(point.at_ms)));
    match &point.value {
        Value::Int(number) => object.insert("asInt".to_owned(), Json::String(number.to_string())),
        Value::Double(number) => {
            object.insert("asDouble".to_owned(), Json::Number(Number::from_f64(*number)?))
        }
        Value::Bool(flag) => {
            object.insert("asInt".to_owned(), Json::String(i32::from(*flag).to_string()))
        }
        Value::Text(_) | Value::Id(_) => return None,
    };
    Some(Json::Object(object))
}

pub(crate) fn metrics_request(
    resource: &Resource,
    version: &str,
    points: &[MetricPoint],
    redactor: &Redactor,
) -> Json {
    let mut metrics: Vec<(String, String, String, Vec<Json>)> = Vec::new();
    for point in points {
        let Some(data) = data_point(point, redactor) else { continue };
        match metrics.iter_mut().find(|(name, ..)| *name == point.name) {
            Some((_, _, _, list)) => list.push(data),
            None => metrics.push((
                point.name.clone(),
                point.description.clone(),
                point.unit.clone(),
                vec![data],
            )),
        }
    }
    let rendered: Vec<Json> = metrics
        .into_iter()
        .map(|(name, description, unit_text, points)| {
            json!({
                "name": identifier(&name),
                "description": cut(&description, NAME_CHARS),
                "unit": unit(&unit_text),
                "gauge": { "dataPoints": points },
            })
        })
        .collect();
    json!({
        "resourceMetrics": [{
            "resource": resource_json(resource),
            "scopeMetrics": [{ "scope": scope_json(version), "metrics": rendered }],
        }],
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value as Json;
    use sysora_redact::Redactor;

    use super::{Resource, logs_request, metrics_request};
    use crate::model::{LogEntry, MetricPoint, Severity, Value};

    fn resource() -> Resource {
        Resource {
            attributes: vec![
                ("service.name".to_owned(), "sysora-hub".to_owned()),
                ("deployment.environment".to_owned(), "prod".to_owned()),
            ],
        }
    }

    fn entry(severity: Severity, body: &str) -> LogEntry {
        LogEntry {
            at_ms: 1_700_000_000_123,
            severity,
            event: "sysora.incident".to_owned(),
            body: body.to_owned(),
            attributes: vec![
                ("sysora.tenant".to_owned(), Value::Id("acme".to_owned())),
                ("sysora.incident.id".to_owned(), Value::Id("memory-1000".to_owned())),
                ("sysora.finding.rule".to_owned(), Value::Text("mem.pressure".to_owned())),
                ("sysora.members".to_owned(), Value::Int(3)),
                ("sysora.resolved".to_owned(), Value::Bool(false)),
                ("sysora.ratio".to_owned(), Value::Double(0.25)),
                ("sysora.bad".to_owned(), Value::Double(f64::NAN)),
            ],
        }
    }

    #[test]
    fn a_logs_request_uses_the_otlp_json_names_and_encodings() {
        let request = logs_request(
            &resource(),
            "0.1.0",
            &[entry(Severity::Warning, "memory pressure")],
            1_700_000_005_000,
            &Redactor::default(),
        );
        let logs = &request["resourceLogs"][0];
        let resource = logs["resource"]["attributes"].as_array().unwrap();
        assert_eq!(
            resource[0],
            serde_json::json!({"key": "service.name", "value": {"stringValue": "sysora-hub"}})
        );
        let scope = &logs["scopeLogs"][0];
        assert_eq!(scope["scope"], serde_json::json!({"name": "sysora", "version": "0.1.0"}));
        let record = &scope["logRecords"][0];
        assert_eq!(record["timeUnixNano"], "1700000000123000000");
        assert_eq!(record["observedTimeUnixNano"], "1700000005000000000");
        assert_eq!(record["severityNumber"], 13);
        assert_eq!(record["severityText"], "WARN");
        assert_eq!(record["body"], serde_json::json!({"stringValue": "memory pressure"}));
        let attributes = record["attributes"].as_array().unwrap();
        assert_eq!(
            attributes[0],
            serde_json::json!({"key": "event.name", "value": {"stringValue": "sysora.incident"}})
        );
        let by_key = |key: &str| {
            attributes.iter().find(|item| item["key"] == key).map(|item| item["value"].clone())
        };
        assert_eq!(by_key("sysora.tenant"), Some(serde_json::json!({"stringValue": "acme"})));
        assert_eq!(by_key("sysora.members"), Some(serde_json::json!({"intValue": "3"})));
        assert_eq!(by_key("sysora.resolved"), Some(serde_json::json!({"boolValue": false})));
        assert_eq!(by_key("sysora.ratio"), Some(serde_json::json!({"doubleValue": 0.25})));
        assert_eq!(by_key("sysora.bad"), None);
    }

    #[test]
    fn severities_map_to_the_otlp_numbers() {
        for (severity, number, text) in [
            (Severity::Info, 9, "INFO"),
            (Severity::Warning, 13, "WARN"),
            (Severity::Critical, 17, "ERROR"),
        ] {
            let request =
                logs_request(&resource(), "v", &[entry(severity, "x")], 0, &Redactor::default());
            let record = &request["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
            assert_eq!(
                (record["severityNumber"].as_u64(), record["severityText"].as_str()),
                (Some(number), Some(text))
            );
        }
        assert_eq!(Severity::parse("critical"), Severity::Critical);
        assert_eq!(Severity::parse("warning"), Severity::Warning);
        assert_eq!(Severity::parse("weird"), Severity::Info);
    }

    #[test]
    fn text_is_redacted_and_bounded_but_identifiers_are_only_sanitised() {
        let mut leaky =
            entry(Severity::Critical, "deploy password=hunter2 key AKIAIOSFODNN7EXAMPLE");
        leaky.attributes.push((
            "sysora.note".to_owned(),
            Value::Text("token=ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5".to_owned()),
        ));
        leaky.attributes.push(("sysora.long".to_owned(), Value::Text("x".repeat(10_000))));
        leaky.attributes.push(("sysora.id".to_owned(), Value::Id("inc a/b\"c".to_owned())));
        let text = logs_request(&resource(), "v", &[leaky], 0, &Redactor::default()).to_string();
        for secret in
            ["hunter2", "AKIAIOSFODNN7EXAMPLE", "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"]
        {
            assert!(!text.contains(secret), "{secret}");
        }
        assert!(!text.contains(&"x".repeat(2049)));
        assert!(text.contains("inc_a/b_c"));
    }

    #[test]
    fn metrics_group_points_by_name_into_gauges() {
        let point = |name: &str, at_ms: u64, value: Value, host: &str| MetricPoint {
            name: name.to_owned(),
            description: "Open incidents".to_owned(),
            unit: "{incident}".to_owned(),
            at_ms,
            value,
            attributes: vec![("sysora.host.id".to_owned(), Value::Id(host.to_owned()))],
        };
        let request = metrics_request(
            &resource(),
            "0.1.0",
            &[
                point("sysora.agent.incidents.open", 1_700_000_000_000, Value::Int(2), "h1"),
                point("sysora.agent.incidents.open", 1_700_000_001_000, Value::Int(0), "h2"),
                point("sysora.agent.load", 1_700_000_001_000, Value::Double(1.5), "h1"),
                point("sysora.agent.up", 1_700_000_001_000, Value::Bool(true), "h1"),
                point(
                    "sysora.agent.skipped",
                    1_700_000_001_000,
                    Value::Text("no".to_owned()),
                    "h1",
                ),
                point("sysora.agent.nan", 1_700_000_001_000, Value::Double(f64::INFINITY), "h1"),
            ],
            &Redactor::default(),
        );
        let metrics =
            request["resourceMetrics"][0]["scopeMetrics"][0]["metrics"].as_array().unwrap();
        let names: Vec<&str> =
            metrics.iter().map(|metric| metric["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["sysora.agent.incidents.open", "sysora.agent.load", "sysora.agent.up"]);
        let open = &metrics[0];
        assert_eq!(open["unit"], "{incident}");
        let points = open["gauge"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0]["asInt"], "2");
        assert_eq!(points[0]["timeUnixNano"], "1700000000000000000");
        assert_eq!(points[0]["attributes"][0]["key"], "sysora.host.id");
        assert_eq!(metrics[1]["gauge"]["dataPoints"][0]["asDouble"], 1.5);
        assert_eq!(metrics[2]["gauge"]["dataPoints"][0]["asInt"], "1");
        assert_eq!(request["resourceMetrics"][0]["scopeMetrics"][0]["scope"]["name"], "sysora");
        let none: Json = metrics_request(&resource(), "v", &[], &Redactor::default());
        assert_eq!(none["resourceMetrics"][0]["scopeMetrics"][0]["metrics"], serde_json::json!([]));
    }
}
