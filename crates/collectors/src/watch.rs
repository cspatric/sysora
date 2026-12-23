use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::inotify;
use rustix::io::Errno;
use sysora_host::HostPaths;
use sysora_telemetry::{CapabilityState, Reason};

use crate::CollectError;

const TICK: Duration = Duration::from_secs(1);
const MIN_GAP: Duration = Duration::from_millis(250);
const ERROR_PAUSE: Duration = Duration::from_millis(500);
const MAX_FAILURES: u32 = 5;
const MAX_WATCHED_FILES: usize = 256;
const DRAIN_LIMIT: usize = 4_096;
const INITIAL_READ_LIMIT: usize = 1 << 20;
const PRESSURE_THRESHOLD: &str = "some 150000 2000000";
const CGROUP_EVENT_FILES: [&str; 3] = ["memory.events", "pids.events", "cgroup.events"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub source: &'static str,
    pub collector: &'static str,
    pub at: Instant,
}

pub trait EventSource: Send {
    fn name(&self) -> &'static str;

    fn collector(&self) -> &'static str;

    fn arm(&mut self) -> Result<(), CollectError>;

    fn wait(&mut self, timeout: Duration) -> io::Result<bool>;
}

#[derive(Clone, Debug)]
pub struct SourceStatus {
    pub name: &'static str,
    pub collector: &'static str,
    pub state: CapabilityState,
    pub reason: Option<Reason>,
}

pub struct EventHub {
    receiver: Receiver<Trigger>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    handles: Vec<JoinHandle<()>>,
    statuses: Vec<SourceStatus>,
}

impl std::fmt::Debug for EventHub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EventHub")
            .field("sources", &self.statuses.len())
            .field("running", &self.handles.len())
            .finish_non_exhaustive()
    }
}

impl EventHub {
    pub fn start(sources: Vec<Box<dyn EventSource>>, capacity: usize) -> Self {
        Self::start_paced(sources, capacity, MIN_GAP)
    }

    pub fn start_paced(sources: Vec<Box<dyn EventSource>>, capacity: usize, gap: Duration) -> Self {
        let (sender, receiver) = mpsc::sync_channel(capacity.max(1));
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let mut handles = Vec::new();
        let mut statuses = Vec::new();
        for mut source in sources {
            let (name, collector) = (source.name(), source.collector());
            match source.arm() {
                Ok(()) => {
                    statuses.push(SourceStatus {
                        name,
                        collector,
                        state: CapabilityState::Available,
                        reason: None,
                    });
                    let worker = Worker {
                        sender: sender.clone(),
                        stop: Arc::clone(&stop),
                        dropped: Arc::clone(&dropped),
                        gap,
                    };
                    handles.push(thread::spawn(move || worker.run(source.as_mut())));
                }
                Err(error) => {
                    let (state, code) = error.capability();
                    statuses.push(SourceStatus {
                        name,
                        collector,
                        state,
                        reason: Some(Reason::new(code, error.to_string())),
                    });
                }
            }
        }
        Self { receiver, stop, dropped, handles, statuses }
    }

    pub fn drain(&self) -> Vec<Trigger> {
        self.receiver.try_iter().take(DRAIN_LIMIT).collect()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn statuses(&self) -> &[SourceStatus] {
        &self.statuses
    }

    pub fn running(&self) -> usize {
        self.handles.len()
    }
}

impl Drop for EventHub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

struct Worker {
    sender: SyncSender<Trigger>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    gap: Duration,
}

impl Worker {
    fn run(&self, source: &mut dyn EventSource) {
        let mut failures = 0;
        while !self.stop.load(Ordering::Relaxed) {
            match source.wait(TICK) {
                Ok(true) => {
                    failures = 0;
                    let trigger = Trigger {
                        source: source.name(),
                        collector: source.collector(),
                        at: Instant::now(),
                    };
                    match self.sender.try_send(trigger) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            self.dropped.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(TrySendError::Disconnected(_)) => return,
                    }
                    self.pause(self.gap);
                }
                Ok(false) => {}
                Err(_) => {
                    failures += 1;
                    if failures >= MAX_FAILURES {
                        return;
                    }
                    self.pause(ERROR_PAUSE);
                }
            }
        }
    }

    fn pause(&self, total: Duration) {
        let deadline = Instant::now() + total;
        while !self.stop.load(Ordering::Relaxed) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            thread::sleep(left.min(Duration::from_millis(20)));
        }
    }
}

fn timespec(wait: Duration) -> Timespec {
    Timespec {
        tv_sec: wait.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: wait.subsec_nanos().into(),
    }
}

pub(crate) fn wait_for(
    descriptor: &impl std::os::fd::AsFd,
    flags: PollFlags,
    timeout: Duration,
) -> io::Result<bool> {
    let mut watched = [PollFd::new(descriptor, flags)];
    match poll(&mut watched, Some(&timespec(timeout))) {
        Ok(_) => {
            let ready = watched[0].revents();
            if ready.contains(PollFlags::NVAL) {
                return Err(io::Error::from(Errno::BADF));
            }
            Ok(ready.intersects(flags | PollFlags::ERR))
        }
        Err(Errno::INTR) => Ok(false),
        Err(error) => Err(io::Error::from(error)),
    }
}

#[derive(Debug)]
pub struct InotifySource {
    name: &'static str,
    collector: &'static str,
    files: Vec<PathBuf>,
    descriptor: Option<OwnedFd>,
}

impl InotifySource {
    pub fn new(name: &'static str, collector: &'static str, files: Vec<PathBuf>) -> Self {
        Self { name, collector, files, descriptor: None }
    }
}

impl EventSource for InotifySource {
    fn name(&self) -> &'static str {
        self.name
    }

    fn collector(&self) -> &'static str {
        self.collector
    }

    fn arm(&mut self) -> Result<(), CollectError> {
        let descriptor =
            inotify::init(inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK).map_err(
                |error| CollectError::read(std::path::Path::new("inotify"), io::Error::from(error)),
            )?;
        let mut watched = 0;
        for file in self.files.iter().take(MAX_WATCHED_FILES) {
            match inotify::add_watch(&descriptor, file, inotify::WatchFlags::MODIFY) {
                Ok(_) => watched += 1,
                Err(Errno::NOENT) => {}
                Err(error) => return Err(CollectError::read(file, io::Error::from(error))),
            }
        }
        if watched == 0 {
            return Err(CollectError::Unsupported("none of the watched files exists".to_owned()));
        }
        self.descriptor = Some(descriptor);
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> io::Result<bool> {
        let Some(descriptor) = &self.descriptor else {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        };
        if !wait_for(descriptor, PollFlags::IN, timeout)? {
            return Ok(false);
        }
        let mut buffer = [0_u8; 4096];
        loop {
            match rustix::io::read(descriptor, &mut buffer) {
                Ok(0) | Err(Errno::AGAIN) => return Ok(true),
                Ok(_) | Err(Errno::INTR) => {}
                Err(error) => return Err(io::Error::from(error)),
            }
        }
    }
}

#[derive(Debug)]
pub struct PollSource {
    name: &'static str,
    collector: &'static str,
    path: PathBuf,
    flags: PollFlags,
    trigger: Option<&'static str>,
    read_first: bool,
    file: Option<File>,
}

impl PollSource {
    pub fn new(
        name: &'static str,
        collector: &'static str,
        path: PathBuf,
        flags: PollFlags,
    ) -> Self {
        Self { name, collector, path, flags, trigger: None, read_first: false, file: None }
    }

    #[must_use]
    pub fn with_trigger(mut self, trigger: &'static str) -> Self {
        self.trigger = Some(trigger);
        self
    }

    #[must_use]
    pub fn reading_first(mut self) -> Self {
        self.read_first = true;
        self
    }
}

impl EventSource for PollSource {
    fn name(&self) -> &'static str {
        self.name
    }

    fn collector(&self) -> &'static str {
        self.collector
    }

    fn arm(&mut self) -> Result<(), CollectError> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(self.trigger.is_some())
            .custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or(0))
            .open(&self.path)
            .map_err(|error| CollectError::read(&self.path, error))?;
        if let Some(trigger) = self.trigger {
            let mut text = trigger.as_bytes().to_vec();
            text.push(0);
            file.write_all(&text).map_err(|error| CollectError::read(&self.path, error))?;
        }
        if self.read_first {
            let mut sink = [0_u8; 4096];
            let mut total = 0;
            while total < INITIAL_READ_LIMIT {
                match file.read(&mut sink) {
                    Ok(0) => break,
                    Ok(length) => total += length,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(CollectError::read(&self.path, error)),
                }
            }
        }
        self.file = Some(file);
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> io::Result<bool> {
        let Some(file) = &self.file else {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        };
        wait_for(file, self.flags, timeout)
    }
}

pub fn standard_sources(paths: &HostPaths) -> Vec<Box<dyn EventSource>> {
    let mut sources: Vec<Box<dyn EventSource>> = Vec::new();
    for resource in ["cpu", "memory", "io"] {
        let name = match resource {
            "cpu" => "pressure-cpu",
            "memory" => "pressure-memory",
            _ => "pressure-io",
        };
        sources.push(Box::new(
            PollSource::new(
                name,
                "pressure",
                paths.proc_path(format!("pressure/{resource}")),
                PollFlags::PRI,
            )
            .with_trigger(PRESSURE_THRESHOLD),
        ));
    }
    sources.push(Box::new(
        PollSource::new(
            "mount-table",
            "filesystem",
            paths.proc_path("self/mountinfo"),
            PollFlags::PRI | PollFlags::ERR,
        )
        .reading_first(),
    ));
    sources.push(Box::new(PollSource::new(
        "kernel-log",
        "kernel-log",
        paths.host_path("/dev/kmsg"),
        PollFlags::IN,
    )));
    let root = paths.cgroup_root();
    let files = CGROUP_EVENT_FILES.iter().map(|file| root.join(file)).collect();
    sources.push(Box::new(InotifySource::new("cgroup-events", "cgroup", files)));
    sources
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, Instant};

    use rustix::event::PollFlags;
    use sysora_telemetry::{CapabilityState, ReasonCode};

    use super::{EventHub, EventSource, InotifySource, PollSource, Trigger, standard_sources};
    use crate::CollectError;
    use crate::testing::FakeHost;

    fn await_trigger(hub: &EventHub) -> Option<Trigger> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(found) = hub.drain().into_iter().next() {
                return Some(found);
            }
            thread::sleep(Duration::from_millis(2));
        }
        None
    }

    #[allow(clippy::print_stdout)]
    fn limit_reached(hub: &EventHub) -> bool {
        let reached = hub.statuses().iter().any(|status| {
            status.state == CapabilityState::Degraded
                && status
                    .reason
                    .as_ref()
                    .is_some_and(|reason| reason.detail.contains("No space left"))
        });
        if reached {
            println!("skipped: the inotify watch limit of this host is reached");
        }
        reached
    }

    fn hub_over(files: Vec<PathBuf>) -> EventHub {
        EventHub::start(vec![Box::new(InotifySource::new("cgroup-events", "cgroup", files))], 8)
    }

    struct Burst;

    impl EventSource for Burst {
        fn name(&self) -> &'static str {
            "burst"
        }

        fn collector(&self) -> &'static str {
            "fake"
        }

        fn arm(&mut self) -> Result<(), CollectError> {
            Ok(())
        }

        fn wait(&mut self, _timeout: Duration) -> io::Result<bool> {
            thread::sleep(Duration::from_millis(1));
            Ok(true)
        }
    }

    #[test]
    fn a_change_to_a_watched_file_reaches_the_hub_with_the_collector_to_run() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("memory.events");
        fs::write(&file, "oom_kill 0\n").unwrap();
        let hub = hub_over(vec![file.clone()]);
        if limit_reached(&hub) {
            return;
        }
        assert_eq!(hub.statuses()[0].state, CapabilityState::Available);
        assert_eq!(hub.drain(), Vec::new());
        fs::write(&file, "oom_kill 1\n").unwrap();
        let trigger = await_trigger(&hub).unwrap();
        assert_eq!((trigger.source, trigger.collector), ("cgroup-events", "cgroup"));
    }

    #[test]
    fn an_idle_file_gives_no_trigger() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pids.events");
        fs::write(&file, "max 0\n").unwrap();
        let hub = hub_over(vec![file]);
        if limit_reached(&hub) {
            return;
        }
        thread::sleep(Duration::from_millis(300));
        assert_eq!(hub.drain(), Vec::new());
    }

    #[test]
    fn no_watchable_file_is_unsupported_and_starts_no_thread() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub_over(vec![dir.path().join("absent")]);
        assert_eq!(hub.statuses()[0].state, CapabilityState::Unsupported);
        assert_eq!(hub.running(), 0);
    }

    #[test]
    fn a_source_that_cannot_be_opened_is_unsupported_or_denied() {
        let dir = tempfile::tempdir().unwrap();
        let missing = PollSource::new("m", "c", dir.path().join("absent"), PollFlags::PRI);
        let hub = EventHub::start(vec![Box::new(missing)], 4);
        assert_eq!(hub.statuses()[0].state, CapabilityState::Unsupported);
        let closed = dir.path().join("closed");
        fs::write(&closed, "x").unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(&closed).is_ok() {
            return;
        }
        let denied = PollSource::new("d", "c", closed, PollFlags::PRI);
        let hub = EventHub::start(vec![Box::new(denied)], 4);
        let status = &hub.statuses()[0];
        assert_eq!(status.state, CapabilityState::Denied);
        assert_eq!(
            status.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::PermissionDenied)
        );
    }

    #[test]
    fn the_pressure_threshold_is_written_with_its_terminating_zero() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("memory");
        fs::write(&file, "").unwrap();
        let source = PollSource::new("pressure-memory", "pressure", file.clone(), PollFlags::PRI)
            .with_trigger("some 150000 2000000");
        let hub = EventHub::start(vec![Box::new(source)], 4);
        assert_eq!(hub.statuses()[0].state, CapabilityState::Available);
        assert_eq!(fs::read(&file).unwrap(), b"some 150000 2000000\0");
    }

    #[test]
    fn a_full_channel_drops_and_counts_instead_of_blocking() {
        let hub = EventHub::start(vec![Box::new(Burst), Box::new(Burst)], 1);
        let deadline = Instant::now() + Duration::from_secs(3);
        while hub.dropped() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(hub.dropped() >= 1);
        assert_eq!(hub.drain().len(), 1);
    }

    #[test]
    fn dropping_the_hub_stops_its_threads_quickly() {
        let hub = EventHub::start(vec![Box::new(Burst)], 4);
        assert_eq!(hub.running(), 1);
        let started = Instant::now();
        drop(hub);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_standard_sources_report_what_a_host_lacks() {
        let host = FakeHost::new();
        let hub = EventHub::start(standard_sources(host.paths()), 8);
        assert_eq!(hub.statuses().len(), 6);
        assert!(hub.statuses().iter().all(|status| status.state == CapabilityState::Unsupported));
        assert_eq!(hub.running(), 0);
    }

    #[test]
    fn the_standard_sources_arm_on_the_files_a_host_has() {
        let host = FakeHost::new();
        host.proc("pressure/memory", "").proc("self/mountinfo", "1 2 3:4 / / rw - ext4 a b\n");
        let hub = EventHub::start(standard_sources(host.paths()), 8);
        let available: Vec<&str> = hub
            .statuses()
            .iter()
            .filter(|status| status.state == CapabilityState::Available)
            .map(|status| status.name)
            .collect();
        assert_eq!(available, ["pressure-memory", "mount-table"]);
    }
}
