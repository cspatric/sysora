use serde_json::Value;

const SUMMARY_MEMBERS: usize = 3;
const NAMES: [&str; 3] = ["info", "warning", "critical"];

pub(crate) struct IncidentFacts {
    pub severity: &'static str,
    pub peak: &'static str,
    pub summary: String,
}

fn severity_of(incident: &Value, name: &str) -> &'static str {
    let given = incident.get(name).and_then(Value::as_str).unwrap_or_default();
    NAMES.into_iter().find(|known| *known == given).unwrap_or("info")
}

fn rank(name: &str) -> usize {
    NAMES.iter().position(|known| *known == name).unwrap_or(0)
}

pub(crate) fn worst(first: &'static str, second: &'static str) -> &'static str {
    if rank(second) > rank(first) { second } else { first }
}

fn summary(incident: &Value, domain: &str) -> String {
    let members = incident.get("members").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let texts = |active_only: bool| -> Vec<&str> {
        members
            .iter()
            .filter(|member| !active_only || member.get("cleared_at").is_none_or(Value::is_null))
            .filter_map(|member| member.get("summary").and_then(Value::as_str))
            .take(SUMMARY_MEMBERS)
            .collect()
    };
    let mut chosen = texts(true);
    if chosen.is_empty() {
        chosen = texts(false);
    }
    if chosen.is_empty() { format!("{domain} incident") } else { chosen.join("; ") }
}

pub(crate) fn incident_facts(payload: &[u8], domain: &str, fallback: &str) -> IncidentFacts {
    let parsed: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
    let incident = parsed.get("incident").unwrap_or(&Value::Null);
    let fallback = NAMES.into_iter().find(|known| *known == fallback).unwrap_or("info");
    let has = |name: &str| incident.get(name).is_some_and(Value::is_string);
    let severity = if has("severity") { severity_of(incident, "severity") } else { fallback };
    let peak = if has("peak_severity") { severity_of(incident, "peak_severity") } else { severity };
    IncidentFacts { severity, peak, summary: summary(incident, domain) }
}

#[cfg(feature = "otel")]
pub(crate) fn incident_change(payload: &[u8]) -> String {
    serde_json::from_slice::<Value>(payload)
        .ok()
        .and_then(|parsed| parsed.get("change").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{incident_facts, worst};

    fn payload(severity: &str, peak: &str, members: &serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "change": "updated",
            "incident": {"severity": severity, "peak_severity": peak, "members": members},
        }))
        .unwrap()
    }

    #[test]
    fn the_summary_joins_at_most_three_active_members_and_falls_back_to_all() {
        let members = json!([
            {"summary": "a", "cleared_at": null}, {"summary": "b", "cleared_at": null},
            {"summary": "c", "cleared_at": null}, {"summary": "d", "cleared_at": null},
            {"summary": "old", "cleared_at": 5},
        ]);
        assert_eq!(
            incident_facts(&payload("warning", "warning", &members), "cpu", "info").summary,
            "a; b; c"
        );
        let cleared = json!([{"summary": "old", "cleared_at": 5}]);
        assert_eq!(
            incident_facts(&payload("info", "warning", &cleared), "cpu", "info").summary,
            "old"
        );
        let none = incident_facts(b"not json", "memory", "critical");
        assert_eq!(
            (none.summary.as_str(), none.severity, none.peak),
            ("memory incident", "critical", "critical")
        );
    }

    #[test]
    fn severities_are_limited_to_the_known_names_and_the_worst_wins() {
        let facts = incident_facts(&payload("warning", "critical", &json!([])), "cpu", "info");
        assert_eq!((facts.severity, facts.peak), ("warning", "critical"));
        #[cfg(feature = "otel")]
        {
            let given = payload("warning", "critical", &json!([]));
            assert_eq!(super::incident_change(&given), "updated");
            assert_eq!(super::incident_change(b"not json"), "");
        }
        let odd = incident_facts(&payload("strange", "also strange", &json!([])), "cpu", "info");
        assert_eq!((odd.severity, odd.peak), ("info", "info"));
        assert_eq!(worst("info", "warning"), "warning");
        assert_eq!(worst("critical", "warning"), "critical");
        assert_eq!(worst("warning", "warning"), "warning");
    }
}
