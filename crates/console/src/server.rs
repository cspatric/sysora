use std::fmt::Display;
use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysora_sdk::Client;
use tracing::{debug, info, warn};

use crate::error::ConsoleError;
use crate::gate::Gate;
use crate::http::{
    Conn, Kind, Refusal, Request, Response, host_allowed, parse_head, read_head, write_response,
};
use crate::route::{self, Miss, Route};
use crate::settings::{ConsoleSettings, Limits, Listen};
use crate::upstream::Upstream;
use crate::view;

const ACCEPT_IDLE: Duration = Duration::from_millis(10);
const ACCEPT_FAILURE: Duration = Duration::from_millis(100);
const BUSY_WRITE: Duration = Duration::from_millis(200);

#[derive(Debug)]
enum Bound {
    Tcp(TcpListener),
    Unix(UnixListener),
}

#[derive(Debug)]
struct Shared {
    upstream: Upstream,
    limits: Limits,
    gate: Arc<Gate>,
    stop: AtomicBool,
    tcp: Option<SocketAddr>,
}

#[derive(Debug)]
pub struct Console {
    shared: Arc<Shared>,
    acceptor: Option<JoinHandle<()>>,
    address: Option<SocketAddr>,
    socket: Option<PathBuf>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

fn listen_error(address: &dyn Display, source: io::Error) -> ConsoleError {
    ConsoleError::Listen { address: address.to_string(), source }
}

fn prepare_directory(path: &Path) -> Result<(), ConsoleError> {
    let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
        return Ok(());
    };
    match fs::metadata(parent) {
        Ok(metadata) => {
            let own = rustix::process::getuid().as_raw();
            if !metadata.is_dir() || metadata.uid() != own || metadata.mode() & 0o077 != 0 {
                return Err(ConsoleError::Config(format!(
                    "the directory {} must belong to the user who runs the Console and be closed to everyone else (mode 0700)",
                    parent.display()
                )));
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|error| listen_error(&parent.display(), error)),
        Err(error) => Err(listen_error(&parent.display(), error)),
    }
}

fn bind_unix(path: &Path) -> Result<UnixListener, ConsoleError> {
    prepare_directory(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err(ConsoleError::Config(format!(
                    "another process is already listening on {}",
                    path.display()
                )));
            }
            fs::remove_file(path).map_err(|error| listen_error(&path.display(), error))?;
        }
        Ok(_) => {
            return Err(ConsoleError::Config(format!(
                "{} exists and is not a socket",
                path.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(listen_error(&path.display(), error)),
    }
    let listener =
        UnixListener::bind(path).map_err(|error| listen_error(&path.display(), error))?;
    fs::set_permissions(path, Permissions::from_mode(0o600))
        .map_err(|error| listen_error(&path.display(), error))?;
    listener.set_nonblocking(true).map_err(|error| listen_error(&path.display(), error))?;
    Ok(listener)
}

impl Bound {
    fn accept(&self) -> io::Result<Option<Conn>> {
        let accepted = match self {
            Self::Tcp(listener) => listener.accept().map(|(stream, _)| {
                let _ = stream.set_nodelay(true);
                (Conn::Tcp(stream), None)
            }),
            Self::Unix(listener) => listener.accept().map(|(stream, _)| {
                let trusted = rustix::net::sockopt::socket_peercred(&stream)
                    .is_ok_and(|peer| peer.uid == rustix::process::getuid());
                (Conn::Unix(stream), Some(trusted))
            }),
        };
        match accepted {
            Ok((conn, Some(false))) => {
                debug!("a peer of another user was refused on the Unix socket");
                drop(conn);
                Ok(None)
            }
            Ok((conn, _)) => {
                let blocking = match &conn {
                    Conn::Tcp(stream) => stream.set_nonblocking(false),
                    Conn::Unix(stream) => stream.set_nonblocking(false),
                };
                blocking?;
                Ok(Some(conn))
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn error_response(status: u16) -> Response {
    Response {
        status,
        kind: Kind::Html,
        body: view::error_page(status, now_ms()).into_bytes(),
        timing: None,
    }
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn handle(request: &Request, shared: &Shared) -> Response {
    if let Some(bound) = shared.tcp
        && !request.host.as_deref().is_some_and(|host| host_allowed(host, bound))
    {
        return error_response(421);
    }
    let route = match route::parse(&request.path, &request.query) {
        Ok(route) => route,
        Err(Miss::NotFound) => return error_response(404),
        Err(Miss::BadRequest) => return error_response(400),
    };
    if route == Route::Health {
        return Response { status: 200, kind: Kind::Text, body: b"ok\n".to_vec(), timing: None };
    }
    let output = view::respond(&route, &shared.upstream, &shared.limits, now_ms());
    Response {
        status: output.status,
        kind: Kind::Html,
        body: output.html.into_bytes(),
        timing: Some(format!(
            "hub;dur={:.1}, render;dur={:.1}",
            millis(output.hub),
            millis(output.render)
        )),
    }
}

fn serve_connection(mut conn: Conn, shared: &Shared) {
    let deadline = Instant::now() + shared.limits.request_timeout;
    let head = read_head(&mut conn, shared.limits.max_head_bytes, deadline);
    let response = match head.and_then(|head| parse_head(&head)) {
        Err(Refusal::Closed) => return,
        Err(refusal) => error_response(refusal.status()),
        Ok(request) => handle(&request, shared),
    };
    debug!(status = response.status, "answered a request");
    let _ = write_response(&mut conn, &response, shared.limits.request_timeout);
}

fn dispatch(mut conn: Conn, shared: &Arc<Shared>) {
    let Some(permit) = shared.gate.enter(conn.peer_ip()) else {
        debug!("too many connections, refusing one");
        let busy = Response {
            status: 503,
            kind: Kind::Text,
            body: b"the Console has too many connections, try again shortly\n".to_vec(),
            timing: None,
        };
        let _ = write_response(&mut conn, &busy, BUSY_WRITE);
        return;
    };
    let shared = Arc::clone(shared);
    let spawned = thread::Builder::new().name("sysora-console-conn".to_owned()).spawn(move || {
        let _permit = permit;
        serve_connection(conn, &shared);
    });
    if spawned.is_err() {
        warn!("cannot start a thread for a connection");
    }
}

fn accept_loop(bound: &Bound, shared: &Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        match bound.accept() {
            Ok(Some(conn)) => dispatch(conn, shared),
            Ok(None) => thread::sleep(ACCEPT_IDLE),
            Err(error) => {
                debug!(%error, "accept failed");
                thread::sleep(ACCEPT_FAILURE);
            }
        }
    }
}

impl Console {
    pub fn start(client: &Client, settings: &ConsoleSettings) -> Result<Self, ConsoleError> {
        settings.validate()?;
        let upstream = Upstream::new(client, &settings.limits)?;
        let (bound, address, socket) = match &settings.listen {
            Listen::Loopback(address) => {
                let listener =
                    TcpListener::bind(address).map_err(|error| listen_error(address, error))?;
                listener.set_nonblocking(true).map_err(|error| listen_error(address, error))?;
                let local = listener.local_addr().map_err(|error| listen_error(address, error))?;
                (Bound::Tcp(listener), Some(local), None)
            }
            Listen::Unix(path) => (Bound::Unix(bind_unix(path)?), None, Some(path.clone())),
        };
        let shared = Arc::new(Shared {
            upstream,
            limits: settings.limits,
            gate: Gate::new(settings.limits.max_connections, settings.limits.max_per_address),
            stop: AtomicBool::new(false),
            tcp: address,
        });
        let worker = Arc::clone(&shared);
        let acceptor = thread::Builder::new()
            .name("sysora-console-accept".to_owned())
            .spawn(move || accept_loop(&bound, &worker))
            .map_err(|error| listen_error(&settings.listen, error))?;
        info!(listen = %settings.listen, "the Console is listening");
        Ok(Self { shared, acceptor: Some(acceptor), address, socket })
    }

    #[must_use]
    pub fn local_address(&self) -> Option<SocketAddr> {
        self.address
    }

    #[must_use]
    pub fn socket_path(&self) -> Option<&Path> {
        self.socket.as_deref()
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(acceptor) = self.acceptor.take() {
            let _ = acceptor.join();
        }
        if let Some(path) = &self.socket {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.stop();
    }
}
