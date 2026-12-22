use std::fmt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sysora_protocol::ErrorCode;

use crate::error::HubError;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tenants(id TEXT PRIMARY KEY, bytes INTEGER NOT NULL DEFAULT 0, created_ms INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS hosts(tenant TEXT NOT NULL, host_id TEXT NOT NULL, name TEXT NOT NULL, created_ms INTEGER NOT NULL, last_seen_ms INTEGER NOT NULL DEFAULT 0, agent_version TEXT NOT NULL DEFAULT '', boot_id TEXT NOT NULL DEFAULT '', resource TEXT NOT NULL DEFAULT '{}', spool TEXT NOT NULL DEFAULT '{}', skew_ms INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT '', PRIMARY KEY(tenant, host_id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS credentials(fingerprint TEXT PRIMARY KEY, tenant TEXT NOT NULL, host_id TEXT NOT NULL, state TEXT NOT NULL, not_after_ms INTEGER NOT NULL, renew_after_ms INTEGER NOT NULL, valid_until_ms INTEGER NOT NULL, created_ms INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS credentials_host ON credentials(tenant, host_id);
CREATE TABLE IF NOT EXISTS tokens(secret_hash TEXT PRIMARY KEY, tenant TEXT NOT NULL, host_name TEXT NOT NULL, expires_ms INTEGER NOT NULL, used INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS records(tenant TEXT NOT NULL, host_id TEXT NOT NULL, boot_id TEXT NOT NULL, seq INTEGER NOT NULL, kind INTEGER NOT NULL, at_ms INTEGER NOT NULL, received_ms INTEGER NOT NULL, payload BLOB NOT NULL, PRIMARY KEY(tenant, host_id, boot_id, seq)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS records_received ON records(received_ms);
CREATE TABLE IF NOT EXISTS incidents(tenant TEXT NOT NULL, host_id TEXT NOT NULL, id TEXT NOT NULL, boot_id TEXT NOT NULL, domain TEXT NOT NULL, severity TEXT NOT NULL, opened_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, resolved_ms INTEGER, received_ms INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY(tenant, host_id, id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS case_files(tenant TEXT NOT NULL, host_id TEXT NOT NULL, id TEXT NOT NULL, at_ms INTEGER NOT NULL, received_ms INTEGER NOT NULL, content_type TEXT NOT NULL, body BLOB NOT NULL, PRIMARY KEY(tenant, host_id, id)) WITHOUT ROWID;
";

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TenantId(String);

impl TenantId {
    pub fn new(text: &str) -> Result<Self, HubError> {
        let valid = !text.is_empty()
            && text.len() <= 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(HubError::Request(
                "a tenant is 1 to 64 characters from letters, digits, dot, underscore and dash"
                    .to_owned(),
            ))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TenantId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialRow {
    pub tenant: TenantId,
    pub host_id: String,
    pub state: String,
    pub not_after_ms: u64,
    pub renew_after_ms: u64,
    pub valid_until_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRow {
    pub tenant: TenantId,
    pub host_name: String,
}

#[derive(Clone, Debug, Default)]
pub struct HostSeen {
    pub at_ms: u64,
    pub agent_version: String,
    pub boot_id: String,
    pub resource: String,
    pub spool: String,
    pub skew_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub kind: u32,
    pub boot_id: String,
    pub seq: u64,
    pub at_ms: u64,
    pub id: String,
    pub content_type: String,
    pub payload: Vec<u8>,
    pub incident: Option<IncidentView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncidentView {
    pub id: String,
    pub domain: String,
    pub severity: String,
    pub opened_ms: u64,
    pub updated_ms: u64,
    pub resolved_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    Duplicate,
    Rejected(ErrorCode),
}

pub struct Store {
    connection: Mutex<Connection>,
}

impl fmt::Debug for Store {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Store").finish_non_exhaustive()
    }
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

const KIND_FINDING: u32 = 1;
const KIND_INCIDENT: u32 = 2;
const KIND_STATUS: u32 = 3;
const KIND_CASE_FILE: u32 = 4;

impl Store {
    pub fn open(path: &Path) -> Result<Self, HubError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        Self::prepare(connection)
    }

    pub fn in_memory() -> Result<Self, HubError> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(connection: Connection) -> Result<Self, HubError> {
        connection.execute_batch(SCHEMA)?;
        Ok(Self { connection: Mutex::new(connection) })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ensure_tenant(&self, tenant: &TenantId, now_ms: u64) -> Result<(), HubError> {
        self.lock().execute(
            "INSERT OR IGNORE INTO tenants(id, created_ms) VALUES (?1, ?2)",
            params![tenant.as_str(), signed(now_ms)],
        )?;
        Ok(())
    }

    pub fn tenants(&self) -> Result<Vec<String>, HubError> {
        let connection = self.lock();
        let mut statement = connection.prepare("SELECT id FROM tenants ORDER BY id")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn tenant_bytes(&self, tenant: &TenantId) -> Result<u64, HubError> {
        let bytes: Option<i64> = self
            .lock()
            .query_row("SELECT bytes FROM tenants WHERE id = ?1", [tenant.as_str()], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(bytes.map_or(0, unsigned))
    }

    pub fn host_count(&self, tenant: &TenantId) -> Result<u64, HubError> {
        let count: i64 = self.lock().query_row(
            "SELECT COUNT(*) FROM hosts WHERE tenant = ?1",
            [tenant.as_str()],
            |row| row.get(0),
        )?;
        Ok(unsigned(count))
    }

    pub fn add_host(
        &self,
        tenant: &TenantId,
        host_id: &str,
        name: &str,
        now_ms: u64,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "INSERT INTO hosts(tenant, host_id, name, created_ms) VALUES (?1, ?2, ?3, ?4)",
            params![tenant.as_str(), host_id, name, signed(now_ms)],
        )?;
        Ok(())
    }

    pub fn host_exists(&self, tenant: &TenantId, host_id: &str) -> Result<bool, HubError> {
        let found: Option<i64> = self
            .lock()
            .query_row(
                "SELECT 1 FROM hosts WHERE tenant = ?1 AND host_id = ?2",
                params![tenant.as_str(), host_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn add_credential(
        &self,
        fingerprint: &str,
        tenant: &TenantId,
        host_id: &str,
        not_after_ms: u64,
        renew_after_ms: u64,
        now_ms: u64,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "INSERT INTO credentials(fingerprint, tenant, host_id, state, not_after_ms, renew_after_ms, valid_until_ms, created_ms) VALUES (?1, ?2, ?3, 'active', ?4, ?5, ?4, ?6)",
            params![fingerprint, tenant.as_str(), host_id, signed(not_after_ms), signed(renew_after_ms), signed(now_ms)],
        )?;
        Ok(())
    }

    pub fn credential(&self, fingerprint: &str) -> Result<Option<CredentialRow>, HubError> {
        let row = self
            .lock()
            .query_row(
                "SELECT tenant, host_id, state, not_after_ms, renew_after_ms, valid_until_ms FROM credentials WHERE fingerprint = ?1",
                [fingerprint],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(tenant, host_id, state, not_after, renew_after, valid_until)| {
            Ok(CredentialRow {
                tenant: TenantId::new(&tenant)?,
                host_id,
                state,
                not_after_ms: unsigned(not_after),
                renew_after_ms: unsigned(renew_after),
                valid_until_ms: unsigned(valid_until),
            })
        })
        .transpose()
    }

    pub fn revoke_host(&self, tenant: &TenantId, host_id: &str) -> Result<usize, HubError> {
        Ok(self.lock().execute(
            "UPDATE credentials SET state = 'revoked' WHERE tenant = ?1 AND host_id = ?2 AND state != 'revoked'",
            params![tenant.as_str(), host_id],
        )?)
    }

    pub fn retire_other_credentials(
        &self,
        tenant: &TenantId,
        host_id: &str,
        keep: &str,
        valid_until_ms: u64,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "UPDATE credentials SET valid_until_ms = MIN(valid_until_ms, ?4) WHERE tenant = ?1 AND host_id = ?2 AND fingerprint != ?3 AND state = 'active'",
            params![tenant.as_str(), host_id, keep, signed(valid_until_ms)],
        )?;
        Ok(())
    }

    pub fn add_token(
        &self,
        secret_hash: &str,
        tenant: &TenantId,
        host_name: &str,
        expires_ms: u64,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "INSERT INTO tokens(secret_hash, tenant, host_name, expires_ms) VALUES (?1, ?2, ?3, ?4)",
            params![secret_hash, tenant.as_str(), host_name, signed(expires_ms)],
        )?;
        Ok(())
    }

    pub fn consume_token(
        &self,
        secret_hash: &str,
        now_ms: u64,
    ) -> Result<Option<TokenRow>, HubError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let row: Option<(String, String)> = transaction
            .query_row(
                "SELECT tenant, host_name FROM tokens WHERE secret_hash = ?1 AND used = 0 AND expires_ms > ?2",
                params![secret_hash, signed(now_ms)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((tenant, host_name)) = row else {
            return Ok(None);
        };
        let changed = transaction.execute(
            "UPDATE tokens SET used = 1 WHERE secret_hash = ?1 AND used = 0",
            [secret_hash],
        )?;
        transaction.commit()?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(TokenRow { tenant: TenantId::new(&tenant)?, host_name }))
    }

    pub fn touch_host(
        &self,
        tenant: &TenantId,
        host_id: &str,
        seen: &HostSeen,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "UPDATE hosts SET last_seen_ms = ?3, agent_version = ?4, boot_id = ?5, resource = ?6, spool = ?7, skew_ms = ?8 WHERE tenant = ?1 AND host_id = ?2",
            params![tenant.as_str(), host_id, signed(seen.at_ms), seen.agent_version, seen.boot_id, seen.resource, seen.spool, seen.skew_ms],
        )?;
        Ok(())
    }

    pub fn touch_spool(
        &self,
        tenant: &TenantId,
        host_id: &str,
        at_ms: u64,
        spool: &str,
    ) -> Result<(), HubError> {
        self.lock().execute(
            "UPDATE hosts SET last_seen_ms = ?3, spool = ?4 WHERE tenant = ?1 AND host_id = ?2",
            params![tenant.as_str(), host_id, signed(at_ms), spool],
        )?;
        Ok(())
    }

    pub fn ingest(
        &self,
        tenant: &TenantId,
        host_id: &str,
        received_ms: u64,
        records: &[Incoming],
        quota_bytes: u64,
    ) -> Result<Vec<Verdict>, HubError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let mut used: u64 = transaction
            .query_row("SELECT bytes FROM tenants WHERE id = ?1", [tenant.as_str()], |row| {
                row.get::<_, i64>(0)
            })
            .optional()?
            .map_or(0, unsigned);
        let mut verdicts = Vec::with_capacity(records.len());
        for record in records {
            let size = u64::try_from(record.payload.len()).unwrap_or(u64::MAX);
            let verdict = match record.kind {
                KIND_FINDING | KIND_INCIDENT => {
                    if used.saturating_add(size) > quota_bytes {
                        Verdict::Rejected(ErrorCode::QuotaExceeded)
                    } else {
                        let inserted =
                            insert_record(&transaction, tenant, host_id, received_ms, record)?;
                        if inserted {
                            used += size;
                            if let Some(view) = &record.incident {
                                upsert_incident(
                                    &transaction,
                                    tenant,
                                    host_id,
                                    received_ms,
                                    record,
                                    view,
                                )?;
                            }
                            Verdict::Accepted
                        } else {
                            Verdict::Duplicate
                        }
                    }
                }
                KIND_STATUS => {
                    transaction.execute(
                        "UPDATE hosts SET status = ?3 WHERE tenant = ?1 AND host_id = ?2",
                        params![
                            tenant.as_str(),
                            host_id,
                            String::from_utf8_lossy(&record.payload).into_owned()
                        ],
                    )?;
                    Verdict::Accepted
                }
                KIND_CASE_FILE => {
                    if used.saturating_add(size) > quota_bytes {
                        Verdict::Rejected(ErrorCode::QuotaExceeded)
                    } else {
                        transaction.execute(
                            "INSERT INTO case_files(tenant, host_id, id, at_ms, received_ms, content_type, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(tenant, host_id, id) DO UPDATE SET at_ms = excluded.at_ms, received_ms = excluded.received_ms, content_type = excluded.content_type, body = excluded.body WHERE excluded.at_ms >= case_files.at_ms",
                            params![tenant.as_str(), host_id, record.id, signed(record.at_ms), signed(received_ms), record.content_type, record.payload],
                        )?;
                        Verdict::Accepted
                    }
                }
                _ => Verdict::Rejected(ErrorCode::Unsupported),
            };
            verdicts.push(verdict);
        }
        transaction.execute(
            "INSERT INTO tenants(id, bytes, created_ms) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET bytes = ?2",
            params![tenant.as_str(), signed(used), signed(received_ms)],
        )?;
        transaction.commit()?;
        Ok(verdicts)
    }

    pub fn hosts(&self, tenant: &TenantId, now_ms: u64) -> Result<Vec<Value>, HubError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT h.host_id, h.name, h.last_seen_ms, h.agent_version, h.boot_id, h.resource, h.spool, h.skew_ms, h.status, \
             (SELECT COUNT(*) FROM incidents i WHERE i.tenant = h.tenant AND i.host_id = h.host_id AND i.resolved_ms IS NULL), \
             (SELECT COUNT(*) FROM credentials c WHERE c.tenant = h.tenant AND c.host_id = h.host_id AND c.state = 'active'), \
             (SELECT COUNT(*) FROM credentials c WHERE c.tenant = h.tenant AND c.host_id = h.host_id AND c.state = 'revoked') \
             FROM hosts h WHERE h.tenant = ?1 ORDER BY h.host_id",
        )?;
        let rows = statement.query_map([tenant.as_str()], |row| {
            let last_seen: i64 = row.get(2)?;
            let active: i64 = row.get(10)?;
            let revoked: i64 = row.get(11)?;
            let resource: String = row.get(5)?;
            let spool: String = row.get(6)?;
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
                "status": row.get::<_, String>(8)?,
                "open_incidents": row.get::<_, i64>(9)?,
                "credential": if revoked > 0 && active == 0 { "revoked" } else if active > 0 { "active" } else { "none" },
            }))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn incidents(
        &self,
        tenant: &TenantId,
        open_only: bool,
        host: Option<&str>,
        limit: u32,
    ) -> Result<Vec<Value>, HubError> {
        let connection = self.lock();
        let mut statement = connection.prepare(
            "SELECT i.host_id, i.id, i.boot_id, i.domain, i.severity, i.opened_ms, i.updated_ms, i.resolved_ms, h.boot_id, i.body \
             FROM incidents i LEFT JOIN hosts h ON h.tenant = i.tenant AND h.host_id = i.host_id \
             WHERE i.tenant = ?1 AND (?2 = 0 OR i.resolved_ms IS NULL) AND (?3 IS NULL OR i.host_id = ?3) \
             ORDER BY i.updated_ms DESC LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![tenant.as_str(), i64::from(open_only), host, i64::from(limit)],
            |row| {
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
                    "state": state,
                    "detail": serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
                }))
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn case_file(
        &self,
        tenant: &TenantId,
        host: &str,
        id: &str,
    ) -> Result<Option<(String, Vec<u8>)>, HubError> {
        Ok(self
            .lock()
            .query_row(
                "SELECT content_type, body FROM case_files WHERE tenant = ?1 AND host_id = ?2 AND id = ?3",
                params![tenant.as_str(), host, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub fn record_count(&self, tenant: &TenantId) -> Result<u64, HubError> {
        let count: i64 = self.lock().query_row(
            "SELECT COUNT(*) FROM records WHERE tenant = ?1",
            [tenant.as_str()],
            |row| row.get(0),
        )?;
        Ok(unsigned(count))
    }

    pub fn sweep(&self, cutoff_ms: u64, now_ms: u64) -> Result<u64, HubError> {
        let mut connection = self.lock();
        let transaction = connection.transaction()?;
        let removed = transaction
            .execute("DELETE FROM records WHERE received_ms < ?1", [signed(cutoff_ms)])?
            as u64;
        transaction.execute(
            "DELETE FROM incidents WHERE resolved_ms IS NOT NULL AND received_ms < ?1",
            [signed(cutoff_ms)],
        )?;
        transaction
            .execute("DELETE FROM case_files WHERE received_ms < ?1", [signed(cutoff_ms)])?;
        transaction.execute("DELETE FROM tokens WHERE expires_ms < ?1", [signed(now_ms)])?;
        transaction.execute(
            "UPDATE tenants SET bytes = COALESCE((SELECT SUM(LENGTH(payload)) FROM records WHERE records.tenant = tenants.id), 0)",
            [],
        )?;
        transaction.commit()?;
        Ok(removed)
    }
}

fn insert_record(
    transaction: &Transaction<'_>,
    tenant: &TenantId,
    host_id: &str,
    received_ms: u64,
    record: &Incoming,
) -> Result<bool, rusqlite::Error> {
    let changed = transaction.execute(
        "INSERT INTO records(tenant, host_id, boot_id, seq, kind, at_ms, received_ms, payload) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT DO NOTHING",
        params![tenant.as_str(), host_id, record.boot_id, signed(record.seq), record.kind, signed(record.at_ms), signed(received_ms), record.payload],
    )?;
    Ok(changed > 0)
}

fn upsert_incident(
    transaction: &Transaction<'_>,
    tenant: &TenantId,
    host_id: &str,
    received_ms: u64,
    record: &Incoming,
    view: &IncidentView,
) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "INSERT INTO incidents(tenant, host_id, id, boot_id, domain, severity, opened_ms, updated_ms, resolved_ms, received_ms, body) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
         ON CONFLICT(tenant, host_id, id) DO UPDATE SET severity = excluded.severity, updated_ms = excluded.updated_ms, resolved_ms = excluded.resolved_ms, received_ms = excluded.received_ms, body = excluded.body WHERE excluded.updated_ms >= incidents.updated_ms",
        params![tenant.as_str(), host_id, view.id, record.boot_id, view.domain, view.severity, signed(view.opened_ms), signed(view.updated_ms), view.resolved_ms.map(signed), signed(received_ms), record.payload],
    )?;
    Ok(())
}
