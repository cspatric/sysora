pub(crate) use imp::{Alerts, check};

#[cfg(feature = "notify")]
mod imp {
    use serde_json::{Value, json};
    use sysora_notify::{Event, Level, Notifier, NotifyError, NotifySettings, Resolver};

    use crate::config::HubSettings;
    use crate::error::HubError;
    use crate::store::{IncidentView, Incoming, Store, TenantId, Verdict};

    const SUMMARY_MEMBERS: usize = 3;

    pub(crate) struct Alerts {
        notifier: Option<Notifier>,
    }

    fn config(error: &NotifyError) -> HubError {
        HubError::Config(format!("[notify] {error}"))
    }

    pub(crate) fn check(table: Option<&toml::Table>) -> Result<(), HubError> {
        match table {
            None => Ok(()),
            Some(table) => NotifySettings::from_table(table).map(drop).map_err(|e| config(&e)),
        }
    }

    fn level(incident: &Value, name: &str) -> Option<Level> {
        incident.get(name).and_then(Value::as_str).and_then(Level::parse)
    }

    fn summary(incident: &Value, domain: &str) -> String {
        let members =
            incident.get("members").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let texts = |active_only: bool| -> Vec<&str> {
            members
                .iter()
                .filter(|member| {
                    !active_only || member.get("cleared_at").is_none_or(Value::is_null)
                })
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

    pub(super) fn event_of(
        tenant: &str,
        host_id: &str,
        host_name: &str,
        view: &IncidentView,
        payload: &[u8],
    ) -> Event {
        let parsed: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
        let incident = parsed.get("incident").unwrap_or(&Value::Null);
        let severity = [level(incident, "severity"), level(incident, "peak_severity")]
            .into_iter()
            .flatten()
            .max()
            .or_else(|| Level::parse(&view.severity))
            .unwrap_or(Level::Info);
        Event {
            tenant: tenant.to_owned(),
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            incident_id: view.id.clone(),
            domain: view.domain.clone(),
            level: severity,
            resolved: view.resolved_ms.is_some(),
            opened_ms: view.opened_ms,
            updated_ms: view.updated_ms,
            resolved_ms: view.resolved_ms,
            summary: summary(incident, &view.domain),
        }
    }

    impl Alerts {
        pub(crate) fn start(settings: &HubSettings) -> Result<Self, HubError> {
            let Some(table) = &settings.notify else {
                return Ok(Self { notifier: None });
            };
            let parsed = NotifySettings::from_table(table).map_err(|e| config(&e))?;
            let notifier =
                Notifier::start(&parsed, Resolver::from_process()).map_err(|e| config(&e))?;
            Ok(Self { notifier: Some(notifier) })
        }

        pub(crate) fn observe(
            &self,
            store: &Store,
            tenant: &TenantId,
            host_id: &str,
            records: &[Incoming],
            verdicts: &[Verdict],
        ) {
            let Some(notifier) = &self.notifier else { return };
            let mut name: Option<String> = None;
            for (record, verdict) in records.iter().zip(verdicts) {
                let (Some(view), Verdict::Accepted) = (&record.incident, verdict) else {
                    continue;
                };
                let host_name = name.get_or_insert_with(|| {
                    store
                        .host_name(tenant, host_id)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| host_id.to_owned())
                });
                notifier.offer(&event_of(
                    tenant.as_str(),
                    host_id,
                    host_name,
                    view,
                    &record.payload,
                ));
            }
        }

        fn notifier(&self) -> Result<&Notifier, HubError> {
            self.notifier.as_ref().ok_or_else(|| {
                HubError::Missing("no notification channels are configured".to_owned())
            })
        }

        pub(crate) fn test(&self, channel: &str, dry_run: bool) -> Result<Value, HubError> {
            match self.notifier()?.test(channel, dry_run) {
                Ok(report) => Ok(serde_json::to_value(report).unwrap_or(Value::Null)),
                Err(error @ NotifyError::UnknownChannel(_)) => {
                    Err(HubError::Missing(error.to_string()))
                }
                Err(error) => Err(config(&error)),
            }
        }

        pub(crate) fn status(&self) -> Result<Value, HubError> {
            Ok(json!({"channels": self.notifier()?.stats()}))
        }
    }

    #[cfg(test)]
    mod tests {
        use serde_json::json;
        use sysora_notify::Level;

        use super::event_of;
        use crate::store::IncidentView;

        fn view(severity: &str, resolved_ms: Option<u64>) -> IncidentView {
            IncidentView {
                id: "memory-1000".to_owned(),
                domain: "memory".to_owned(),
                severity: severity.to_owned(),
                opened_ms: 1_000,
                updated_ms: 2_000,
                resolved_ms,
            }
        }

        fn payload(severity: &str, peak: &str, members: &serde_json::Value) -> Vec<u8> {
            serde_json::to_vec(&json!({
                "change": "updated",
                "incident": {"id": "memory-1000", "severity": severity, "peak_severity": peak, "members": members},
            }))
            .unwrap()
        }

        #[test]
        fn an_event_carries_the_active_summaries_and_the_peak_severity() {
            let members = json!([
                {"summary": "memory pressure", "cleared_at": null},
                {"summary": "swap is growing", "cleared_at": null},
                {"summary": "old finding", "cleared_at": 1500},
            ]);
            let event = event_of(
                "acme",
                "h_1",
                "web-1",
                &view("warning", None),
                &payload("warning", "critical", &members),
            );
            assert_eq!(event.summary, "memory pressure; swap is growing");
            assert_eq!(event.level, Level::Critical);
            assert!(!event.resolved);
            assert_eq!((event.tenant.as_str(), event.host_name.as_str()), ("acme", "web-1"));
            assert_eq!(
                (event.opened_ms, event.updated_ms, event.resolved_ms),
                (1_000, 2_000, None)
            );
        }

        #[test]
        fn a_resolved_incident_falls_back_to_all_members_and_marks_the_resolution() {
            let members = json!([{"summary": "memory pressure", "cleared_at": 1900}]);
            let event = event_of(
                "acme",
                "h_1",
                "web-1",
                &view("info", Some(1_900)),
                &payload("info", "warning", &members),
            );
            assert_eq!(event.summary, "memory pressure");
            assert!(event.resolved);
            assert_eq!(event.resolved_ms, Some(1_900));
            assert_eq!(event.level, Level::Warning);
        }

        #[test]
        fn a_payload_without_members_or_severity_still_yields_a_usable_event() {
            let event = event_of("acme", "h_1", "web-1", &view("critical", None), b"not json");
            assert_eq!(event.summary, "memory incident");
            assert_eq!(event.level, Level::Critical);
            let unknown = event_of("acme", "h_1", "web-1", &view("strange", None), b"{}");
            assert_eq!(unknown.level, Level::Info);
        }

        #[test]
        fn at_most_three_summaries_are_joined() {
            let members = json!([
                {"summary": "a", "cleared_at": null}, {"summary": "b", "cleared_at": null},
                {"summary": "c", "cleared_at": null}, {"summary": "d", "cleared_at": null},
            ]);
            let event = event_of(
                "acme",
                "h_1",
                "web-1",
                &view("warning", None),
                &payload("warning", "warning", &members),
            );
            assert_eq!(event.summary, "a; b; c");
        }
    }
}

#[cfg(not(feature = "notify"))]
mod imp {
    use serde_json::Value;

    use crate::config::HubSettings;
    use crate::error::HubError;
    use crate::store::{Incoming, Store, TenantId, Verdict};

    pub(crate) struct Alerts;

    pub(crate) fn check(table: Option<&toml::Table>) -> Result<(), HubError> {
        match table {
            None => Ok(()),
            Some(_) => Err(HubError::Config(
                "[notify] is set but this Hub was built without notifications: rebuild with the `notify` feature or remove the table".to_owned(),
            )),
        }
    }

    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    impl Alerts {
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

        pub(crate) fn test(&self, _channel: &str, _dry_run: bool) -> Result<Value, HubError> {
            Err(unavailable())
        }

        pub(crate) fn status(&self) -> Result<Value, HubError> {
            Err(unavailable())
        }
    }

    fn unavailable() -> HubError {
        HubError::Missing("this Hub was built without notifications".to_owned())
    }
}
