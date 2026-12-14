use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use std::time::Duration;

use sysora_host::HostPaths;
use sysora_telemetry::{CapabilityState, GapReason, Reason, Sample, Timestamp};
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

pub(crate) fn assert_close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
}
