pub(crate) use imp::{Export, check};

#[cfg(feature = "otel")]
mod imp {
    use serde_json::{Value as Json, json};
    use sysora_otel::{
        Exporter, LogEntry, MetricPoint, OtelError, OtelSettings, Resolver, Severity, Value,
    };

    use crate::config::HubSettings;
    use crate::error::HubError;
    use crate::facts::{incident_change, incident_facts, worst};
    use crate::store::{
        IncidentView, Incoming, KIND_FINDING, KIND_INCIDENT, KIND_STATUS, Store, TenantId, Verdict,
    };

    pub(crate) struct Export {
        exporter: Option<Exporter>,
    }

    struct Origin<'a> {
        tenant: &'a str,
        host_id: &'a str,
        host_name: &'a str,
    }

    impl Origin<'_> {
        fn attributes(&self) -> Vec<(String, Value)> {
            vec![
                ("sysora.tenant".to_owned(), Value::Id(self.tenant.to_owned())),
                ("sysora.host.id".to_owned(), Value::Id(self.host_id.to_owned())),
                ("host.name".to_owned(), Value::Text(self.host_name.to_owned())),
            ]
        }
    }

    fn config(error: &OtelError) -> HubError {
        HubError::Config(format!("[otel] {error}"))
    }

    pub(crate) fn check(table: Option<&toml::Table>) -> Result<(), HubError> {
        match table {
            None => Ok(()),
            Some(table) => OtelSettings::from_table(table).map(drop).map_err(|e| config(&e)),
        }
    }

    fn finding_entry(origin: &Origin<'_>, record: &Incoming) -> Option<LogEntry> {
        let value: Json = serde_json::from_slice(&record.payload).ok()?;
        let text = |name: &str| value.get(name).and_then(Json::as_str).map(str::to_owned);
        let mut attributes = origin.attributes();
        for (key, name) in [
            ("sysora.finding.observer", "observer"),
            ("sysora.finding.rule", "rule"),
            ("sysora.finding.domain", "domain"),
            ("sysora.finding.phase", "phase"),
        ] {
            if let Some(found) = text(name) {
                attributes.push((key.to_owned(), Value::Id(found)));
            }
        }
        let summary = text("summary").filter(|summary| !summary.is_empty());
        let body = summary.unwrap_or_else(|| {
            format!("{} {}", text("rule").unwrap_or_default(), text("phase").unwrap_or_default())
                .trim()
                .to_owned()
        });
        Some(LogEntry {
            at_ms: record.at_ms,
            severity: Severity::parse(&text("severity")?),
            event: "sysora.finding".to_owned(),
            body,
            attributes,
        })
    }

    fn incident_entry(origin: &Origin<'_>, view: &IncidentView, record: &Incoming) -> LogEntry {
        let facts = incident_facts(&record.payload, &view.domain, &view.severity);
        let (severity, peak) = (facts.severity, facts.peak);
        let signed = |millis: u64| Value::Int(i64::try_from(millis).unwrap_or(i64::MAX));
        let mut attributes = origin.attributes();
        attributes.extend([
            ("sysora.incident.id".to_owned(), Value::Id(view.id.clone())),
            ("sysora.incident.domain".to_owned(), Value::Id(view.domain.clone())),
            ("sysora.incident.severity".to_owned(), Value::Id(severity.to_owned())),
            ("sysora.incident.peak_severity".to_owned(), Value::Id(peak.to_owned())),
            ("sysora.incident.change".to_owned(), Value::Id(incident_change(&record.payload))),
            ("sysora.incident.opened_at_ms".to_owned(), signed(view.opened_ms)),
            ("sysora.incident.updated_at_ms".to_owned(), signed(view.updated_ms)),
        ]);
        if let Some(resolved) = view.resolved_ms {
            attributes.push(("sysora.incident.resolved_at_ms".to_owned(), signed(resolved)));
        }
        LogEntry {
            at_ms: view.updated_ms,
            severity: Severity::parse(worst(severity, peak)),
            event: "sysora.incident".to_owned(),
            body: facts.summary,
            attributes,
        }
    }

    fn status_points(origin: &Origin<'_>, record: &Incoming) -> Vec<MetricPoint> {
        let Ok(summary) = serde_json::from_str::<Json>(&record.status_summary) else {
            return Vec::new();
        };
        let point = |name: &str, description: &str, unit: &str, value: Value| MetricPoint {
            name: name.to_owned(),
            description: description.to_owned(),
            unit: unit.to_owned(),
            at_ms: record.at_ms,
            value,
            attributes: origin.attributes(),
        };
        let mut points = Vec::new();
        if let Some(running) = summary.get("running").and_then(Json::as_bool) {
            points.push(point(
                "sysora.agent.up",
                "Whether the agent reports that it is running",
                "1",
                Value::Bool(running),
            ));
        }
        if let Some(ticks) = summary.get("ticks").and_then(Json::as_i64) {
            points.push(point(
                "sysora.agent.ticks",
                "Ticks the agent ran since it started",
                "{tick}",
                Value::Int(ticks),
            ));
        }
        if let Some(open) = summary.get("open_incidents").and_then(Json::as_i64) {
            points.push(point(
                "sysora.agent.incidents.open",
                "Incidents open on the host",
                "{incident}",
                Value::Int(open),
            ));
        }
        if let Some(level) = summary.get("level").and_then(Json::as_str) {
            let mut governor = point(
                "sysora.agent.governor",
                "The governor level of the agent, as the level attribute",
                "1",
                Value::Int(1),
            );
            governor
                .attributes
                .push(("sysora.governor.level".to_owned(), Value::Id(level.to_owned())));
            points.push(governor);
        }
        points
    }

    impl Export {
        pub(crate) fn start(settings: &HubSettings) -> Result<Self, HubError> {
            let Some(table) = &settings.otel else {
                return Ok(Self { exporter: None });
            };
            let parsed = OtelSettings::from_table(table).map_err(|e| config(&e))?;
            let exporter =
                Exporter::start(&parsed, Resolver::from_process()).map_err(|e| config(&e))?;
            Ok(Self { exporter: Some(exporter) })
        }

        pub(crate) fn observe(
            &self,
            store: &Store,
            tenant: &TenantId,
            host_id: &str,
            records: &[Incoming],
            verdicts: &[Verdict],
        ) {
            let Some(exporter) = &self.exporter else { return };
            let mut name: Option<String> = None;
            for (record, verdict) in records.iter().zip(verdicts) {
                if !matches!(verdict, Verdict::Accepted) {
                    continue;
                }
                let wanted = match record.kind {
                    KIND_FINDING => exporter.wants_findings(),
                    KIND_INCIDENT => exporter.wants_incidents(),
                    KIND_STATUS => exporter.wants_metrics(),
                    _ => false,
                };
                if !wanted {
                    continue;
                }
                let host_name = name.get_or_insert_with(|| {
                    store
                        .host_name(tenant, host_id)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| host_id.to_owned())
                });
                let origin = Origin { tenant: tenant.as_str(), host_id, host_name };
                match (record.kind, &record.incident) {
                    (KIND_FINDING, _) => {
                        if let Some(entry) = finding_entry(&origin, record) {
                            exporter.log(entry);
                        }
                    }
                    (KIND_INCIDENT, Some(view)) => {
                        exporter.log(incident_entry(&origin, view, record));
                    }
                    (KIND_STATUS, _) => {
                        for point in status_points(&origin, record) {
                            exporter.metric(point);
                        }
                    }
                    _ => {}
                }
            }
        }

        fn exporter(&self) -> Result<&Exporter, HubError> {
            self.exporter.as_ref().ok_or_else(|| {
                HubError::Missing("OpenTelemetry export is not configured".to_owned())
            })
        }

        pub(crate) fn test(&self, dry_run: bool) -> Result<Json, HubError> {
            Ok(serde_json::to_value(self.exporter()?.test(dry_run)).unwrap_or(Json::Null))
        }

        pub(crate) fn status(&self) -> Result<Json, HubError> {
            Ok(json!({"export": self.exporter()?.stats()}))
        }
    }

    #[cfg(test)]
    mod tests {
        use serde_json::json;
        use sysora_otel::Value;

        use super::{Origin, finding_entry, incident_entry, status_points};
        use crate::store::{IncidentView, Incoming, KIND_FINDING, KIND_INCIDENT, KIND_STATUS};

        fn origin() -> Origin<'static> {
            Origin { tenant: "acme", host_id: "h1", host_name: "node-1" }
        }

        fn incoming(kind: u32, payload: &serde_json::Value, summary: &str) -> Incoming {
            Incoming {
                kind,
                boot_id: "boot-1".to_owned(),
                seq: 1,
                at_ms: 7_000,
                id: String::new(),
                content_type: "application/json".to_owned(),
                payload: serde_json::to_vec(payload).unwrap_or_default(),
                incident: None,
                status_summary: summary.to_owned(),
            }
        }

        fn finding(summary: &str) -> serde_json::Value {
            json!({
                "observer": "threshold", "rule": "memory.high_usage", "domain": "memory",
                "severity": "critical", "phase": "raised", "summary": summary,
            })
        }

        fn attribute<'a>(attributes: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
            attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value)
        }

        #[test]
        fn a_finding_keeps_its_summary_and_falls_back_to_the_rule_when_it_was_stripped() {
            let kept =
                finding_entry(&origin(), &incoming(KIND_FINDING, &finding("memory is high"), ""))
                    .unwrap();
            assert_eq!(kept.body, "memory is high");
            assert_eq!(kept.event, "sysora.finding");
            let stripped =
                finding_entry(&origin(), &incoming(KIND_FINDING, &finding(""), "")).unwrap();
            assert_eq!(stripped.body, "memory.high_usage raised");
            assert_eq!(
                attribute(&stripped.attributes, "sysora.finding.domain"),
                Some(&Value::Id("memory".to_owned()))
            );
        }

        #[test]
        fn a_payload_that_is_not_a_finding_is_skipped() {
            let broken = Incoming {
                payload: b"not json".to_vec(),
                ..incoming(KIND_FINDING, &json!({}), "")
            };
            assert!(finding_entry(&origin(), &broken).is_none());
            assert!(
                finding_entry(&origin(), &incoming(KIND_FINDING, &json!({"rule": "x"}), ""))
                    .is_none()
            );
        }

        #[test]
        fn an_incident_carries_its_times_and_the_worst_of_severity_and_peak() {
            let payload = json!({
                "change": "updated",
                "incident": {"severity": "info", "peak_severity": "critical", "members": []},
            });
            let view = IncidentView {
                id: "memory-1".to_owned(),
                domain: "memory".to_owned(),
                severity: "info".to_owned(),
                opened_ms: 1_000,
                updated_ms: 2_000,
                resolved_ms: None,
            };
            let entry = incident_entry(&origin(), &view, &incoming(KIND_INCIDENT, &payload, ""));
            assert_eq!(entry.body, "memory incident");
            assert_eq!(entry.at_ms, 2_000);
            assert_eq!(
                attribute(&entry.attributes, "sysora.incident.peak_severity"),
                Some(&Value::Id("critical".to_owned()))
            );
            assert_eq!(attribute(&entry.attributes, "sysora.incident.resolved_at_ms"), None);
            assert_eq!(
                attribute(&entry.attributes, "sysora.incident.updated_at_ms"),
                Some(&Value::Int(2_000))
            );
        }

        #[test]
        fn a_status_summary_becomes_one_point_per_known_field_and_nothing_else() {
            let all = incoming(
                KIND_STATUS,
                &json!({}),
                r#"{"running":true,"ticks":4,"open_incidents":2,"level":"normal","version":"x"}"#,
            );
            let names: Vec<String> =
                status_points(&origin(), &all).into_iter().map(|point| point.name).collect();
            assert_eq!(
                names,
                [
                    "sysora.agent.up",
                    "sysora.agent.ticks",
                    "sysora.agent.incidents.open",
                    "sysora.agent.governor"
                ]
            );
            let partial = incoming(KIND_STATUS, &json!({}), r#"{"ticks":"many"}"#);
            assert_eq!(status_points(&origin(), &partial), Vec::new());
            assert_eq!(
                status_points(&origin(), &incoming(KIND_STATUS, &json!({}), "")),
                Vec::new()
            );
        }
    }
}

#[cfg(not(feature = "otel"))]
mod imp {
    use serde_json::Value;

    use crate::config::HubSettings;
    use crate::error::HubError;
    use crate::store::{Incoming, Store, TenantId, Verdict};

    pub(crate) struct Export;

    pub(crate) fn check(table: Option<&toml::Table>) -> Result<(), HubError> {
        match table {
            None => Ok(()),
            Some(_) => Err(HubError::Config(
                "[otel] is set but this Hub was built without OpenTelemetry export: rebuild with the `otel` feature or remove the table".to_owned(),
            )),
        }
    }

    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    impl Export {
        pub(crate) fn start(_settings: &HubSettings) -> Result<Self, HubError> {
            Ok(Self)
        }

        pub(crate) fn observe(
            &self,
            _store: &Store,
            _tenant: &TenantId,
            _host_id: &str,
            _records: &[Incoming],
            _verdicts: &[Verdict],
        ) {
        }

        pub(crate) fn test(&self, _dry_run: bool) -> Result<Value, HubError> {
            Err(unavailable())
        }

        pub(crate) fn status(&self) -> Result<Value, HubError> {
            Err(unavailable())
        }
    }

    fn unavailable() -> HubError {
        HubError::Missing("this Hub was built without OpenTelemetry export".to_owned())
    }
}
