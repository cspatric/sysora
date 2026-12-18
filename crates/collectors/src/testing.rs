use std::collections::BTreeSet;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use sysora_host::HostPaths;
use sysora_telemetry::{
    CapabilityState, GapReason, Metric, MetricKind, Reason, Sample, Timestamp, Unit,
};
use tempfile::TempDir;

use crate::{CollectContext, Note};

pub(crate) struct FakeHost {
    dir: TempDir,
    paths: HostPaths,
}

impl FakeHost {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = HostPaths::under(dir.path());
        Self { dir, paths }
    }

    pub(crate) fn paths(&self) -> &HostPaths {
        &self.paths
    }

    pub(crate) fn context(&self, seconds: u64) -> CollectContext<'_> {
        self.context_at(seconds, seconds)
    }

    pub(crate) fn context_at(&self, wall_seconds: u64, elapsed_seconds: u64) -> CollectContext<'_> {
        CollectContext::new(&self.paths, Timestamp::from_unix_millis(wall_seconds * 1_000))
            .elapsed(Duration::from_secs(elapsed_seconds))
    }

    pub(crate) fn proc(&self, relative: &str, content: &str) -> &Self {
        write(&self.paths.proc_path(relative), content);
        self
    }

    pub(crate) fn sys(&self, relative: &str, content: &str) -> &Self {
        write(&self.paths.sys_path(relative), content);
        self
    }

    pub(crate) fn sys_dir(&self, relative: &str) -> &Self {
        fs::create_dir_all(self.paths.sys_path(relative)).unwrap();
        self
    }

    pub(crate) fn deny_proc(&self, relative: &str) -> bool {
        deny(&self.paths.proc_path(relative))
    }

    pub(crate) fn deny_sys(&self, relative: &str) -> bool {
        deny(&self.paths.sys_path(relative))
    }

    pub(crate) fn root_dir(&self, relative: &str) -> &Self {
        fs::create_dir_all(self.dir.path().join(relative)).unwrap();
        self
    }
}

fn deny(path: &Path) -> bool {
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    fs::File::open(path).is_err()
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

pub(crate) fn signals(context: &CollectContext<'_>) -> Vec<(String, CapabilityState)> {
    context
        .notes()
        .take()
        .into_iter()
        .filter_map(|note| match note {
            Note::Signal { key, state, .. } => Some((key.name().to_owned(), state)),
            Note::Interrupt { .. } | Note::Degrade(_) => None,
        })
        .collect()
}

pub(crate) fn degradations(context: &CollectContext<'_>) -> Vec<Reason> {
    context
        .notes()
        .take()
        .into_iter()
        .filter_map(|note| match note {
            Note::Degrade(reason) => Some(reason),
            Note::Signal { .. } | Note::Interrupt { .. } => None,
        })
        .collect()
}

pub(crate) fn interruptions(context: &CollectContext<'_>) -> Vec<(String, GapReason)> {
    context
        .notes()
        .take()
        .into_iter()
        .filter_map(|note| match note {
            Note::Interrupt { key, reason } => Some((key.name().to_owned(), reason)),
            Note::Signal { .. } | Note::Degrade(_) => None,
        })
        .collect()
}

pub(crate) fn find<'a>(samples: &'a [Sample], name: &str) -> Option<&'a Sample> {
    samples.iter().find(|sample| sample.metric.name() == name)
}

pub(crate) fn has(samples: &[Sample], name: &str) -> bool {
    find(samples, name).is_some()
}

pub(crate) fn value(samples: &[Sample], name: &str) -> f64 {
    find(samples, name).unwrap_or_else(|| panic!("no sample named {name}")).value
}

pub(crate) fn value_where(samples: &[Sample], name: &str, key: &str, label: &str) -> f64 {
    samples
        .iter()
        .find(|sample| sample.metric.name() == name && sample.labels.get(key) == Some(label))
        .unwrap_or_else(|| panic!("no sample named {name} with {key}={label}"))
        .value
}

pub(crate) fn count(samples: &[Sample], name: &str) -> usize {
    samples.iter().filter(|sample| sample.metric.name() == name).count()
}

pub(crate) fn assert_catalog_conventions(catalog: &[Metric]) {
    let names: BTreeSet<&str> = catalog.iter().map(Metric::name).collect();
    assert_eq!(names.len(), catalog.len(), "metric names must be unique");
    for metric in catalog {
        let name = metric.name();
        let mut segments = name.split('.');
        let first = segments.next().unwrap_or_default();
        let rest: Vec<&str> = segments.collect();
        let mut characters = first.chars();
        assert!(
            characters.next().is_some_and(|c| c.is_ascii_lowercase())
                && characters.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{name}"
        );
        assert!(!rest.is_empty(), "{name}");
        assert!(
            rest.iter().all(|segment| {
                !segment.is_empty()
                    && segment
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            }),
            "{name}"
        );
        let expected = if name.ends_with("_bytes_per_second") {
            Some(Unit::BytesPerSecond)
        } else if name.ends_with("_per_second") {
            Some(Unit::CountPerSecond)
        } else if name.ends_with("_bytes") {
            Some(Unit::Bytes)
        } else if name.ends_with("_percent") {
            Some(Unit::Percent)
        } else if name.ends_with("_seconds") {
            Some(Unit::Seconds)
        } else {
            None
        };
        if let Some(unit) = expected {
            assert_eq!(metric.unit(), unit, "{name}");
        }
        assert_eq!(
            metric.kind() == MetricKind::Counter,
            name.ends_with("_total"),
            "only counters end in _total: {name}"
        );
    }
}

pub(crate) fn assert_close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
}

#[derive(Clone, Debug)]
pub(crate) enum Reply {
    Raw(Vec<u8>),
    Silent,
}

pub(crate) fn answer(status: u16, body: &str) -> Reply {
    Reply::Raw(
        format!("HTTP/1.0 {status} Answer\r\nContent-Type: application/json\r\n\r\n{body}")
            .into_bytes(),
    )
}

pub(crate) fn listing(entries: &[(&str, &[&str])]) -> Reply {
    let items: Vec<String> = entries
        .iter()
        .map(|(id, names)| {
            let names: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
            format!(
                "{{\"Id\":\"{id}\",\"Image\":\"image\",\"Labels\":{{}},\"Names\":[{}]}}",
                names.join(",")
            )
        })
        .collect();
    answer(200, &format!("[{}]", items.join(",")))
}

pub(crate) struct FakeRuntime {
    dir: TempDir,
    reply: Arc<Mutex<Reply>>,
    accepted: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeRuntime {
    pub(crate) fn start(reply: Reply) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("docker.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let reply = Arc::new(Mutex::new(reply));
        let accepted = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let serving = Serving {
            reply: Arc::clone(&reply),
            accepted: Arc::clone(&accepted),
            requests: Arc::clone(&requests),
            stop: Arc::clone(&stop),
        };
        let handle = thread::spawn(move || serving.run(&listener));
        Self { dir, reply, accepted, requests, stop, handle: Some(handle) }
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.dir.path().join("docker.sock")
    }

    pub(crate) fn reply(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    pub(crate) fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }

    pub(crate) fn requests(&self) -> Vec<Vec<u8>> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeRuntime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Serving {
    reply: Arc<Mutex<Reply>>,
    accepted: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
}

impl Serving {
    fn run(&self, listener: &UnixListener) {
        while !self.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => self.serve(stream),
                Err(_) => thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    fn serve(&self, mut stream: UnixStream) {
        self.accepted.fetch_add(1, Ordering::SeqCst);
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            if !matches!(stream.read(&mut byte), Ok(1)) {
                break;
            }
            request.push(byte[0]);
        }
        self.requests.lock().unwrap().push(request);
        let reply = self.reply.lock().unwrap().clone();
        match reply {
            Reply::Raw(bytes) => {
                let _ = stream.write_all(&bytes);
            }
            Reply::Silent => {
                while !self.stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
}
