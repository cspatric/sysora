use serde_json::{Value, json};
use sysora_transport::Role;

use crate::cursor::Cursor;
use crate::error::HubError;
use crate::http::Request;
use crate::hub::{Inner, now_ms};
use crate::page::{HostFilter, IncidentFilter};
use crate::store::TenantId;

const MAX_PAGE: u32 = 1000;

fn failure(error: &HubError) -> (u16, Value) {
    let status = match error {
        HubError::Request(_) => 400,
        HubError::NotFound | HubError::Missing(_) => 404,
        _ => 500,
    };
    (status, json!({"error": error.to_string()}))
}

fn tenant(request: &Request) -> Result<TenantId, HubError> {
    TenantId::new(
        request
            .param("tenant")
            .ok_or_else(|| HubError::Request("the tenant parameter is required".to_owned()))?,
    )
}

fn body(request: &Request) -> Result<Value, HubError> {
    serde_json::from_slice(&request.body)
        .map_err(|error| HubError::Request(format!("invalid JSON body: {error}")))
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, HubError> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| HubError::Request(format!("`{name}` is required")))
}

pub(crate) fn handle(inner: &Inner, request: &Request) -> (u16, Value) {
    match route(inner, request) {
        Ok(value) => (200, value),
        Err(error) => failure(&error),
    }
}

fn route(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/status") => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_seconds": inner.started.elapsed().as_secs(),
            "connected_hosts": inner.connected_hosts().len(),
            "tenants": inner.store.tenants()?.len(),
            "pin": inner.authority.pin().to_hex(),
        })),
        ("GET", "/v1/pin") => Ok(json!({"pin": inner.authority.pin().to_hex()})),
        ("GET", "/v1/tenants") => Ok(json!({"tenants": inner.store.tenants()?})),
        ("GET", "/v1/hosts") => hosts(inner, request),
        ("GET", "/v1/hosts/status") => host_status(inner, request),
        ("GET", "/v1/incidents") => incidents(inner, request),
        ("GET", "/v1/cases") => case_file(inner, request),
        ("GET", "/v1/operators") => {
            let tenant = tenant(request)?;
            let operators = inner.store.operators(&tenant, now_ms())?;
            Ok(json!({"tenant": tenant.as_str(), "operators": operators}))
        }
        ("GET", "/v1/notify") => inner.alerts.status(),
        ("POST", "/v1/notify/test") => notify_test(inner, request),
        ("GET", "/v1/otel") => inner.export.status(),
        ("POST", "/v1/otel/test") => otel_test(inner, request),
        ("POST", "/v1/enroll") => enroll(inner, request),
        ("POST", "/v1/revoke") => revoke(inner, request),
        _ => Err(HubError::NotFound),
    }
}

fn page_limit(request: &Request) -> Result<Option<u32>, HubError> {
    request
        .param("limit")
        .map(|text| {
            text.parse::<u32>().ok().filter(|limit| (1..=MAX_PAGE).contains(limit)).ok_or_else(
                || HubError::Request(format!("`limit` is a number from 1 to {MAX_PAGE}")),
            )
        })
        .transpose()
}

fn hosts(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let tenant = tenant(request)?;
    let limit = page_limit(request)?;
    let connected = inner.connected_hosts();
    let filter = HostFilter {
        host: request.param("host"),
        after: request.param("after"),
        limit: limit.map(|limit| limit + 1),
    };
    let mut hosts = inner.store.hosts_filtered(&tenant, now_ms(), filter)?;
    let mut next = Value::Null;
    if let Some(limit) = limit.and_then(|limit| usize::try_from(limit).ok())
        && hosts.len() > limit
    {
        hosts.truncate(limit);
        next = hosts.last().map_or(Value::Null, |host| host["host_id"].clone());
    }
    for host in &mut hosts {
        let id = host["host_id"].as_str().unwrap_or_default().to_owned();
        host["connected"] = json!(connected.iter().any(|(t, h)| t == tenant.as_str() && *h == id));
    }
    Ok(json!({"tenant": tenant.as_str(), "hosts": hosts, "next": next}))
}

fn host_status(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let tenant = tenant(request)?;
    let host = request
        .param("host")
        .ok_or_else(|| HubError::Request("the host parameter is required".to_owned()))?;
    let view = inner.store.host_status(&tenant, host)?.ok_or(HubError::NotFound)?;
    let status = serde_json::from_str::<Value>(&view.body).unwrap_or(Value::Null);
    Ok(json!({
        "tenant": tenant.as_str(),
        "host_id": host,
        "boot_id": view.boot_id,
        "seq": view.seq,
        "at_ms": view.at_ms,
        "status": status,
    }))
}

fn row_cursor(row: &Value, field: &str) -> Cursor {
    Cursor {
        ms: row[field].as_u64().unwrap_or(0),
        host: row["host_id"].as_str().unwrap_or_default().to_owned(),
        id: row["id"].as_str().unwrap_or_default().to_owned(),
    }
}

fn incidents(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let tenant = tenant(request)?;
    let open = matches!(request.param("open"), Some("true" | "1"));
    let limit =
        request.param("limit").and_then(|value| value.parse().ok()).unwrap_or(100).min(MAX_PAGE);
    let host = request.param("host");
    let id = request.param("id");
    let before = request.param("before").map(Cursor::decode).transpose()?;
    if let Some(since) = request.param("since") {
        if open || before.is_some() {
            return Err(HubError::Request(
                "`since` cannot be combined with `open` or `before`".to_owned(),
            ));
        }
        return incident_feed(inner, &tenant, host, id, limit.max(1), since);
    }
    let mut rows = inner.store.incidents_filtered(
        &tenant,
        &IncidentFilter {
            open_only: open,
            host,
            id,
            limit: limit + 1,
            before: before.as_ref(),
            since: None,
        },
    )?;
    let mut next = Value::Null;
    if rows.len() > usize::try_from(limit).unwrap_or(usize::MAX) {
        rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        next = rows.last().map_or(Value::Null, |row| json!(row_cursor(row, "updated_ms").encode()));
    }
    Ok(json!({"tenant": tenant.as_str(), "incidents": rows, "next": next}))
}

fn incident_feed(
    inner: &Inner,
    tenant: &TenantId,
    host: Option<&str>,
    id: Option<&str>,
    limit: u32,
    since: &str,
) -> Result<Value, HubError> {
    if since == "head" {
        let head = inner.store.incident_head(tenant, host)?;
        return Ok(json!({"tenant": tenant.as_str(), "incidents": [], "next": head.encode()}));
    }
    let since = Cursor::decode(since)?;
    let rows = inner.store.incidents_filtered(
        tenant,
        &IncidentFilter { host, id, limit, since: Some(&since), ..IncidentFilter::default() },
    )?;
    let next = rows.last().map_or_else(|| since.clone(), |row| row_cursor(row, "received_ms"));
    Ok(json!({"tenant": tenant.as_str(), "incidents": rows, "next": next.encode()}))
}

fn case_file(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let tenant = tenant(request)?;
    let host = request
        .param("host")
        .ok_or_else(|| HubError::Request("the host parameter is required".to_owned()))?;
    let id = request
        .param("id")
        .ok_or_else(|| HubError::Request("the id parameter is required".to_owned()))?;
    let (content_type, bytes) =
        inner.store.case_file(&tenant, host, id)?.ok_or(HubError::NotFound)?;
    let content = serde_json::from_slice::<Value>(&bytes)
        .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)));
    Ok(json!({
        "tenant": tenant.as_str(),
        "host_id": host,
        "id": id,
        "content_type": content_type,
        "content": content,
    }))
}

fn notify_test(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let value = body(request)?;
    let channel = text(&value, "channel")?;
    inner.alerts.test(channel, dry_run(&value)?)
}

fn dry_run(value: &Value) -> Result<bool, HubError> {
    match value.get("dry_run") {
        None => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(HubError::Request("`dry_run` must be true or false".to_owned())),
    }
}

fn otel_test(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let value = if request.body.is_empty() { json!({}) } else { body(request)? };
    inner.export.test(dry_run(&value)?)
}

fn enroll(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let value = body(request)?;
    let tenant = TenantId::new(text(&value, "tenant")?)?;
    let role = match value.get("role").and_then(Value::as_str).unwrap_or("host") {
        "host" => Role::Host,
        "operator" => Role::Operator,
        _ => return Err(HubError::Request("`role` is `host` or `operator`".to_owned())),
    };
    let default_name = if role == Role::Host { "host" } else { "operator" };
    let name = value.get("name").and_then(Value::as_str).unwrap_or(default_name);
    let (token, expires_ms) = inner.create_token(&tenant, name, role)?;
    Ok(json!({
        "tenant": tenant.as_str(),
        "role": role.name(),
        "token": token,
        "expires_ms": expires_ms,
    }))
}

fn revoke(inner: &Inner, request: &Request) -> Result<Value, HubError> {
    let value = body(request)?;
    let tenant = TenantId::new(text(&value, "tenant")?)?;
    let host = text(&value, "host_id")?;
    if !inner.store.host_exists(&tenant, host)? && !inner.store.operator_exists(&tenant, host)? {
        return Err(HubError::NotFound);
    }
    let revoked = inner.store.revoke_host(&tenant, host)?;
    Ok(json!({"tenant": tenant.as_str(), "host_id": host, "revoked_credentials": revoked}))
}
