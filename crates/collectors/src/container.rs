use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Reason, ReasonCode};
use thiserror::Error;

const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 128;
const ID_LENGTH: usize = 64;
const READ_CHUNK_BYTES: usize = 16 * 1024;
const REQUEST: &[u8] =
    b"GET /containers/json HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n";
const HEADER_END: &[u8] = b"\r\n\r\n";
const ID_PREFIXES: [&str; 2] = ["docker-", "libpod-"];
const SCOPE_SUFFIX: &str = ".scope";

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContainerNamesSettings {
    pub enabled: bool,
    pub socket: PathBuf,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub timeout: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub retry: Duration,
}

impl Default for ContainerNamesSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            socket: PathBuf::from("/var/run/docker.sock"),
            timeout: Duration::from_millis(500),
            retry: Duration::from_secs(30),
        }
    }
}

fn is_container_id(text: &str) -> bool {
    text.len() == ID_LENGTH && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn container_id(label: &str) -> Option<&str> {
    let component = label.trim_end_matches('/').rsplit('/').next()?;
    let stem = component.strip_suffix(SCOPE_SUFFIX).unwrap_or(component);
    let id = ID_PREFIXES.iter().find_map(|prefix| stem.strip_prefix(prefix)).unwrap_or(stem);
    is_container_id(id).then_some(id)
}

fn is_valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else { return false };
    name.len() <= MAX_NAME_BYTES
        && first.is_ascii_alphanumeric()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn pick_name(names: &[String]) -> Option<&str> {
    names.iter().map(|name| name.strip_prefix('/').unwrap_or(name)).find(|name| is_valid_name(name))
}

#[derive(Debug, Error)]
enum LookupError {
    #[error("the socket does not exist")]
    Missing,
    #[error("nothing is listening on the socket")]
    Refused,
    #[error("permission denied")]
    Denied,
    #[error("no answer within {} ms", .0.as_millis())]
    TimedOut(Duration),
    #[error("the previous lookup has not returned for {} s", .0.as_secs())]
    Stuck(Duration),
    #[error("{0}")]
    Io(io::Error),
    #[error("cannot start the lookup thread: {0}")]
    Spawn(io::Error),
    #[error("the lookup ended without an answer")]
    Lost,
    #[error("the runtime answered with HTTP status {0}")]
    Status(u16),
    #[error("the answer is malformed: {0}")]
    Malformed(String),
    #[error("the answer is larger than {0} bytes")]
    TooLarge(usize),
}

impl LookupError {
    fn code(&self) -> ReasonCode {
        match self {
            Self::Missing | Self::Refused => ReasonCode::NotPresent,
            Self::Denied => ReasonCode::PermissionDenied,
            Self::TimedOut(_) | Self::Stuck(_) => ReasonCode::DeadlineExceeded,
            Self::Io(_) | Self::Spawn(_) | Self::Lost => ReasonCode::Faulted,
            Self::Status(_) | Self::Malformed(_) | Self::TooLarge(_) => ReasonCode::Malformed,
        }
    }

    fn connecting(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            io::ErrorKind::ConnectionRefused => Self::Refused,
            io::ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::Io(error),
        }
    }

    fn transferring(error: io::Error, timeout: Duration) -> Self {
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Self::TimedOut(timeout),
            _ => Self::Io(error),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Named {
    id: String,
    name: String,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "Id")]
    id: String,
    #[serde(default, rename = "Names")]
    names: Vec<String>,
}

fn parse_status(line: &str) -> Result<u16, LookupError> {
    let mut fields = line.split_whitespace();
    let version = fields.next().unwrap_or_default();
    match fields.next().and_then(|code| code.parse::<u16>().ok()) {
        Some(status) if version.starts_with("HTTP/1.") => Ok(status),
        _ => Err(LookupError::Malformed("the first line is not an HTTP status line".to_owned())),
    }
}

fn parse_answer(answer: &[u8]) -> Result<Vec<Named>, LookupError> {
    let split = answer
        .windows(HEADER_END.len())
        .position(|window| window == HEADER_END)
        .ok_or_else(|| LookupError::Malformed("the headers do not end".to_owned()))?;
    let (head, rest) = answer.split_at(split);
    let body = rest.get(HEADER_END.len()..).unwrap_or_default();
    let head = String::from_utf8_lossy(head);
    let status = parse_status(head.lines().next().unwrap_or_default())?;
    if status != 200 {
        return Err(LookupError::Status(status));
    }
    let listed: Vec<Listed> = serde_json::from_slice(body).map_err(|error| {
        LookupError::Malformed(format!("the body is not the expected JSON: {error}"))
    })?;
    Ok(listed
        .into_iter()
        .filter_map(|entry| {
            let name = pick_name(&entry.names)?.to_owned();
            Some(Named { id: entry.id, name })
        })
        .collect())
}

fn time_left(deadline: Option<Instant>, timeout: Duration) -> Result<Duration, LookupError> {
    let left = deadline.map_or(timeout, |at| at.saturating_duration_since(Instant::now()));
    if left.is_zero() { Err(LookupError::TimedOut(timeout)) } else { Ok(left) }
}

fn exchange(socket: &Path, timeout: Duration) -> Result<Vec<u8>, LookupError> {
    let deadline = Instant::now().checked_add(timeout);
    let mut stream = UnixStream::connect(socket).map_err(LookupError::connecting)?;
    stream.set_write_timeout(Some(time_left(deadline, timeout)?)).map_err(LookupError::Io)?;
    stream.write_all(REQUEST).map_err(|error| LookupError::transferring(error, timeout))?;
    let mut answer = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        stream.set_read_timeout(Some(time_left(deadline, timeout)?)).map_err(LookupError::Io)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(answer),
            Ok(read) => {
                answer.extend_from_slice(chunk.get(..read).unwrap_or_default());
                if answer.len() > MAX_ANSWER_BYTES {
                    return Err(LookupError::TooLarge(MAX_ANSWER_BYTES));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(LookupError::transferring(error, timeout)),
        }
    }
}

fn list_containers(socket: &Path, timeout: Duration) -> Result<Vec<Named>, LookupError> {
    parse_answer(&exchange(socket, timeout)?)
}

type Fetch = Arc<dyn Fn(&Path, Duration) -> Result<Vec<Named>, LookupError> + Send + Sync>;

struct Pending {
    receiver: Receiver<Result<Vec<Named>, LookupError>>,
    started: Instant,
}

pub(crate) struct ContainerNames {
    settings: ContainerNamesSettings,
    fetch: Fetch,
    cache: HashMap<String, String>,
    last_attempt: Option<Duration>,
    pending: Option<Pending>,
    failure: Option<Reason>,
}

impl fmt::Debug for ContainerNames {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContainerNames")
            .field("settings", &self.settings)
            .field("cached", &self.cache.len())
            .field("lookup_running", &self.pending.is_some())
            .finish_non_exhaustive()
    }
}

impl ContainerNames {
    pub(crate) fn new(settings: ContainerNamesSettings) -> Self {
        Self::with_fetch(settings, Arc::new(list_containers))
    }

    fn with_fetch(settings: ContainerNamesSettings, fetch: Fetch) -> Self {
        Self {
            settings,
            fetch,
            cache: HashMap::new(),
            last_attempt: None,
            pending: None,
            failure: None,
        }
    }

    pub(crate) fn name_of(&self, label: &str) -> Option<&str> {
        self.cache.get(container_id(label)?).map(String::as_str)
    }

    pub(crate) fn refresh<'a>(
        &mut self,
        elapsed: Duration,
        labels: impl IntoIterator<Item = &'a str>,
    ) -> Option<Reason> {
        let wanted: HashSet<&str> = labels.into_iter().filter_map(container_id).collect();
        self.cache.retain(|id, _| wanted.contains(id.as_str()));
        if let Some(pending) = self.pending.take() {
            match pending.receiver.try_recv() {
                Err(TryRecvError::Empty) => {
                    let stuck = LookupError::Stuck(pending.started.elapsed());
                    let reason = self.describe(&stuck);
                    self.pending = Some(pending);
                    return self.has_unnamed(&wanted).then_some(reason);
                }
                Ok(answer) => self.absorb(answer, &wanted),
                Err(TryRecvError::Disconnected) => self.fail(&LookupError::Lost),
            }
        }
        if self.has_unnamed(&wanted) && self.is_due(elapsed) {
            self.last_attempt = Some(elapsed);
            self.look_up(&wanted);
        }
        self.failure.clone().filter(|_| self.has_unnamed(&wanted))
    }

    fn has_unnamed(&self, wanted: &HashSet<&str>) -> bool {
        wanted.iter().any(|id| !self.cache.contains_key(*id))
    }

    fn is_due(&self, elapsed: Duration) -> bool {
        self.last_attempt
            .is_none_or(|attempt| elapsed.saturating_sub(attempt) >= self.settings.retry)
    }

    fn describe(&self, error: &LookupError) -> Reason {
        let detail = format!("container names on {}: {error}", self.settings.socket.display());
        Reason::new(error.code(), detail)
    }

    fn fail(&mut self, error: &LookupError) {
        self.failure = Some(self.describe(error));
    }

    fn absorb(&mut self, answer: Result<Vec<Named>, LookupError>, wanted: &HashSet<&str>) {
        match answer {
            Ok(listed) => {
                self.failure = None;
                for named in listed.into_iter().filter(|named| wanted.contains(named.id.as_str())) {
                    self.cache.insert(named.id, named.name);
                }
            }
            Err(error) => self.fail(&error),
        }
    }

    fn look_up(&mut self, wanted: &HashSet<&str>) {
        let (sender, receiver) = mpsc::channel();
        let fetch = Arc::clone(&self.fetch);
        let socket = self.settings.socket.clone();
        let timeout = self.settings.timeout;
        let started = Instant::now();
        let spawned =
            thread::Builder::new().name("sysora-container-names".to_owned()).spawn(move || {
                let _ = sender.send(fetch(&socket, timeout));
            });
        if let Err(error) = spawned {
            self.fail(&LookupError::Spawn(error));
            return;
        }
        match receiver.recv_timeout(timeout) {
            Ok(answer) => self.absorb(answer, wanted),
            Err(RecvTimeoutError::Timeout) => {
                self.fail(&LookupError::TimedOut(timeout));
                self.pending = Some(Pending { receiver, started });
            }
            Err(RecvTimeoutError::Disconnected) => self.fail(&LookupError::Lost),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use sysora_telemetry::{Reason, ReasonCode};

    use super::{
        ContainerNames, ContainerNamesSettings, Fetch, MAX_ANSWER_BYTES, Named, container_id,
        is_valid_name, pick_name,
    };
    use crate::testing::{FakeRuntime, Reply, answer, listing};

    const REQUEST: &[u8] =
        b"GET /containers/json HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n";

    fn id(digit: char) -> String {
        digit.to_string().repeat(64)
    }

    fn label(id: &str) -> String {
        format!("system.slice/docker-{id}.scope")
    }

    fn settings(socket: &Path) -> ContainerNamesSettings {
        ContainerNamesSettings {
            enabled: true,
            socket: socket.to_path_buf(),
            timeout: Duration::from_millis(400),
            retry: Duration::from_secs(30),
        }
    }

    fn refresh(names: &mut ContainerNames, seconds: u64, labels: &[String]) -> Option<Reason> {
        names.refresh(Duration::from_secs(seconds), labels.iter().map(String::as_str))
    }

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn an_id_comes_from_the_last_component_of_the_label() {
        let hex = "0123456789abcdef".repeat(4);
        let upper = hex.to_uppercase();
        let table = [
            (format!("system.slice/docker-{hex}.scope"), true),
            (format!("docker-{hex}.scope"), true),
            (format!("/system.slice/docker-{hex}.scope"), true),
            (format!("system.slice/docker-{hex}.scope/"), true),
            (format!("machine.slice/libpod-{hex}.scope"), true),
            (format!("docker/{hex}"), true),
            (hex.clone(), true),
            (format!("system.slice/docker-{hex}"), true),
            (format!("system.slice/{hex}.scope"), true),
            (format!("system.slice/cri-containerd-{hex}.scope"), false),
            (format!("kubepods.slice/kubepods-pod1.slice/cri-o-{hex}.scope"), false),
            (format!("machine.slice/libpod-{hex}.scope/container"), false),
            (format!("system.slice/docker-{hex}.scope/extra"), false),
            (format!("system.slice/docker-{hex}.service"), false),
            (format!("docker-docker-{hex}.scope"), false),
            (format!("docker-{upper}.scope"), false),
            (format!("docker-{}.scope", &hex[1..]), false),
            (format!("docker-{hex}0.scope"), false),
            (format!("docker-{}g.scope", &hex[1..]), false),
            ("container".to_owned(), false),
            ("self".to_owned(), false),
            ("root".to_owned(), false),
            ("system.slice/docker.service".to_owned(), false),
            (String::new(), false),
            ("/".to_owned(), false),
        ];
        for (text, found) in table {
            let expected = found.then_some(hex.as_str());
            assert_eq!(container_id(&text), expected, "{text}");
        }
    }

    #[test]
    fn only_conservative_names_are_accepted() {
        let longest = format!("a{}", "b".repeat(127));
        let too_long = format!("a{}", "b".repeat(128));
        for name in ["web", "Web_1", "a", "0day", "db-1.replica", "a.b_c-d", longest.as_str()] {
            assert!(is_valid_name(name), "{name}");
        }
        let refused = [
            "",
            "-web",
            "_web",
            ".web",
            "we b",
            "web\n",
            "web/db",
            "w\u{e9}b",
            "web;rm",
            "web$(x)",
            "web`x`",
            "<b>",
            "web\u{0}",
            too_long.as_str(),
        ];
        for name in refused {
            assert!(!is_valid_name(name), "{name:?}");
        }
    }

    #[test]
    fn one_leading_slash_is_stripped_and_names_with_a_path_are_skipped() {
        assert_eq!(pick_name(&list(&["/web"])), Some("web"));
        assert_eq!(pick_name(&list(&["web"])), Some("web"));
        assert_eq!(pick_name(&list(&["/web/db", "/db"])), Some("db"));
        assert_eq!(pick_name(&list(&["/app/web"])), None);
        assert_eq!(pick_name(&list(&["//web"])), None);
        assert_eq!(pick_name(&list(&["/bad name", "/good"])), Some("good"));
        assert_eq!(pick_name(&list(&[])), None);
    }

    #[test]
    fn docker_names_come_from_one_get_request() {
        let (web, db) = (id('a'), id('b'));
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"]), (&db, &["/db", "/web/db"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&web), label(&db)];
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(names.name_of(&labels[0]), Some("web"));
        assert_eq!(names.name_of(&labels[1]), Some("db"));
        assert_eq!(runtime.requests(), [REQUEST.to_vec()]);
    }

    #[test]
    fn podman_names_have_no_leading_slash() {
        let web = id('c');
        let runtime = FakeRuntime::start(listing(&[(&web, &["web"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [format!("machine.slice/libpod-{web}.scope")];
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(names.name_of(&labels[0]), Some("web"));
    }

    #[test]
    fn a_container_the_runtime_does_not_list_stays_unnamed_without_a_note() {
        let (web, other) = (id('a'), id('b'));
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&web), label(&other)];
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(names.name_of(&labels[0]), Some("web"));
        assert_eq!(names.name_of(&labels[1]), None);
    }

    #[test]
    fn invalid_names_are_ignored() {
        let (spaced, shell, aliased, good) = (id('1'), id('2'), id('3'), id('4'));
        let runtime = FakeRuntime::start(listing(&[
            (&spaced, &["/has space"]),
            (&shell, &["/$(reboot)", "/a;b"]),
            (&aliased, &["/-bad", "/fine"]),
            (&good, &["/ok"]),
        ]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&spaced), label(&shell), label(&aliased), label(&good)];
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(names.name_of(&labels[0]), None);
        assert_eq!(names.name_of(&labels[1]), None);
        assert_eq!(names.name_of(&labels[2]), Some("fine"));
        assert_eq!(names.name_of(&labels[3]), Some("ok"));
    }

    #[test]
    fn a_long_answer_is_read_to_its_end() {
        let ids: Vec<String> = (0..600).map(|index| format!("{index:064x}")).collect();
        let slashed: Vec<[String; 1]> = (0..600).map(|index| [format!("/c{index}")]).collect();
        let plain: Vec<[&str; 1]> = slashed.iter().map(|name| [name[0].as_str()]).collect();
        let entries: Vec<(&str, &[&str])> =
            ids.iter().zip(&plain).map(|(id, name)| (id.as_str(), name.as_slice())).collect();
        let runtime = FakeRuntime::start(listing(&entries));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&ids[0]), label(&ids[599])];
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(names.name_of(&labels[0]), Some("c0"));
        assert_eq!(names.name_of(&labels[1]), Some("c599"));
    }

    #[test]
    fn answers_that_are_not_a_container_list_are_malformed() {
        let cases = [
            ("a 404 status", answer(404, "{\"message\":\"page not found\"}"), "HTTP status 404"),
            ("a 500 status", answer(500, ""), "HTTP status 500"),
            ("invalid JSON", answer(200, "not json"), "not the expected JSON"),
            ("truncated JSON", answer(200, "[{\"Id\":\""), "not the expected JSON"),
            ("an object", answer(200, "{}"), "not the expected JSON"),
            ("an entry without an id", answer(200, "[{\"Names\":[\"/a\"]}]"), "not the expected"),
            ("no HTTP at all", Reply::Raw(b"garbage".to_vec()), "headers do not end"),
            (
                "headers that never end",
                Reply::Raw(b"HTTP/1.0 200 OK\r\nContent-Type: x\r\n".to_vec()),
                "headers do not end",
            ),
            (
                "a status line that is not HTTP",
                Reply::Raw(b"SMTP 200 OK\r\n\r\n[]".to_vec()),
                "not an HTTP status line",
            ),
        ];
        for (what, reply, detail) in cases {
            let runtime = FakeRuntime::start(reply);
            let mut names = ContainerNames::new(settings(&runtime.socket()));
            let labels = [label(&id('a'))];
            let reason = refresh(&mut names, 0, &labels).unwrap_or_else(|| panic!("{what}"));
            assert_eq!(reason.code, ReasonCode::Malformed, "{what}: {reason}");
            assert!(reason.detail.starts_with("container names on "), "{what}: {reason}");
            assert!(reason.detail.contains(detail), "{what}: {reason}");
            assert_eq!(names.name_of(&labels[0]), None, "{what}");
        }
    }

    #[test]
    fn an_answer_over_the_cap_is_malformed() {
        let mut bytes = b"HTTP/1.0 200 OK\r\n\r\n[".to_vec();
        bytes.resize(MAX_ANSWER_BYTES + 1024, b' ');
        let runtime = FakeRuntime::start(Reply::Raw(bytes));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&id('a'))];
        let reason = refresh(&mut names, 0, &labels).unwrap();
        assert_eq!(reason.code, ReasonCode::Malformed);
        assert!(reason.detail.contains("larger than 4194304 bytes"), "{reason}");
    }

    #[test]
    fn a_server_that_never_answers_ends_the_lookup_at_the_deadline() {
        let runtime = FakeRuntime::start(Reply::Silent);
        let socket = runtime.socket();
        let timeout = Duration::from_millis(150);
        let mut names =
            ContainerNames::new(ContainerNamesSettings { timeout, ..settings(&socket) });
        let labels = [label(&id('a'))];
        let started = Instant::now();
        let reason = refresh(&mut names, 0, &labels).unwrap();
        let took = started.elapsed();
        assert_eq!(reason.code, ReasonCode::DeadlineExceeded);
        assert!(reason.detail.contains("no answer within 150 ms"), "{reason}");
        assert!(took >= Duration::from_millis(100), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert_eq!(names.name_of(&labels[0]), None);
        thread::sleep(Duration::from_millis(300));
        let again = refresh(&mut names, 1, &labels).unwrap();
        assert_eq!(again.code, ReasonCode::DeadlineExceeded);
        assert_eq!(runtime.accepted(), 1);
    }

    #[test]
    fn a_missing_socket_is_not_present() {
        let dir = tempfile::tempdir().unwrap();
        let mut names = ContainerNames::new(settings(&dir.path().join("docker.sock")));
        let reason = refresh(&mut names, 0, &[label(&id('a'))]).unwrap();
        assert_eq!(reason.code, ReasonCode::NotPresent);
        assert!(reason.detail.ends_with("the socket does not exist"), "{reason}");
    }

    #[test]
    fn a_socket_with_nothing_listening_is_not_present() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("docker.sock");
        drop(UnixListener::bind(&socket).unwrap());
        let mut names = ContainerNames::new(settings(&socket));
        let reason = refresh(&mut names, 0, &[label(&id('a'))]).unwrap();
        assert_eq!(reason.code, ReasonCode::NotPresent);
        assert!(reason.detail.ends_with("nothing is listening on the socket"), "{reason}");
    }

    #[test]
    fn a_socket_the_user_may_not_open_is_denied() {
        let runtime = FakeRuntime::start(listing(&[]));
        let socket = runtime.socket();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o000)).unwrap();
        if UnixStream::connect(&socket).is_ok() {
            return;
        }
        let mut names = ContainerNames::new(settings(&socket));
        let reason = refresh(&mut names, 0, &[label(&id('a'))]).unwrap();
        assert_eq!(reason.code, ReasonCode::PermissionDenied);
        assert!(reason.detail.ends_with("permission denied"), "{reason}");
    }

    #[test]
    fn names_are_cached_and_later_rounds_make_no_connection() {
        let web = id('a');
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&web)];
        for seconds in [0, 10, 600, 6000] {
            assert_eq!(refresh(&mut names, seconds, &labels), None);
            assert_eq!(names.name_of(&labels[0]), Some("web"));
        }
        assert_eq!(runtime.accepted(), 1);
    }

    #[test]
    fn an_unnamed_container_is_looked_up_again_only_after_the_retry_interval() {
        let (web, other) = (id('a'), id('b'));
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&web), label(&other)];
        let attempts = [(0, 1), (10, 1), (29, 1), (30, 2), (45, 2), (59, 2), (60, 3)];
        for (seconds, accepted) in attempts {
            assert_eq!(refresh(&mut names, seconds, &labels), None);
            assert_eq!(runtime.accepted(), accepted, "at {seconds} s");
        }
    }

    #[test]
    fn names_of_containers_that_left_are_forgotten() {
        let (web, db) = (id('a'), id('b'));
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"]), (&db, &["/db"])]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let both = [label(&web), label(&db)];
        refresh(&mut names, 0, &both);
        assert_eq!(names.cache.len(), 2);
        refresh(&mut names, 1, &both[..1]);
        assert_eq!(names.name_of(&both[1]), None);
        assert_eq!(names.cache.len(), 1);
        assert_eq!(runtime.accepted(), 1);
        refresh(&mut names, 100, &both);
        assert_eq!(names.name_of(&both[1]), Some("db"));
        assert_eq!(runtime.accepted(), 2);
    }

    #[test]
    fn scopes_that_are_not_containers_cause_no_lookup() {
        let runtime = FakeRuntime::start(listing(&[]));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = list(&["self", "root", "system.slice/ssh.service", "docker/container"]);
        assert_eq!(refresh(&mut names, 0, &labels), None);
        assert_eq!(runtime.accepted(), 0);
    }

    #[test]
    fn a_failure_is_repeated_until_a_later_lookup_succeeds() {
        let web = id('a');
        let runtime = FakeRuntime::start(answer(500, ""));
        let mut names = ContainerNames::new(settings(&runtime.socket()));
        let labels = [label(&web)];
        let first = refresh(&mut names, 0, &labels).unwrap();
        assert_eq!(first.code, ReasonCode::Malformed);
        assert_eq!(refresh(&mut names, 10, &labels), Some(first));
        assert_eq!(runtime.accepted(), 1);
        runtime.reply(listing(&[(&web, &["/web"])]));
        assert_eq!(refresh(&mut names, 30, &labels), None);
        assert_eq!(names.name_of(&labels[0]), Some("web"));
        assert_eq!(runtime.accepted(), 2);
        assert_eq!(refresh(&mut names, 31, &labels), None);
    }

    #[test]
    fn a_lookup_that_outlives_its_deadline_is_never_started_twice() {
        let web = id('a');
        let calls = Arc::new(AtomicUsize::new(0));
        let (release, hold) = mpsc::channel::<()>();
        let hold = Mutex::new(hold);
        let fetch: Fetch = {
            let calls = Arc::clone(&calls);
            let web = web.clone();
            Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                let _ = hold.lock().unwrap().recv();
                Ok(vec![Named { id: web.clone(), name: "web".to_owned() }])
            })
        };
        let tuned = ContainerNamesSettings {
            timeout: Duration::from_millis(50),
            retry: Duration::ZERO,
            ..ContainerNamesSettings::default()
        };
        let mut names = ContainerNames::with_fetch(tuned, fetch);
        let labels = [label(&web)];

        let first = refresh(&mut names, 0, &labels).unwrap();
        assert_eq!(first.code, ReasonCode::DeadlineExceeded);
        let second = refresh(&mut names, 10, &labels).unwrap();
        assert_eq!(second.code, ReasonCode::DeadlineExceeded);
        assert!(second.detail.contains("has not returned"), "{second}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        release.send(()).unwrap();
        let mut resolved = false;
        for round in 2..300 {
            thread::sleep(Duration::from_millis(10));
            if refresh(&mut names, round * 10, &labels).is_none()
                && names.name_of(&labels[0]).is_some()
            {
                resolved = true;
                break;
            }
        }
        assert!(resolved, "the late answer was never used");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_defaults_are_off_and_match_the_documented_values() {
        let settings = ContainerNamesSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.socket, Path::new("/var/run/docker.sock"));
        assert_eq!(settings.timeout, Duration::from_millis(500));
        assert_eq!(settings.retry, Duration::from_secs(30));
    }

    #[test]
    fn settings_are_partly_configurable_strict_and_round_trip() {
        let parsed: ContainerNamesSettings = toml::from_str(
            "enabled = true\nsocket = \"/run/podman/podman.sock\"\ntimeout = \"250ms\"\nretry = \"1m\"",
        )
        .unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.socket, Path::new("/run/podman/podman.sock"));
        assert_eq!(parsed.timeout, Duration::from_millis(250));
        assert_eq!(parsed.retry, Duration::from_secs(60));
        let partial: ContainerNamesSettings = toml::from_str("enabled = true").unwrap();
        assert_eq!(partial.timeout, Duration::from_millis(500));
        assert!(toml::from_str::<ContainerNamesSettings>("sockets = \"x\"").is_err());
        assert!(toml::from_str::<ContainerNamesSettings>("timeout = 500").is_err());
        let text = toml::to_string(&parsed).unwrap();
        assert_eq!(toml::from_str::<ContainerNamesSettings>(&text).unwrap(), parsed);
    }
}
