use rusqlite::{Row, params};
use serde_json::{Value, json};

use crate::cursor::Cursor;
use crate::error::HubError;
use crate::store::{Store, TenantId, signed, unsigned};

const HOSTS_SQL: &str = "SELECT h.host_id, h.name, h.last_seen_ms, h.agent_version, h.boot_id, h.resource, h.spool, h.skew_ms, h.status_summary, \
     (SELECT COUNT(*) FROM incidents i WHERE i.tenant = h.tenant AND i.host_id = h.host_id AND i.resolved_ms IS NULL), \
     (SELECT COUNT(*) FROM credentials c WHERE c.tenant = h.tenant AND c.host_id = h.host_id AND c.state = 'active'), \
     (SELECT COUNT(*) FROM credentials c WHERE c.tenant = h.tenant AND c.host_id = h.host_id AND c.state = 'revoked'), \
     h.status_ms \
     FROM hosts h WHERE h.tenant = ?1 AND (?2 IS NULL OR h.host_id = ?2) AND (?3 IS NULL OR h.host_id > ?3) \
     ORDER BY h.host_id LIMIT ?4";

const LIST_SQL: &str = "SELECT i.host_id, i.id, i.boot_id, i.domain, i.severity, i.opened_ms, i.updated_ms, i.resolved_ms, h.boot_id, i.body, i.received_ms \
     FROM incidents i LEFT JOIN hosts h ON h.tenant = i.tenant AND h.host_id = i.host_id \
     WHERE i.tenant = ?1 AND (?2 = 0 OR i.resolved_ms IS NULL) AND (?3 IS NULL OR i.host_id = ?3) AND (?4 IS NULL OR i.id = ?4) \
     AND (?5 IS NULL OR (i.updated_ms, i.host_id, i.id) < (?5, ?6, ?7)) \
     ORDER BY i.updated_ms DESC, i.host_id DESC, i.id DESC LIMIT ?8";

const FEED_SQL: &str = "SELECT i.host_id, i.id, i.boot_id, i.domain, i.severity, i.opened_ms, i.updated_ms, i.resolved_ms, h.boot_id, i.body, i.received_ms \
     FROM incidents i LEFT JOIN hosts h ON h.tenant = i.tenant AND h.host_id = i.host_id \
     WHERE i.tenant = ?1 AND ?2 = 0 AND (?3 IS NULL OR i.host_id = ?3) AND (?4 IS NULL OR i.id = ?4) \
     AND (i.received_ms, i.host_id, i.id) > (?5, ?6, ?7) \
     ORDER BY i.received_ms ASC, i.host_id ASC, i.id ASC LIMIT ?8";

const HEAD_SQL: &str = "SELECT received_ms, host_id, id FROM incidents \
     WHERE tenant = ?1 AND (?2 IS NULL OR host_id = ?2) \
     ORDER BY received_ms DESC, host_id DESC, id DESC LIMIT 1";

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HostFilter<'a> {
    pub(crate) host: Option<&'a str>,
    pub(crate) after: Option<&'a str>,
    pub(crate) limit: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct IncidentFilter<'a> {
    pub(crate) open_only: bool,
    pub(crate) host: Option<&'a str>,
    pub(crate) id: Option<&'a str>,
    pub(crate) limit: u32,
    pub(crate) before: Option<&'a Cursor>,
    pub(crate) since: Option<&'a Cursor>,
}

fn host_row(row: &Row<'_>, now_ms: u64) -> rusqlite::Result<Value> {
    let last_seen: i64 = row.get(2)?;
    let active: i64 = row.get(10)?;
    let revoked: i64 = row.get(11)?;
    let resource: String = row.get(5)?;
    let spool: String = row.get(6)?;
    let status_summary: String = row.get(8)?;
    let status_ms: i64 = row.get(12)?;
    Ok(json!({
        "host_id": row.get::<_, String>(0)?,
        "name": row.get::<_, String>(1)?,
        "last_seen_ms": last_seen,
        "seconds_since_seen": if last_seen == 0 { Value::Null } else { json!(now_ms.saturating_sub(unsigned(last_seen)) / 1000) },
        "agent_version": row.get::<_, String>(3)?,
        "boot_id": row.get::<_, String>(4)?,
        "resource": serde_json::from_str::<Value>(&resource).unwrap_or(Value::Null),
        "spool": serde_json::from_str::<Value>(&spool).unwrap_or(Value::Null),
        "clock_skew_ms": row.get::<_, i64>(7)?,
        "status": serde_json::from_str::<Value>(&status_summary).unwrap_or(Value::Null),
        "status_at_ms": if status_ms == 0 { Value::Null } else { json!(status_ms) },
        "open_incidents": row.get::<_, i64>(9)?,
        "credential": if revoked > 0 && active == 0 { "revoked" } else if active > 0 { "active" } else { "none" },
    }))
}

fn incident_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let resolved: Option<i64> = row.get(7)?;
    let incident_boot: String = row.get(2)?;
    let current_boot: Option<String> = row.get(8)?;
    let state = if resolved.is_some() {
        "resolved"
    } else if current_boot.is_some_and(|boot| boot != incident_boot) {
        "unresolved_at_restart"
    } else {
        "open"
    };
    let body: Vec<u8> = row.get(9)?;
    Ok(json!({
        "host_id": row.get::<_, String>(0)?,
        "id": row.get::<_, String>(1)?,
        "domain": row.get::<_, String>(3)?,
        "severity": row.get::<_, String>(4)?,
        "opened_ms": row.get::<_, i64>(5)?,
        "updated_ms": row.get::<_, i64>(6)?,
        "resolved_ms": resolved,
        "received_ms": row.get::<_, i64>(10)?,
        "state": state,
        "detail": serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
    }))
}

impl Store {
    pub(crate) fn hosts_filtered(
        &self,
        tenant: &TenantId,
        now_ms: u64,
        filter: HostFilter<'_>,
    ) -> Result<Vec<Value>, HubError> {
        let connection = self.lock();
        let mut statement = connection.prepare(HOSTS_SQL)?;
        let rows = statement.query_map(
            params![
                tenant.as_str(),
                filter.host,
                filter.after,
                filter.limit.map_or(-1_i64, i64::from)
            ],
            |row| host_row(row, now_ms),
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn incidents_filtered(
        &self,
        tenant: &TenantId,
        filter: &IncidentFilter<'_>,
    ) -> Result<Vec<Value>, HubError> {
        let connection = self.lock();
        let sql = if filter.since.is_some() { FEED_SQL } else { LIST_SQL };
        let mut statement = connection.prepare(sql)?;
        let cursor = filter.since.or(filter.before);
        let rows = statement.query_map(
            params![
                tenant.as_str(),
                i64::from(filter.open_only),
                filter.host,
                filter.id,
                cursor.map(|cursor| signed(cursor.ms)),
                cursor.map(|cursor| cursor.host.as_str()),
                cursor.map(|cursor| cursor.id.as_str()),
                i64::from(filter.limit)
            ],
            incident_row,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn incident_head(
        &self,
        tenant: &TenantId,
        host: Option<&str>,
    ) -> Result<Cursor, HubError> {
        let connection = self.lock();
        let mut statement = connection.prepare(HEAD_SQL)?;
        let mut rows = statement.query(params![tenant.as_str(), host])?;
        match rows.next()? {
            Some(row) => {
                Ok(Cursor { ms: unsigned(row.get(0)?), host: row.get(1)?, id: row.get(2)? })
            }
            None => Ok(Cursor::start()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{HostFilter, IncidentFilter};
    use crate::cursor::Cursor;
    use crate::store::{IncidentView, Incoming, KIND_INCIDENT, Store, TenantId, Verdict};

    fn tenant(name: &str) -> TenantId {
        TenantId::new(name).unwrap()
    }

    fn store_with_hosts(tenant_name: &str, hosts: &[&str]) -> Store {
        let store = Store::in_memory().unwrap();
        let tenant = tenant(tenant_name);
        store.ensure_tenant(&tenant, 1).unwrap();
        for host in hosts {
            store.add_host(&tenant, host, &format!("name-{host}"), 1).unwrap();
        }
        store
    }

    fn incident(id: &str, updated_ms: u64, resolved: bool, seq: u64) -> Incoming {
        let view = IncidentView {
            id: id.to_owned(),
            domain: "memory".to_owned(),
            severity: "warning".to_owned(),
            opened_ms: 1,
            updated_ms,
            resolved_ms: resolved.then_some(updated_ms),
        };
        Incoming {
            kind: KIND_INCIDENT,
            boot_id: "boot".to_owned(),
            seq,
            at_ms: updated_ms,
            id: id.to_owned(),
            content_type: "application/json".to_owned(),
            payload: format!("{{\"incident\":{{\"id\":\"{id}\"}}}}").into_bytes(),
            incident: Some(view),
            status_summary: String::new(),
        }
    }

    fn put(store: &Store, tenant_name: &str, host: &str, received_ms: u64, record: Incoming) {
        let verdicts =
            store.ingest(&tenant(tenant_name), host, received_ms, &[record], u64::MAX).unwrap();
        assert_eq!(verdicts, vec![Verdict::Accepted]);
    }

    fn keys(rows: &[Value]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                format!("{}/{}", row["host_id"].as_str().unwrap(), row["id"].as_str().unwrap())
            })
            .collect()
    }

    fn cursor_of(row: &Value, field: &str) -> Cursor {
        Cursor {
            ms: row[field].as_u64().unwrap(),
            host: row["host_id"].as_str().unwrap().to_owned(),
            id: row["id"].as_str().unwrap().to_owned(),
        }
    }

    #[test]
    fn hosts_come_in_id_order_and_a_cursor_resumes_after_the_last_one() {
        let store = store_with_hosts("acme", &["h-c", "h-a", "h-e", "h-b", "h-d"]);
        let acme = tenant("acme");
        let all = store.hosts_filtered(&acme, 5, HostFilter::default()).unwrap();
        let ids = |rows: &[Value]| -> Vec<String> {
            rows.iter().map(|row| row["host_id"].as_str().unwrap().to_owned()).collect()
        };
        assert_eq!(ids(&all), ["h-a", "h-b", "h-c", "h-d", "h-e"]);
        let first = store
            .hosts_filtered(&acme, 5, HostFilter { limit: Some(2), ..HostFilter::default() })
            .unwrap();
        assert_eq!(ids(&first), ["h-a", "h-b"]);
        let second = store
            .hosts_filtered(
                &acme,
                5,
                HostFilter { limit: Some(2), after: Some("h-b"), ..HostFilter::default() },
            )
            .unwrap();
        assert_eq!(ids(&second), ["h-c", "h-d"]);
        let last = store
            .hosts_filtered(
                &acme,
                5,
                HostFilter { limit: Some(2), after: Some("h-d"), ..HostFilter::default() },
            )
            .unwrap();
        assert_eq!(ids(&last), ["h-e"]);
        let one = store
            .hosts_filtered(&acme, 5, HostFilter { host: Some("h-c"), ..HostFilter::default() })
            .unwrap();
        assert_eq!(ids(&one), ["h-c"]);
        let none = store
            .hosts_filtered(&acme, 5, HostFilter { host: Some("missing"), ..HostFilter::default() })
            .unwrap();
        assert_eq!(none.len(), 0);
        let other = store.hosts_filtered(&tenant("globex"), 5, HostFilter::default()).unwrap();
        assert_eq!(other.len(), 0);
    }

    #[test]
    fn the_newest_first_list_pages_without_gaps_or_repeats_even_with_equal_times() {
        let store = store_with_hosts("acme", &["h-a", "h-b"]);
        for (index, (host, id)) in
            [("h-a", "i1"), ("h-a", "i2"), ("h-b", "i1"), ("h-b", "i2"), ("h-a", "i3")]
                .into_iter()
                .enumerate()
        {
            let updated = if index < 4 { 100 } else { 200 };
            put(
                &store,
                "acme",
                host,
                10 + index as u64,
                incident(id, updated, false, index as u64 + 1),
            );
        }
        let acme = tenant("acme");
        let everything = store
            .incidents_filtered(&acme, &IncidentFilter { limit: 100, ..IncidentFilter::default() })
            .unwrap();
        assert_eq!(keys(&everything), ["h-a/i3", "h-b/i2", "h-b/i1", "h-a/i2", "h-a/i1"]);
        let mut collected = Vec::new();
        let mut before: Option<Cursor> = None;
        loop {
            let page = store
                .incidents_filtered(
                    &acme,
                    &IncidentFilter {
                        limit: 2,
                        before: before.as_ref(),
                        ..IncidentFilter::default()
                    },
                )
                .unwrap();
            if page.is_empty() {
                break;
            }
            before = Some(cursor_of(page.last().unwrap(), "updated_ms"));
            collected.extend(keys(&page));
        }
        assert_eq!(collected, keys(&everything));
    }

    #[test]
    fn the_feed_returns_each_change_once_in_arrival_order_and_an_update_comes_back() {
        let store = store_with_hosts("acme", &["h-a", "h-b"]);
        put(&store, "acme", "h-a", 10, incident("i1", 100, false, 1));
        put(&store, "acme", "h-b", 10, incident("i1", 100, false, 1));
        put(&store, "acme", "h-a", 20, incident("i2", 90, false, 2));
        let acme = tenant("acme");
        let feed = |since: &Cursor, limit: u32, host: Option<&str>| {
            store
                .incidents_filtered(
                    &acme,
                    &IncidentFilter {
                        limit,
                        since: Some(since),
                        host,
                        ..IncidentFilter::default()
                    },
                )
                .unwrap()
        };
        let first = feed(&Cursor::start(), 2, None);
        assert_eq!(keys(&first), ["h-a/i1", "h-b/i1"]);
        let cursor = cursor_of(first.last().unwrap(), "received_ms");
        let second = feed(&cursor, 2, None);
        assert_eq!(keys(&second), ["h-a/i2"]);
        let head = store.incident_head(&acme, None).unwrap();
        assert_eq!(head, cursor_of(&second[0], "received_ms"));
        assert_eq!(feed(&head, 10, None).len(), 0);
        put(&store, "acme", "h-a", 30, incident("i1", 150, true, 3));
        let after = feed(&head, 10, None);
        assert_eq!(keys(&after), ["h-a/i1"]);
        assert_eq!(after[0]["state"], "resolved");
        assert_eq!(after[0]["received_ms"], 30);
        assert_eq!(keys(&feed(&Cursor::start(), 10, Some("h-b"))), ["h-b/i1"]);
    }

    #[test]
    fn a_late_record_with_an_old_time_is_still_in_the_feed() {
        let store = store_with_hosts("acme", &["h-a"]);
        put(&store, "acme", "h-a", 50, incident("new", 5000, false, 1));
        let acme = tenant("acme");
        let head = store.incident_head(&acme, None).unwrap();
        put(&store, "acme", "h-a", 60, incident("late", 10, false, 2));
        let feed = store
            .incidents_filtered(
                &acme,
                &IncidentFilter { limit: 10, since: Some(&head), ..IncidentFilter::default() },
            )
            .unwrap();
        assert_eq!(keys(&feed), ["h-a/late"]);
    }

    #[test]
    fn an_id_selects_one_incident_and_another_tenant_sees_nothing() {
        let store = store_with_hosts("acme", &["h-a"]);
        put(&store, "acme", "h-a", 10, incident("i1", 100, false, 1));
        put(&store, "acme", "h-a", 11, incident("i2", 101, false, 2));
        let acme = tenant("acme");
        let one = store
            .incidents_filtered(
                &acme,
                &IncidentFilter { limit: 10, id: Some("i2"), ..IncidentFilter::default() },
            )
            .unwrap();
        assert_eq!(keys(&one), ["h-a/i2"]);
        let globex = tenant("globex");
        store.ensure_tenant(&globex, 1).unwrap();
        let other = store
            .incidents_filtered(&globex, &IncidentFilter { limit: 10, ..IncidentFilter::default() })
            .unwrap();
        assert_eq!(other.len(), 0);
        assert_eq!(store.incident_head(&globex, None).unwrap(), Cursor::start());
    }
}
