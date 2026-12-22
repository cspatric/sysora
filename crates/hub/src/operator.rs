use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sysora_transport::{Fingerprint, SecureStream, StreamEndpoint};
use tracing::{debug, info, warn};

use crate::api;
use crate::http::{self, Request};
use crate::hub::{Inner, now_ms};
use crate::store::TenantId;

pub(crate) const MAX_HEAD_BYTES: usize = 8 * 1024;
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const READ_CHUNK: usize = 1024;
const READ_ROUTES: [&str; 4] = ["/v1/hosts", "/v1/hosts/status", "/v1/incidents", "/v1/cases"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    pub(crate) tenant: TenantId,
    pub(crate) operator: String,
}

#[derive(Debug, Default)]
pub(crate) struct Gate {
    open: AtomicUsize,
    per_address: Mutex<HashMap<IpAddr, usize>>,
}

#[derive(Debug)]
pub(crate) struct Permit {
    gate: Arc<Gate>,
    address: IpAddr,
}

impl Gate {
    pub(crate) fn admit(
        gate: &Arc<Self>,
        address: IpAddr,
        max_total: usize,
        max_per_address: usize,
    ) -> Option<Permit> {
        let mut table = gate.per_address.lock().unwrap_or_else(PoisonError::into_inner);
        let held = table.get(&address).copied().unwrap_or(0);
        if gate.open.load(Ordering::SeqCst) >= max_total || held >= max_per_address {
            return None;
        }
        table.insert(address, held + 1);
        gate.open.fetch_add(1, Ordering::SeqCst);
        Some(Permit { gate: Arc::clone(gate), address })
    }

    #[cfg(test)]
    pub(crate) fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut table = self.gate.per_address.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = table.get_mut(&self.address) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                table.remove(&self.address);
            }
        }
        self.gate.open.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) message: &'static str,
}

impl Refusal {
    const fn new(status: u16, message: &'static str) -> Self {
        Self { status, message }
    }
}

pub(crate) fn serve(inner: &Arc<Inner>, listener: &TcpListener, endpoint: &Arc<StreamEndpoint>) {
    let gate = Arc::new(Gate::default());
    while !inner.stopping() {
        match listener.accept() {
            Ok((tcp, peer)) => {
                let address = peer.ip().to_canonical();
                let Some(permit) = Gate::admit(
                    &gate,
                    address,
                    inner.settings.operator_max_connections,
                    inner.settings.operator_max_per_address,
                ) else {
                    debug!(%address, "too many operator connections, refusing");
                    continue;
                };
                let (inner, endpoint) = (Arc::clone(inner), Arc::clone(endpoint));
                let spawned = thread::Builder::new()
                    .name("sysora-hub-operator-conn".to_owned())
                    .spawn(move || {
                        let _permit = permit;
                        connection(&inner, &endpoint, tcp, address);
                    });
                if spawned.is_err() {
                    warn!("cannot spawn an operator connection thread");
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(error) => {
                warn!(%error, "the operator accept failed");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

fn connection(inner: &Inner, endpoint: &StreamEndpoint, tcp: TcpStream, address: IpAddr) {
    let budget = inner.settings.operator_request_timeout;
    let deadline = Instant::now() + budget;
    let _ = tcp.set_nonblocking(false);
    let mut stream = match endpoint.accept(tcp, budget) {
        Ok(stream) => stream,
        Err(error) => {
            debug!(%address, %error, "an operator connection was refused");
            return;
        }
    };
    let (status, body) = match scope_of(inner, &stream.peer()) {
        Ok(scope) => match read_request(&mut stream, deadline) {
            Ok(request) => {
                let (status, body) = handle(inner, &scope, &request);
                info!(
                    operator = %scope.operator,
                    tenant = %scope.tenant,
                    %address,
                    path = %request.path,
                    status,
                    "an operator request"
                );
                (status, body)
            }
            Err(refusal) => {
                debug!(operator = %scope.operator, %address, status = refusal.status, reason = refusal.message, "an operator request was refused");
                (refusal.status, json!({"error": refusal.message}))
            }
        },
        Err(refusal) => {
            debug!(%address, status = refusal.status, reason = refusal.message, "an operator credential was refused");
            (refusal.status, json!({"error": refusal.message}))
        }
    };
    respond(&mut stream, deadline, status, &body);
    stream.close();
}

pub(crate) fn scope_of(inner: &Inner, fingerprint: &Fingerprint) -> Result<Scope, Refusal> {
    let row = inner
        .store
        .credential(&fingerprint.to_hex())
        .map_err(|_| Refusal::new(500, "the credential cannot be checked"))?;
    match row {
        Some(row)
            if row.role == "operator"
                && row.state != "revoked"
                && now_ms() < row.valid_until_ms =>
        {
            Ok(Scope { tenant: row.tenant, operator: row.host_id })
        }
        _ => Err(Refusal::new(403, "the credential is not valid for the operator API")),
    }
}

pub(crate) fn read_request(
    stream: &mut SecureStream,
    deadline: Instant,
) -> Result<Request, Refusal> {
    let mut data = Vec::with_capacity(512);
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            return parse(&data, end);
        }
        refuse_other_methods(&data)?;
        if data.len() > MAX_HEAD_BYTES {
            return Err(Refusal::new(431, "the request head is too large"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Refusal::new(408, "the request took too long"));
        }
        stream.set_read_timeout(Some(remaining)).map_err(|_| Refusal::new(500, "i/o failure"))?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Refusal::new(400, "the connection closed early")),
            Ok(read) => data.extend_from_slice(&chunk[..read]),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(Refusal::new(408, "the request took too long"));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(Refusal::new(400, "the connection failed")),
        }
    }
}

fn refuse_other_methods(data: &[u8]) -> Result<(), Refusal> {
    let Some(space) = data.iter().position(|byte| *byte == b' ') else {
        return Ok(());
    };
    let method = &data[..space];
    if method == b"GET" {
        return Ok(());
    }
    if !method.is_empty() && method.len() <= 16 && method.iter().all(u8::is_ascii_uppercase) {
        return Err(Refusal::new(405, "the operator API accepts GET only"));
    }
    Err(Refusal::new(400, "malformed request line"))
}

fn parse(data: &[u8], end: usize) -> Result<Request, Refusal> {
    if end > MAX_HEAD_BYTES {
        return Err(Refusal::new(431, "the request head is too large"));
    }
    refuse_other_methods(data)?;
    let (request, length) = http::parse_head(&data[..end])
        .map_err(|_| Refusal::new(400, "the request is malformed or unsupported"))?;
    if length != 0 || data.len() > end + 4 {
        return Err(Refusal::new(400, "the operator API takes no request body"));
    }
    Ok(request)
}

pub(crate) fn handle(inner: &Inner, scope: &Scope, request: &Request) -> (u16, Value) {
    if request.method != "GET" {
        return (405, json!({"error": "the operator API accepts GET only"}));
    }
    let own = scope.tenant.as_str();
    match request.path.as_str() {
        "/v1/status" => (
            200,
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "uptime_seconds": inner.started.elapsed().as_secs(),
                "tenant": own,
                "connected_hosts": inner
                    .connected_hosts()
                    .iter()
                    .filter(|(tenant, _)| tenant == own)
                    .count(),
            }),
        ),
        "/v1/tenants" => (200, json!({"tenants": [own]})),
        path if READ_ROUTES.contains(&path) => {
            if request.query.iter().any(|(key, value)| key == "tenant" && value != own) {
                return (
                    403,
                    json!({"error": "the operator credential is limited to its own tenant"}),
                );
            }
            let mut query: Vec<(String, String)> =
                request.query.iter().filter(|(key, _)| key != "tenant").cloned().collect();
            query.push(("tenant".to_owned(), own.to_owned()));
            let scoped = Request {
                method: request.method.clone(),
                path: request.path.clone(),
                query,
                body: Vec::new(),
            };
            api::handle(inner, &scoped)
        }
        _ => (404, json!({"error": "not found"})),
    }
}

fn respond(stream: &mut SecureStream, deadline: Instant, status: u16, body: &Value) {
    let text = body.to_string();
    let remaining = deadline.saturating_duration_since(Instant::now()).max(Duration::from_secs(1));
    let _ = stream.set_write_timeout(Some(remaining));
    let allow = if status == 405 { "Allow: GET\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n{allow}Connection: close\r\n\r\n",
        http::reason(status),
        text.len()
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(text.as_bytes()))
        .and_then(|()| stream.flush());
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use std::sync::Arc;

    use super::{Gate, MAX_HEAD_BYTES, Refusal, parse, refuse_other_methods};

    fn address(last: u8) -> IpAddr {
        IpAddr::from([192, 0, 2, last])
    }

    #[test]
    fn the_gate_caps_the_total_and_each_address_and_frees_on_drop() {
        let gate = Arc::new(Gate::default());
        let first = Gate::admit(&gate, address(1), 3, 2).unwrap();
        let second = Gate::admit(&gate, address(1), 3, 2).unwrap();
        assert!(Gate::admit(&gate, address(1), 3, 2).is_none());
        let third = Gate::admit(&gate, address(2), 3, 2).unwrap();
        assert!(Gate::admit(&gate, address(3), 3, 2).is_none());
        assert_eq!(gate.open(), 3);
        drop(first);
        assert!(Gate::admit(&gate, address(3), 3, 2).is_some());
        drop(second);
        drop(third);
        assert_eq!(gate.open(), 0);
        assert!(gate.per_address.lock().unwrap().is_empty());
    }

    #[test]
    fn only_get_is_accepted_and_other_verbs_are_405() {
        assert_eq!(refuse_other_methods(b"GET /v1/hosts HTTP/1.1"), Ok(()));
        assert_eq!(refuse_other_methods(b"GE"), Ok(()));
        for verb in ["POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE"] {
            let line = format!("{verb} /v1/enroll HTTP/1.1");
            assert_eq!(
                refuse_other_methods(line.as_bytes()),
                Err(Refusal { status: 405, message: "the operator API accepts GET only" }),
                "{verb}"
            );
        }
        for junk in [&b"\x16\x03\x01 "[..], b"get /x HTTP/1.1", b" /x", b"AAAAAAAAAAAAAAAAA /x"] {
            assert_eq!(refuse_other_methods(junk).unwrap_err().status, 400, "{junk:?}");
        }
    }

    #[test]
    fn a_get_with_a_body_or_trailing_bytes_is_refused() {
        let head = b"GET /v1/hosts HTTP/1.1\r\nHost: hub\r\n\r\n";
        let end = head.len() - 4;
        assert_eq!(parse(head, end).unwrap().path, "/v1/hosts");
        let mut trailing = head.to_vec();
        trailing.extend_from_slice(b"GET /v1/hosts HTTP/1.1\r\n\r\n");
        assert_eq!(parse(&trailing, end).unwrap_err().status, 400);
        let body = b"GET /v1/hosts HTTP/1.1\r\nContent-Length: 2\r\n\r\nab";
        assert_eq!(parse(body, body.len() - 6).unwrap_err().status, 400);
        let large = vec![b'a'; MAX_HEAD_BYTES + 10];
        assert_eq!(parse(&large, MAX_HEAD_BYTES + 5).unwrap_err().status, 431);
    }
}
