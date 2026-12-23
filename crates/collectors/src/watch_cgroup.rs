use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::event::PollFlags;
use rustix::fs::inotify::{self, ReadFlags, WatchFlags};
use rustix::io::Errno;

use crate::CollectError;
use crate::glob;
use crate::watch::{EventSource, wait_for};

pub const MAX_LIFECYCLE_PARENTS: usize = 64;
pub const MAX_RECORDED_NAMES: usize = 16;

const MAX_EVENTS_PER_WAKE: usize = 4_096;
const READ_BUFFER: usize = 8_192;
const MAX_NAME_BYTES: usize = 255;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParentCounts {
    pub created: u64,
    pub deleted: u64,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LifecycleSnapshot {
    pub parents: BTreeMap<String, ParentCounts>,
    pub unwatched_parents: usize,
    pub lost_parents: u64,
    pub overflows: u64,
}

#[derive(Clone, Debug, Default)]
pub struct LifecycleCounts(Arc<Mutex<LifecycleSnapshot>>);

impl LifecycleCounts {
    pub fn snapshot(&self) -> LifecycleSnapshot {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn update(&self, change: impl FnOnce(&mut LifecycleSnapshot)) {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

#[derive(Debug)]
pub struct CgroupLifecycleSource {
    root: PathBuf,
    patterns: Vec<String>,
    max_parents: usize,
    record_names: bool,
    descriptor: Option<OwnedFd>,
    watched: BTreeMap<i32, String>,
    counts: LifecycleCounts,
}

impl CgroupLifecycleSource {
    pub fn new(root: PathBuf, patterns: Vec<String>, max_parents: usize) -> Self {
        Self {
            root,
            patterns,
            max_parents: max_parents.clamp(1, MAX_LIFECYCLE_PARENTS),
            record_names: false,
            descriptor: None,
            watched: BTreeMap::new(),
            counts: LifecycleCounts::default(),
        }
    }

    #[must_use]
    pub fn with_names(mut self) -> Self {
        self.record_names = true;
        self
    }

    pub fn counts(&self) -> LifecycleCounts {
        self.counts.clone()
    }

    #[cfg(test)]
    fn with_descriptor(mut self, descriptor: OwnedFd, watched: &[(i32, &str)]) -> Self {
        self.watched = watched.iter().map(|(wd, parent)| (*wd, (*parent).to_owned())).collect();
        self.descriptor = Some(descriptor);
        self
    }

    fn parents(&self) -> Vec<String> {
        let mut parents = BTreeSet::new();
        for pattern in &self.patterns {
            let mut components: Vec<&str> =
                pattern.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
            if components.pop().is_none() {
                continue;
            }
            parents.extend(glob::expand(&self.root, &components.join("/")).matches);
        }
        parents.into_iter().collect()
    }
}

fn label(parent: &str) -> String {
    if parent.is_empty() { "/".to_owned() } else { parent.to_owned() }
}

impl EventSource for CgroupLifecycleSource {
    fn name(&self) -> &'static str {
        "cgroup-lifecycle"
    }

    fn collector(&self) -> &'static str {
        "cgroup"
    }

    fn arm(&mut self) -> Result<(), CollectError> {
        let descriptor = inotify::init(
            inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK,
        )
        .map_err(|error| CollectError::read(Path::new("inotify"), io::Error::from(error)))?;
        let parents = self.parents();
        let mut unwatched = parents.len().saturating_sub(self.max_parents);
        let flags =
            WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::ONLYDIR | WatchFlags::DONT_FOLLOW;
        let mut watched = BTreeMap::new();
        let mut refusal = None;
        for parent in parents.into_iter().take(self.max_parents) {
            match inotify::add_watch(&descriptor, self.root.join(&parent), flags) {
                Ok(wd) => {
                    watched.insert(wd, label(&parent));
                }
                Err(Errno::NOENT | Errno::NOTDIR) => {}
                Err(error) => {
                    unwatched += 1;
                    refusal.get_or_insert((parent, error));
                }
            }
        }
        if watched.is_empty() {
            return Err(match refusal {
                Some((parent, error)) => {
                    CollectError::read(&self.root.join(parent), io::Error::from(error))
                }
                None => CollectError::Unsupported(
                    "none of the parents of the watched cgroups exists".to_owned(),
                ),
            });
        }
        self.counts.update(|snapshot| {
            snapshot.unwatched_parents = unwatched;
            for parent in watched.values() {
                snapshot.parents.entry(parent.clone()).or_default();
            }
        });
        self.watched = watched;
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
        let mut buffer = [MaybeUninit::<u8>::uninit(); READ_BUFFER];
        let mut reader = inotify::Reader::new(descriptor, &mut buffer);
        let mut woke = false;
        let mut gone = Vec::new();
        for _ in 0..MAX_EVENTS_PER_WAKE {
            let event = match reader.next() {
                Ok(event) => event,
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => continue,
                Err(error) => return Err(io::Error::from(error)),
            };
            let flags = event.events();
            if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
                self.counts.update(|snapshot| snapshot.overflows += 1);
                woke = true;
            } else if flags.contains(ReadFlags::IGNORED) {
                gone.push(event.wd());
                woke = true;
            } else if flags.contains(ReadFlags::ISDIR)
                && flags.intersects(ReadFlags::CREATE | ReadFlags::DELETE)
                && let Some(parent) = self.watched.get(&event.wd())
            {
                let created = flags.contains(ReadFlags::CREATE);
                let name = (self.record_names)
                    .then(|| event.file_name().map(|name| name.to_string_lossy().into_owned()))
                    .flatten();
                self.counts.update(|snapshot| {
                    let counts = snapshot.parents.entry(parent.clone()).or_default();
                    if created {
                        counts.created += 1;
                    } else {
                        counts.deleted += 1;
                    }
                    if let Some(name) = name
                        && counts.names.len() < MAX_RECORDED_NAMES
                    {
                        counts.names.push(name.chars().take(MAX_NAME_BYTES).collect());
                    }
                });
                woke = true;
            }
        }
        for wd in gone {
            if self.watched.remove(&wd).is_some() {
                self.counts.update(|snapshot| snapshot.lost_parents += 1);
            }
        }
        Ok(woke)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    use rustix::fs::inotify::ReadFlags;

    use super::{CgroupLifecycleSource, LifecycleSnapshot, MAX_RECORDED_NAMES};
    use crate::watch::EventSource;

    const WAIT: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(30);

    fn armed(source: &mut CgroupLifecycleSource) -> bool {
        match source.arm() {
            Ok(()) => true,
            Err(error) if error.to_string().contains("No space left") => {
                writeln!(
                    std::io::stderr(),
                    "skipped: the inotify watch limit of this host is reached"
                )
                .ok();
                false
            }
            Err(error) => panic!("{error}"),
        }
    }

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for path in
            ["system.slice", "kubepods.slice/a.slice", "kubepods.slice/b.slice", "user.slice"]
        {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        dir
    }

    fn source(dir: &tempfile::TempDir, patterns: &[&str], max: usize) -> CgroupLifecycleSource {
        CgroupLifecycleSource::new(
            dir.path().to_path_buf(),
            patterns.iter().map(|pattern| (*pattern).to_owned()).collect(),
            max,
        )
    }

    #[test]
    fn the_parents_of_the_patterns_are_the_directories_that_hold_the_cgroups() {
        let dir = tree();
        let source = source(
            &dir,
            &[
                "system.slice/docker-*.scope",
                "kubepods.slice/*/pod*",
                "user.slice",
                "/system.slice/x",
            ],
            64,
        );
        assert_eq!(
            source.parents(),
            ["", "kubepods.slice/a.slice", "kubepods.slice/b.slice", "system.slice"]
        );
    }

    #[test]
    fn creating_and_removing_a_cgroup_wakes_the_source_and_is_counted_without_names() {
        let dir = tree();
        let mut source = source(&dir, &["system.slice/*.service"], 8);
        let counts = source.counts();
        if !armed(&mut source) {
            return;
        }
        assert!(!source.wait(QUIET).unwrap());
        fs::create_dir(dir.path().join("system.slice/web.service")).unwrap();
        assert!(source.wait(WAIT).unwrap());
        fs::remove_dir(dir.path().join("system.slice/web.service")).unwrap();
        assert!(source.wait(WAIT).unwrap());
        assert!(!source.wait(QUIET).unwrap());
        let snapshot = counts.snapshot();
        let parent = &snapshot.parents["system.slice"];
        assert_eq!((parent.created, parent.deleted), (1, 1));
        assert_eq!(parent.names, Vec::<String>::new());
        assert_eq!(snapshot.unwatched_parents, 0);
    }

    #[test]
    fn names_are_kept_only_when_asked_for_and_only_a_few() {
        let dir = tree();
        let mut source = source(&dir, &["system.slice/*"], 8).with_names();
        let counts = source.counts();
        if !armed(&mut source) {
            return;
        }
        for index in 0..(MAX_RECORDED_NAMES + 5) {
            fs::create_dir(dir.path().join(format!("system.slice/job{index}"))).unwrap();
        }
        assert!(source.wait(WAIT).unwrap());
        let snapshot = counts.snapshot();
        let parent = &snapshot.parents["system.slice"];
        assert_eq!(parent.created, u64::try_from(MAX_RECORDED_NAMES + 5).unwrap());
        assert_eq!(parent.names.len(), MAX_RECORDED_NAMES);
        assert_eq!(parent.names[0], "job0");
    }

    #[test]
    fn changes_outside_the_watched_parents_and_plain_files_are_ignored() {
        let dir = tree();
        let mut source = source(&dir, &["system.slice/*"], 8);
        if !armed(&mut source) {
            return;
        }
        fs::create_dir(dir.path().join("user.slice/session")).unwrap();
        fs::write(dir.path().join("system.slice/cgroup.procs"), "").unwrap();
        assert!(!source.wait(QUIET).unwrap());
        assert_eq!(source.counts().snapshot().parents["system.slice"].created, 0);
    }

    #[test]
    fn the_number_of_watched_parents_is_capped_and_the_rest_is_counted() {
        let dir = tree();
        let mut source = source(&dir, &["kubepods.slice/*/pod*", "system.slice/*"], 2);
        let counts = source.counts();
        if !armed(&mut source) {
            return;
        }
        assert_eq!(source.watched.len(), 2);
        let snapshot = counts.snapshot();
        assert_eq!(snapshot.unwatched_parents, 1);
        assert_eq!(snapshot.parents.len(), 2);
    }

    #[test]
    fn a_tree_without_any_parent_is_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = source(&dir, &["system.slice/*"], 8);
        let error = source.arm().unwrap_err();
        assert!(error.is_unavailable());
        assert_eq!(
            error.capability(),
            (
                sysora_telemetry::CapabilityState::Unsupported,
                sysora_telemetry::ReasonCode::NotPresent
            )
        );
        let mut empty = CgroupLifecycleSource::new(dir.path().to_path_buf(), Vec::new(), 8);
        assert!(empty.arm().is_err());
    }

    #[test]
    fn a_removed_parent_wakes_the_source_once_and_is_counted_as_lost() {
        let dir = tree();
        let mut source = source(&dir, &["system.slice/*"], 8);
        let counts = source.counts();
        if !armed(&mut source) {
            return;
        }
        fs::remove_dir(dir.path().join("system.slice")).unwrap();
        assert!(source.wait(WAIT).unwrap());
        assert_eq!(counts.snapshot().lost_parents, 1);
        assert!(!source.wait(QUIET).unwrap());
    }

    fn event(wd: i32, mask: ReadFlags, name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let padded = if name.is_empty() { 0 } else { (name.len() + 1).next_multiple_of(4) };
        bytes.extend_from_slice(&wd.to_ne_bytes());
        bytes.extend_from_slice(&mask.bits().to_ne_bytes());
        bytes.extend_from_slice(&0_u32.to_ne_bytes());
        bytes.extend_from_slice(&u32::try_from(padded).unwrap().to_ne_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.resize(16 + padded, 0);
        bytes
    }

    fn fed(record_names: bool) -> (CgroupLifecycleSource, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut source = CgroupLifecycleSource::new(PathBuf::from("/unused"), Vec::new(), 8);
        source.record_names = record_names;
        (source.with_descriptor(ours.into(), &[(1, "system.slice"), (2, "/")]), theirs)
    }

    const DIR_CREATED: ReadFlags = ReadFlags::CREATE.union(ReadFlags::ISDIR);
    const DIR_DELETED: ReadFlags = ReadFlags::DELETE.union(ReadFlags::ISDIR);

    #[test]
    fn events_are_counted_for_the_parent_that_reported_them() {
        let (mut source, mut peer) = fed(false);
        let counts = source.counts();
        let mut bytes = event(1, DIR_CREATED, "web.service");
        bytes.extend(event(1, DIR_CREATED, "db.service"));
        bytes.extend(event(2, DIR_DELETED, "old.scope"));
        peer.write_all(&bytes).unwrap();
        assert!(source.wait(WAIT).unwrap());
        let snapshot = counts.snapshot();
        let system = &snapshot.parents["system.slice"];
        assert_eq!((system.created, system.deleted), (2, 0));
        let root = &snapshot.parents["/"];
        assert_eq!((root.created, root.deleted), (0, 1));
        assert_eq!(system.names, Vec::<String>::new());
        assert_eq!(root.names, Vec::<String>::new());
        assert!(!source.wait(QUIET).unwrap());
    }

    #[test]
    fn names_are_recorded_only_with_the_opt_in_and_stop_at_the_cap() {
        let (mut source, mut peer) = fed(true);
        let counts = source.counts();
        let mut bytes = Vec::new();
        for index in 0..(MAX_RECORDED_NAMES + 3) {
            bytes.extend(event(1, DIR_CREATED, &format!("unit{index}.service")));
        }
        peer.write_all(&bytes).unwrap();
        assert!(source.wait(WAIT).unwrap());
        let snapshot = counts.snapshot();
        let system = &snapshot.parents["system.slice"];
        assert_eq!(system.created, u64::try_from(MAX_RECORDED_NAMES + 3).unwrap());
        assert_eq!(system.names.len(), MAX_RECORDED_NAMES);
        assert_eq!(system.names[1], "unit1.service");
    }

    #[test]
    fn plain_files_unknown_watches_and_other_flags_do_not_wake_the_source() {
        let (mut source, mut peer) = fed(true);
        let mut bytes = event(1, ReadFlags::CREATE, "cgroup.procs");
        bytes.extend(event(9, DIR_CREATED, "stranger"));
        bytes.extend(event(1, ReadFlags::MODIFY, ""));
        peer.write_all(&bytes).unwrap();
        assert!(!source.wait(WAIT).unwrap());
        let snapshot = source.counts().snapshot();
        assert_eq!(snapshot, LifecycleSnapshot::default());
    }

    #[test]
    fn an_overflow_and_a_vanished_watch_are_counted_and_wake_the_source() {
        let (mut source, mut peer) = fed(false);
        let counts = source.counts();
        let mut bytes = event(-1, ReadFlags::QUEUE_OVERFLOW, "");
        bytes.extend(event(1, ReadFlags::IGNORED, ""));
        bytes.extend(event(1, ReadFlags::IGNORED, ""));
        peer.write_all(&bytes).unwrap();
        assert!(source.wait(WAIT).unwrap());
        let snapshot = counts.snapshot();
        assert_eq!((snapshot.overflows, snapshot.lost_parents), (1, 1));
        peer.write_all(&event(1, DIR_CREATED, "late")).unwrap();
        assert!(!source.wait(QUIET).unwrap());
    }

    #[test]
    fn a_source_that_is_not_armed_refuses_to_wait() {
        let dir = tree();
        let mut source = source(&dir, &["system.slice/*"], 8);
        assert_eq!(source.wait(QUIET).unwrap_err().kind(), std::io::ErrorKind::NotConnected);
        assert_eq!((source.name(), source.collector()), ("cgroup-lifecycle", "cgroup"));
    }
}
