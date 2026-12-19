use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use super::ServerCore;
use super::auth::{Auth, Caller, bearer_token};
use crate::config::{ServeSettings, is_loopback_host};
use crate::error::McpError;
use crate::http::{HttpLimits, HttpRequest, read_request, write_response};

const MCP_PATH: &str = "/mcp";

pub struct HttpServer {
    listener: TcpListener,
    core: Arc<ServerCore>,
    auth: Arc<Auth>,
    max_connections: usize,
    active: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    limits: HttpLimits,
}

impl std::fmt::Debug for HttpServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HttpServer")
            .field("address", &self.listener.local_addr().ok())
            .finish_non_exhaustive()
    }
}

fn origin_allowed(request: &HttpRequest) -> bool {
    let Some(origin) = request.headers.get("origin") else {
        return true;
    };
    let rest = origin.split_once("://").map_or(origin.as_str(), |(_, rest)| rest);
    let host = rest.split('/').next().unwrap_or("");
    let host = if host.starts_with('[') {
        host.split(']').next().map_or(host, |inner| &host[..=inner.len()])
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    is_loopback_host(host)
}

fn authorize(auth: &Auth, request: &HttpRequest) -> Result<Caller, &'static str> {
    if !auth.required() {
        return Ok(Caller::anonymous());
    }
    let header = request.headers.get("authorization").ok_or("no credentials")?;
    let token = bearer_token(header).ok_or("credentials are not a bearer token")?;
    auth.authenticate(token).ok_or("the token is not accepted")
}

fn handle_connection(stream: TcpStream, core: &ServerCore, auth: &Auth, limits: &HttpLimits) {
    let Ok((request, mut stream)) = read_request(stream, limits) else {
        return;
    };
    let respond = |stream: &mut TcpStream, status: u16, body: &[u8]| {
        let _ = write_response(stream, status, "application/json", body);
    };
    if request.path != MCP_PATH {
        respond(&mut stream, 404, b"{\"error\":\"not found\"}");
        return;
    }
    if request.method != "POST" {
        respond(&mut stream, 405, b"{\"error\":\"only POST is served\"}");
        return;
    }
    if !origin_allowed(&request) {
        core.audit_denied("unknown", "http", "origin is not a loopback host");
        respond(&mut stream, 403, b"{\"error\":\"origin not allowed\"}");
        return;
    }
    let caller = match authorize(auth, &request) {
        Ok(caller) => caller,
        Err(reason) => {
            core.audit_denied("unauthenticated", "http", reason);
            respond(&mut stream, 401, b"{\"error\":\"unauthorized\"}");
            return;
        }
    };
    match core.handle_bytes(&caller, &request.body) {
        Some(body) => respond(&mut stream, 200, &body),
        None => respond(&mut stream, 202, b""),
    }
}

impl HttpServer {
    pub fn bind(settings: &ServeSettings, core: Arc<ServerCore>) -> Result<Self, McpError> {
        settings.validate()?;
        let listener = TcpListener::bind(&settings.bind)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            core,
            auth: Arc::new(Auth::new(&settings.tokens)),
            max_connections: settings.max_connections,
            active: Arc::new(AtomicUsize::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
            limits: HttpLimits { max_body_bytes: 1024 * 1024, timeout: Duration::from_secs(10) },
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, McpError> {
        Ok(self.listener.local_addr()?)
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub fn serve(&self) {
        while !self.stop.load(Ordering::Relaxed) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if self.active.fetch_add(1, Ordering::SeqCst) >= self.max_connections {
                        self.active.fetch_sub(1, Ordering::SeqCst);
                        let mut stream = stream;
                        let _ = write_response(
                            &mut stream,
                            503,
                            "application/json",
                            b"{\"error\":\"too many connections\"}",
                        );
                        continue;
                    }
                    let core = Arc::clone(&self.core);
                    let auth = Arc::clone(&self.auth);
                    let active = Arc::clone(&self.active);
                    let limits = self.limits;
                    thread::spawn(move || {
                        handle_connection(stream, &core, &auth, &limits);
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}
