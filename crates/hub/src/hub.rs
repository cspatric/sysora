use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sysora_protocol::{
    Ack, ErrorCode, ErrorFrame, Limits, Message, Outcome, Record, RecordKind, Rejection,
    VersionRange, Welcome, negotiate,
};
use sysora_transport::{
    ALPN_HTTP, Accepted, Credential, CredentialDirectory, CredentialRefusal, Endpoint,
    EnrollmentToken, Fingerprint, Link, Role, ServerLink, StreamEndpoint, TransportError,
    enrollment_transcript, renewal_transcript, verify_signature,
};
use tracing::{debug, info, warn};

use crate::alerts::Alerts;
use crate::api;
use crate::ca::Authority;
use crate::config::{ApiListen, HubSettings};
use crate::error::HubError;
use crate::export::Export;
use crate::http;
use crate::operator;
use crate::store::{HostSeen, IncidentView, Incoming, Store, TenantId, Verdict};

const ACCEPT_POLL: Duration = Duration::from_millis(50);
const SESSION_SLICE: Duration = Duration::from_secs(1);
const KEEPALIVE_MS: u32 = 30_000;
const SWEEP_EVERY: Duration = Duration::from_secs(600);
const ENROLL_FAILURES: usize = 5;
const ENROLL_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_ADDRESSES: usize = 4096;
const MAX_OPERATORS_PER_TENANT: u64 = 64;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

fn random_u64() -> u64 {
    RandomState::new().build_hasher().finish()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct StoreDirectory {
    store: Arc<Store>,
}

impl CredentialDirectory for StoreDirectory {
    fn lookup(&self, fingerprint: &Fingerprint) -> Result<Credential, CredentialRefusal> {
        let row = self
            .store
            .credential(&fingerprint.to_hex())
            .map_err(|_| CredentialRefusal::Unknown)?
            .ok_or(CredentialRefusal::Unknown)?;
        if row.state == "revoked" {
            return Err(CredentialRefusal::Revoked);
        }
        if now_ms() >= row.valid_until_ms {
            return Err(CredentialRefusal::Retired);
        }
        let role = Role::from_name(&row.role).ok_or(CredentialRefusal::Unknown)?;
        Ok(Credential { tenant: row.tenant.to_string(), host_id: row.host_id, role })
    }
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

pub(crate) struct Inner {
    pub(crate) settings: HubSettings,
    pub(crate) alerts: Alerts,
    pub(crate) export: Export,
    pub(crate) store: Arc<Store>,
    pub(crate) authority: Authority,
    pub(crate) started: Instant,
    connected: Mutex<HashSet<(String, String)>>,
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
    buckets: Mutex<HashMap<(String, String), Bucket>>,
    connections: AtomicUsize,
    stop: AtomicBool,
}

impl fmt::Debug for Inner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Inner").finish_non_exhaustive()
    }
}

impl Inner {
    pub(crate) fn connected_hosts(&self) -> Vec<(String, String)> {
        let mut hosts: Vec<_> = lock(&self.connected).iter().cloned().collect();
        hosts.sort();
        hosts
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub(crate) fn create_token(
        &self,
        tenant: &TenantId,
        name: &str,
        role: Role,
    ) -> Result<(String, u64), HubError> {
        let token = EnrollmentToken::generate(self.authority.pin())?;
        let expires = now_ms().saturating_add(millis(self.settings.token_ttl));
        self.store.ensure_tenant(tenant, now_ms())?;
        self.store.add_token(&token.secret_hash().to_hex(), tenant, name, role.name(), expires)?;
        Ok((token.encode(), expires))
    }

    fn within_rate(&self, tenant: &str, host: &str, records: usize) -> Result<(), u32> {
        let per_minute = f64::from(self.settings.records_per_minute);
        let mut buckets = lock(&self.buckets);
        let bucket = buckets
            .entry((tenant.to_owned(), host.to_owned()))
            .or_insert_with(|| Bucket { tokens: per_minute, at: Instant::now() });
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * per_minute / 60.0).min(per_minute);
        bucket.at = now;
        #[allow(clippy::cast_precision_loss)]
        let needed = records as f64;
        if bucket.tokens >= needed {
            bucket.tokens -= needed;
            return Ok(());
        }
        let wait_seconds = ((needed - bucket.tokens) * 60.0 / per_minute).ceil();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Err((wait_seconds.clamp(1.0, 60.0) as u32) * 1000)
    }

    fn enrollment_blocked(&self, address: IpAddr) -> bool {
        let mut failures = lock(&self.failures);
        let Some(history) = failures.get_mut(&address) else {
            return false;
        };
        while history.front().is_some_and(|at| at.elapsed() > ENROLL_WINDOW) {
            history.pop_front();
        }
        history.len() >= ENROLL_FAILURES
    }

    fn enrollment_failed(&self, address: IpAddr) {
        let mut failures = lock(&self.failures);
        if failures.len() >= MAX_TRACKED_ADDRESSES && !failures.contains_key(&address) {
            failures.retain(|_, history| {
                history.back().is_some_and(|at| at.elapsed() <= ENROLL_WINDOW)
            });
            if failures.len() >= MAX_TRACKED_ADDRESSES {
                return;
            }
        }
        failures.entry(address).or_default().push_back(Instant::now());
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub struct Hub {
    inner: Arc<Inner>,
    threads: Vec<JoinHandle<()>>,
    address: SocketAddr,
    operator_address: Option<SocketAddr>,
    api_socket: PathBuf,
}

impl fmt::Debug for Hub {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Hub").field("address", &self.address).finish_non_exhaustive()
    }
}

impl Hub {
    pub fn start(settings: HubSettings) -> Result<Self, HubError> {
        settings.validate()?;
        let alerts = Alerts::start(&settings)?;
        let export = Export::start(&settings)?;
        let ApiListen::Unix(socket) = settings.api()?;
        let authority = Authority::open(&settings.data_dir, &settings.server_names, now_ms())?;
        let store = Arc::new(Store::open(&settings.data_dir.join("hub.db"))?);
        let directory = Arc::new(StoreDirectory { store: Arc::clone(&store) });
        let endpoint = Arc::new(Endpoint::new(
            &authority.server_identity(),
            authority.ca_der(),
            Arc::clone(&directory) as Arc<dyn CredentialDirectory>,
            Role::Host,
            settings.enrollment,
            Limits::default(),
        )?);
        let listener = TcpListener::bind(settings.listen_address()?)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let operator = match settings.operator_address()? {
            Some(wanted) => {
                let endpoint = StreamEndpoint::new(
                    &authority.server_identity(),
                    authority.ca_der(),
                    directory,
                    Role::Operator,
                    ALPN_HTTP,
                )?;
                let listener = TcpListener::bind(wanted)?;
                listener.set_nonblocking(true)?;
                Some((listener, Arc::new(endpoint)))
            }
            None => None,
        };
        let operator_address =
            operator.as_ref().map(|(listener, _)| listener.local_addr()).transpose()?;
        let api = bind_api(&socket)?;
        let inner = Arc::new(Inner {
            settings,
            alerts,
            export,
            store,
            authority,
            started: Instant::now(),
            connected: Mutex::new(HashSet::new()),
            failures: Mutex::new(HashMap::new()),
            buckets: Mutex::new(HashMap::new()),
            connections: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let mut threads = Vec::new();
        let accept_inner = Arc::clone(&inner);
        threads.push(spawn("sysora-hub-accept", move || {
            accept_loop(&accept_inner, &listener, &endpoint);
        })?);
        let api_inner = Arc::clone(&inner);
        threads.push(spawn("sysora-hub-api", move || api_loop(&api_inner, &api))?);
        if let Some((listener, endpoint)) = operator {
            let operator_inner = Arc::clone(&inner);
            threads.push(spawn("sysora-hub-operator", move || {
                operator::serve(&operator_inner, &listener, &endpoint);
            })?);
        }
        info!(%address, "the Hub is listening");
        if let Some(operator_address) = operator_address {
            info!(address = %operator_address, "the operator API is listening");
        }
        Ok(Self { inner, threads, address, operator_address, api_socket: socket })
    }

    #[must_use]
    pub fn operator_address(&self) -> Option<SocketAddr> {
        self.operator_address
    }

    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    #[must_use]
    pub fn api_socket(&self) -> &PathBuf {
        &self.api_socket
    }

    #[must_use]
    pub fn pin(&self) -> Fingerprint {
        self.inner.authority.pin()
    }

    #[must_use]
    pub fn store(&self) -> Arc<Store> {
        Arc::clone(&self.inner.store)
    }

    pub fn create_token(&self, tenant: &str, name: &str) -> Result<(String, u64), HubError> {
        self.inner.create_token(&TenantId::new(tenant)?, name, Role::Host)
    }

    pub fn create_operator_token(
        &self,
        tenant: &str,
        name: &str,
    ) -> Result<(String, u64), HubError> {
        self.inner.create_token(&TenantId::new(tenant)?, name, Role::Operator)
    }

    pub fn revoke(&self, tenant: &str, host_id: &str) -> Result<usize, HubError> {
        self.inner.store.revoke_host(&TenantId::new(tenant)?, host_id)
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.api_socket);
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, HubError> {
    Ok(thread::Builder::new().name(name.to_owned()).spawn(body)?)
}

fn bind_api(path: &PathBuf) -> Result<UnixListener, HubError> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.file_type().is_socket() {
            std::fs::remove_file(path)?;
        } else {
            return Err(HubError::Config(format!("{} exists and is not a socket", path.display())));
        }
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn accept_loop(inner: &Arc<Inner>, listener: &TcpListener, endpoint: &Arc<Endpoint>) {
    let mut next_sweep = Instant::now();
    while !inner.stop.load(Ordering::SeqCst) {
        if Instant::now() >= next_sweep {
            let retention = u64::from(inner.settings.retention_days) * 86_400_000;
            let now = now_ms();
            if let Err(error) = inner.store.sweep(now.saturating_sub(retention), now) {
                warn!(%error, "the retention sweep failed");
            }
            next_sweep = Instant::now() + SWEEP_EVERY;
        }
        match listener.accept() {
            Ok((tcp, peer)) => {
                if inner.connections.load(Ordering::SeqCst) >= inner.settings.max_connections {
                    debug!(%peer, "too many connections, refusing");
                    continue;
                }
                inner.connections.fetch_add(1, Ordering::SeqCst);
                let (inner, endpoint) = (Arc::clone(inner), Arc::clone(endpoint));
                let spawned =
                    thread::Builder::new().name("sysora-hub-conn".to_owned()).spawn(move || {
                        connection(&inner, &endpoint, tcp, peer.ip());
                        inner.connections.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    warn!("cannot spawn a connection thread");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) => {
                warn!(%error, "accept failed");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

fn connection(inner: &Arc<Inner>, endpoint: &Endpoint, tcp: std::net::TcpStream, peer: IpAddr) {
    let _ = tcp.set_nonblocking(false);
    match endpoint.accept(tcp, inner.settings.io_timeout) {
        Ok(Accepted::Session(link)) => session(inner, link),
        Ok(Accepted::Enroll(link)) => enroll(inner, link, peer),
        Err(error) => debug!(%peer, %error, "a connection was refused"),
    }
}

fn error_frame(code: ErrorCode, message: &str, fatal: bool) -> Message {
    Message::Error(ErrorFrame::new(code, message, fatal))
}

fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() { "host".to_owned() } else { trimmed.to_owned() }
}

fn enroll(inner: &Arc<Inner>, mut link: ServerLink, peer: IpAddr) {
    let timeout = inner.settings.io_timeout;
    if inner.enrollment_blocked(peer) {
        let mut frame =
            ErrorFrame::new(ErrorCode::RateLimited, "too many failed enrollments", true);
        frame.retry_after_ms = 60_000;
        let _ = link.send(&Message::Error(frame));
        link.close();
        return;
    }
    let Ok(Message::EnrollRequest(request)) = link.receive(Some(timeout)) else {
        link.close();
        return;
    };
    let reply = match try_enroll(inner, &request) {
        Ok(response) => Message::EnrollResponse(response),
        Err(code) => {
            inner.enrollment_failed(peer);
            error_frame(code, "the enrollment was refused", true)
        }
    };
    let _ = link.send(&reply);
    link.close();
}

fn try_enroll(
    inner: &Inner,
    request: &sysora_protocol::EnrollRequest,
) -> Result<sysora_protocol::EnrollResponse, ErrorCode> {
    let secret: [u8; 32] =
        request.token.as_slice().try_into().map_err(|_| ErrorCode::InvalidToken)?;
    let token = EnrollmentToken::from_parts(inner.authority.pin(), secret);
    let hash = token.secret_hash();
    let transcript = enrollment_transcript(&hash, &inner.authority.pin(), &request.public_key);
    verify_signature(&request.public_key, &transcript, &request.proof)
        .map_err(|_| ErrorCode::InvalidToken)?;
    let now = now_ms();
    let row = inner
        .store
        .consume_token(&hash.to_hex(), now)
        .map_err(|_| ErrorCode::Internal)?
        .ok_or(ErrorCode::InvalidToken)?;
    let base = if request.display_name.is_empty() { &row.host_name } else { &request.display_name };
    if Role::from_name(&row.role) == Some(Role::Operator) {
        return try_enroll_operator(inner, &row.tenant, base, &request.public_key, now);
    }
    let count = inner.store.host_count(&row.tenant).map_err(|_| ErrorCode::Internal)?;
    if count >= u64::from(inner.settings.max_hosts_per_tenant) {
        return Err(ErrorCode::QuotaExceeded);
    }
    let host_id = format!("{}-{:06x}", sanitize_name(base), random_u64() & 0xFF_FFFF);
    inner.store.add_host(&row.tenant, &host_id, base, now).map_err(|_| ErrorCode::Internal)?;
    let (certificate, not_after, renew_after) =
        issue(inner, &row.tenant, &host_id, &request.public_key, now)?;
    Ok(sysora_protocol::EnrollResponse {
        certificate,
        ca_certificate: inner.authority.ca_der().as_ref().to_vec(),
        host_id,
        tenant: row.tenant.to_string(),
        not_after_ms: not_after,
        renew_after_ms: renew_after,
    })
}

fn try_enroll_operator(
    inner: &Inner,
    tenant: &TenantId,
    base: &str,
    public_key: &[u8],
    now: u64,
) -> Result<sysora_protocol::EnrollResponse, ErrorCode> {
    let count = inner.store.operator_count(tenant, now).map_err(|_| ErrorCode::Internal)?;
    if count >= MAX_OPERATORS_PER_TENANT {
        return Err(ErrorCode::QuotaExceeded);
    }
    let operator_id =
        format!("op_{}_{:06x}", sanitize_name(base).replace('-', "_"), random_u64() & 0xFF_FFFF);
    let lifetime = millis(inner.settings.operator_credential_lifetime);
    let certificate = inner
        .authority
        .issue_operator(public_key, &operator_id, tenant.as_str(), now, lifetime)
        .map_err(|_| ErrorCode::Internal)?;
    let not_after = now.saturating_add(lifetime);
    inner
        .store
        .add_operator_credential(
            &Fingerprint::of(&certificate).to_hex(),
            tenant,
            &operator_id,
            not_after,
            now,
        )
        .map_err(|_| ErrorCode::Internal)?;
    Ok(sysora_protocol::EnrollResponse {
        certificate,
        ca_certificate: inner.authority.ca_der().as_ref().to_vec(),
        host_id: operator_id,
        tenant: tenant.to_string(),
        not_after_ms: not_after,
        renew_after_ms: not_after,
    })
}

fn issue(
    inner: &Inner,
    tenant: &TenantId,
    host_id: &str,
    public_key: &[u8],
    now: u64,
) -> Result<(Vec<u8>, u64, u64), ErrorCode> {
    let lifetime = millis(inner.settings.credential_lifetime);
    let certificate = inner
        .authority
        .issue_client(public_key, host_id, now, lifetime)
        .map_err(|_| ErrorCode::Internal)?;
    let not_after = now.saturating_add(lifetime);
    let renew_after = not_after.saturating_sub(lifetime / 3);
    inner
        .store
        .add_credential(
            &Fingerprint::of(&certificate).to_hex(),
            tenant,
            host_id,
            not_after,
            renew_after,
            now,
        )
        .map_err(|_| ErrorCode::Internal)?;
    Ok((certificate, not_after, renew_after))
}

fn session(inner: &Arc<Inner>, mut link: ServerLink) {
    let Ok(Message::Hello(hello)) = link.receive(Some(inner.settings.io_timeout)) else {
        link.close();
        return;
    };
    let Some(fingerprint) = link.peer_fingerprint() else {
        link.close();
        return;
    };
    let fingerprint = fingerprint.to_hex();
    let Ok(Some(row)) = inner.store.credential(&fingerprint) else {
        link.close();
        return;
    };
    if Role::from_name(&row.role) != Some(Role::Host) {
        link.close();
        return;
    }
    let key = (row.tenant.to_string(), row.host_id.clone());
    lock(&inner.connected).insert(key.clone());
    run_session(inner, &mut link, &fingerprint, &row.tenant, &row.host_id, &hello);
    lock(&inner.connected).remove(&key);
    link.close();
}

fn credential_ok(inner: &Inner, fingerprint: &str) -> Result<(), ErrorCode> {
    match inner.store.credential(fingerprint) {
        Ok(Some(row)) if row.state == "revoked" => Err(ErrorCode::Revoked),
        Ok(Some(row)) if now_ms() >= row.valid_until_ms => Err(ErrorCode::Expired),
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(ErrorCode::Unauthenticated),
        Err(_) => Err(ErrorCode::Internal),
    }
}

fn run_session(
    inner: &Arc<Inner>,
    link: &mut ServerLink,
    fingerprint: &str,
    tenant: &TenantId,
    host_id: &str,
    hello: &sysora_protocol::Hello,
) {
    let now = now_ms();
    let remote = VersionRange { min: hello.protocol_min, max: hello.protocol_max };
    let Ok(protocol) = negotiate(VersionRange::SUPPORTED, remote) else {
        let mut frame =
            ErrorFrame::new(ErrorCode::VersionUnsupported, "no common protocol version", true);
        frame.supported_min = VersionRange::SUPPORTED.min;
        frame.supported_max = VersionRange::SUPPORTED.max;
        let _ = link.send(&Message::Error(frame));
        return;
    };
    if let Err(code) = credential_ok(inner, fingerprint) {
        let _ = link.send(&error_frame(code, "the credential is not valid", true));
        return;
    }
    let spool = json!({
        "pending_records": hello.spool.pending_records,
        "pending_bytes": hello.spool.pending_bytes,
        "dropped_records": hello.spool.dropped_records,
        "dropped_bytes": hello.spool.dropped_bytes,
        "oldest_pending_ms": hello.spool.oldest_pending_ms,
        "rejected_records": hello.spool.rejected_records,
    });
    let seen = HostSeen {
        at_ms: now,
        agent_version: hello.agent_version.clone(),
        boot_id: hello.boot_id.clone(),
        resource: serde_json::to_string(&hello.resource).unwrap_or_default(),
        spool: spool.to_string(),
        skew_ms: i64::try_from(hello.sent_at_ms)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::try_from(now).unwrap_or(i64::MAX)),
    };
    if inner.store.touch_host(tenant, host_id, &seen).is_err() {
        return;
    }
    let row = inner.store.credential(fingerprint).ok().flatten();
    let session_id = random_u64();
    let limits = Limits::default();
    let welcome = Welcome {
        protocol,
        hub_version: env!("CARGO_PKG_VERSION").to_owned(),
        session_id,
        server_time_ms: now,
        limits,
        window: 1,
        keepalive_ms: KEEPALIVE_MS,
        renew_recommended: row.is_some_and(|row| now >= row.renew_after_ms),
    };
    if link.send(&Message::Welcome(welcome)).is_err() {
        return;
    }
    let mut idle = Duration::ZERO;
    loop {
        if inner.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Err(code) = credential_ok(inner, fingerprint) {
            let _ = link.send(&error_frame(code, "the credential is no longer valid", true));
            return;
        }
        let message = match link.receive(Some(SESSION_SLICE)) {
            Ok(message) => message,
            Err(TransportError::Timeout) => {
                idle += SESSION_SLICE;
                if idle > Duration::from_millis(u64::from(KEEPALIVE_MS) * 3) {
                    return;
                }
                continue;
            }
            Err(_) => return,
        };
        idle = Duration::ZERO;
        let outcome = match message {
            Message::Batch(batch) => handle_batch(inner, link, tenant, host_id, &limits, batch),
            Message::Ping(ping) => link.send(&Message::Pong(ping)).is_ok(),
            Message::RenewRequest(request) => {
                handle_renew(inner, link, tenant, host_id, session_id, &request)
            }
            _ => false,
        };
        if !outcome {
            return;
        }
    }
}

fn handle_renew(
    inner: &Inner,
    link: &mut ServerLink,
    tenant: &TenantId,
    host_id: &str,
    session_id: u64,
    request: &sysora_protocol::RenewRequest,
) -> bool {
    let transcript = renewal_transcript(session_id, &inner.authority.pin(), &request.public_key);
    if verify_signature(&request.public_key, &transcript, &request.proof).is_err() {
        let _ = link.send(&error_frame(
            ErrorCode::Unauthenticated,
            "the renewal proof does not verify",
            true,
        ));
        return false;
    }
    let now = now_ms();
    match issue(inner, tenant, host_id, &request.public_key, now) {
        Ok((certificate, not_after, renew_after)) => {
            let keep = Fingerprint::of(&certificate).to_hex();
            let grace = now.saturating_add(millis(inner.settings.renewal_grace));
            let _ = inner.store.retire_other_credentials(tenant, host_id, &keep, grace);
            link.send(&Message::RenewResponse(sysora_protocol::RenewResponse {
                certificate,
                not_after_ms: not_after,
                renew_after_ms: renew_after,
            }))
            .is_ok()
        }
        Err(code) => {
            let _ = link.send(&error_frame(code, "the renewal failed", true));
            false
        }
    }
}

fn incident_view(payload: &[u8], at_ms: u64) -> Option<IncidentView> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    let incident = value.get("incident")?;
    let text = |name: &str| incident.get(name).and_then(Value::as_str).map(str::to_owned);
    let time = |name: &str| incident.get(name).and_then(Value::as_u64);
    Some(IncidentView {
        id: text("id")?,
        domain: text("domain")?,
        severity: text("severity")?,
        opened_ms: time("opened_at").unwrap_or(at_ms),
        updated_ms: time("updated_at").unwrap_or(at_ms),
        resolved_ms: time("resolved_at"),
    })
}

fn scalar(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) if text.chars().count() <= 64 => Value::String(text.clone()),
        Some(item @ (Value::Bool(_) | Value::Number(_))) => item.clone(),
        _ => Value::Null,
    }
}

fn omitted(object: &serde_json::Map<String, Value>) -> Value {
    let names: Vec<&str> = object
        .get("omitted")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| name.len() <= 32)
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    json!(names)
}

pub(crate) fn status_summary(payload: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    let object = value.as_object()?;
    let incidents = object.get("incidents").and_then(Value::as_array).map_or(0, Vec::len);
    Some(
        json!({
            "version": scalar(object.get("version")),
            "running": scalar(object.get("running")),
            "ticks": scalar(object.get("ticks")),
            "updated_at": scalar(object.get("updated_at")),
            "level": scalar(object.get("governor").and_then(|governor| governor.get("level"))),
            "open_incidents": incidents,
            "omitted": omitted(object),
        })
        .to_string(),
    )
}

fn convert(record: Record) -> Result<Incoming, ErrorCode> {
    let kind = record.kind;
    match kind {
        RecordKind::Finding | RecordKind::Incident => {
            if record.boot_id.is_empty() || record.seq == 0 {
                return Err(ErrorCode::Malformed);
            }
        }
        RecordKind::Status => {}
        RecordKind::CaseFile => {
            if record.id.is_empty() {
                return Err(ErrorCode::Malformed);
            }
        }
        _ => return Err(ErrorCode::Unsupported),
    }
    let incident = if kind == RecordKind::Incident {
        Some(incident_view(&record.payload, record.at_ms).ok_or(ErrorCode::Malformed)?)
    } else {
        None
    };
    let status_summary = if kind == RecordKind::Status {
        status_summary(&record.payload).ok_or(ErrorCode::Malformed)?
    } else {
        String::new()
    };
    Ok(Incoming {
        kind: kind.code(),
        boot_id: record.boot_id,
        seq: record.seq,
        at_ms: record.at_ms,
        id: record.id,
        content_type: record.content_type,
        payload: record.payload,
        incident,
        status_summary,
    })
}

fn handle_batch(
    inner: &Inner,
    link: &mut ServerLink,
    tenant: &TenantId,
    host_id: &str,
    limits: &Limits,
    batch: sysora_protocol::Batch,
) -> bool {
    let _ = limits;
    if let Err(retry_after_ms) = inner.within_rate(tenant.as_str(), host_id, batch.records.len()) {
        let ack = Ack {
            batch_id: batch.batch_id,
            outcome: Outcome::Deferred,
            retry_after_ms,
            ..Ack::default()
        };
        return link.send(&Message::Ack(ack)).is_ok();
    }
    let mut rejected = Vec::new();
    let mut valid = Vec::new();
    let mut positions = Vec::new();
    for (index, record) in batch.records.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        match convert(record) {
            Ok(incoming) => {
                positions.push(index);
                valid.push(incoming);
            }
            Err(code) => rejected.push(Rejection { index, code }),
        }
    }
    let now = now_ms();
    let quota = inner.settings.max_tenant_mb.saturating_mul(1024 * 1024);
    let verdicts = match inner.store.ingest(tenant, host_id, now, &valid, quota) {
        Ok(verdicts) => verdicts,
        Err(error) => {
            warn!(%error, "storing a batch failed");
            let ack = Ack {
                batch_id: batch.batch_id,
                outcome: Outcome::Deferred,
                retry_after_ms: 5000,
                ..Ack::default()
            };
            return link.send(&Message::Ack(ack)).is_ok();
        }
    };
    inner.alerts.observe(&inner.store, tenant, host_id, &valid, &verdicts);
    inner.export.observe(&inner.store, tenant, host_id, &valid, &verdicts);
    let (mut accepted, mut duplicates) = (0_u32, 0_u32);
    for (verdict, index) in verdicts.into_iter().zip(positions) {
        match verdict {
            Verdict::Accepted => accepted += 1,
            Verdict::Duplicate => duplicates += 1,
            Verdict::Rejected(code) => rejected.push(Rejection { index, code }),
        }
    }
    let spool = json!({
        "pending_records": batch.spool.pending_records,
        "pending_bytes": batch.spool.pending_bytes,
        "dropped_records": batch.spool.dropped_records,
        "dropped_bytes": batch.spool.dropped_bytes,
        "oldest_pending_ms": batch.spool.oldest_pending_ms,
        "rejected_records": batch.spool.rejected_records,
    });
    let _ = inner.store.touch_spool(tenant, host_id, now, &spool.to_string());
    let ack = Ack {
        batch_id: batch.batch_id,
        outcome: Outcome::Accepted,
        accepted,
        duplicates,
        rejected,
        window: 1,
        ..Ack::default()
    };
    link.send(&Message::Ack(ack)).is_ok()
}

fn api_loop(inner: &Arc<Inner>, listener: &UnixListener) {
    let own = rustix::process::getuid();
    while !inner.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let trusted = rustix::net::sockopt::socket_peercred(&stream)
                    .is_ok_and(|peer| peer.uid == own);
                let (status, body) = if trusted {
                    match http::read_request(&mut stream) {
                        Ok(request) => api::handle(inner, &request),
                        Err(error) => (400, json!({"error": error.to_string()})),
                    }
                } else {
                    (403, json!({"error": "the peer is not the Hub user"}))
                };
                let _ = http::write_response(&mut stream, status, &body);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) => {
                warn!(%error, "the API accept failed");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::status_summary;

    fn summary(value: &Value) -> Value {
        serde_json::from_str(&status_summary(value.to_string().as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn the_summary_keeps_a_few_scalar_fields_of_the_status() {
        let value = summary(&json!({
            "version": "1.2.3",
            "running": true,
            "ticks": 4,
            "updated_at": 123,
            "governor": {"level": "conserve", "reason": "x"},
            "incidents": [{}, {}],
            "omitted": ["collectors"],
            "collectors": [1, 2, 3],
        }));
        assert_eq!(
            value,
            json!({
                "version": "1.2.3",
                "running": true,
                "ticks": 4,
                "updated_at": 123,
                "level": "conserve",
                "open_incidents": 2,
                "omitted": ["collectors"],
            })
        );
    }

    #[test]
    fn missing_or_hostile_fields_become_null_and_never_grow_the_summary() {
        let long = "x".repeat(200);
        let value = summary(&json!({
            "version": long,
            "running": {"nested": true},
            "ticks": [1],
            "governor": "flat",
            "incidents": "none",
            "omitted": (0..100).map(|index| format!("field{index}")).chain([long.clone()]).collect::<Vec<_>>(),
        }));
        assert_eq!(value["version"], Value::Null);
        assert_eq!(value["running"], Value::Null);
        assert_eq!(value["ticks"], Value::Null);
        assert_eq!(value["level"], Value::Null);
        assert_eq!(value["open_incidents"], 0);
        assert_eq!(value["omitted"].as_array().unwrap().len(), 32);
    }

    #[test]
    fn anything_that_is_not_a_json_object_has_no_summary() {
        for payload in [&b""[..], b"null", b"[]", b"12", b"\"text\"", b"{", b"\xff\xfe"] {
            assert!(status_summary(payload).is_none(), "{payload:?}");
        }
        assert!(status_summary(b"{}").is_some());
    }
}
