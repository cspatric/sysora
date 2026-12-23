use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::optional_metric::{
    UNIT_COUNT, UNIT_FROZEN_COUNT, UNIT_POPULATED_COUNT, UNIT_TEMPLATE_INSTANCES, UNIT_USER_SLICES,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector};

const DEFAULT_MAX_UNITS: usize = 1_024;
const MAX_UNITS: usize = 8_192;
const MAX_DEPTH: usize = 6;
const KINDS: [&str; 6] = ["service", "scope", "slice", "socket", "mount", "other"];

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnitsSettings {
    pub max_units: usize,
}

impl Default for UnitsSettings {
    fn default() -> Self {
        Self { max_units: DEFAULT_MAX_UNITS }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Census {
    pub(crate) count: [u64; 6],
    pub(crate) populated: [u64; 6],
    pub(crate) templates: u64,
    pub(crate) user_slices: u64,
    pub(crate) frozen: u64,
    pub(crate) truncated: bool,
}

pub(crate) fn kind_index(name: &str) -> usize {
    let suffix = name.rsplit_once('.').map_or("", |(_, suffix)| suffix);
    KINDS.iter().position(|kind| *kind == suffix).unwrap_or(KINDS.len() - 1)
}

fn flag(events: &str, key: &str) -> bool {
    events.lines().any(|line| {
        line.split_once(' ').is_some_and(|(name, value)| name == key && value.trim() == "1")
    })
}

pub(crate) fn census(root: &std::path::Path, limit: usize) -> Result<Census, CollectError> {
    let mut found = Census::default();
    let mut queue: VecDeque<(PathBuf, usize, bool)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0, false));
    let mut visited = 0;
    while let Some((directory, depth, under_user_slice)) = queue.pop_front() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if depth > 0 => {
                let _ = error;
                continue;
            }
            Err(error) => return Err(CollectError::read(&directory, error)),
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            if visited >= limit {
                found.truncated = true;
                return Ok(found);
            }
            visited += 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            let index = kind_index(&name);
            found.count[index] += 1;
            if index == 0 && name.contains('@') {
                found.templates += 1;
            }
            if under_user_slice && name.starts_with("user-") && index == 2 {
                found.user_slices += 1;
            }
            let events = read_text(&entry.path().join("cgroup.events")).unwrap_or_default();
            if flag(&events, "populated") {
                found.populated[index] += 1;
            }
            if flag(&events, "frozen") {
                found.frozen += 1;
            }
            if depth + 1 < MAX_DEPTH {
                queue.push_back((entry.path(), depth + 1, name == "user.slice"));
            }
        }
    }
    Ok(found)
}

#[derive(Clone, Debug, Default)]
pub struct UnitsCollector {
    settings: UnitsSettings,
}

impl UnitsCollector {
    pub fn new(settings: UnitsSettings) -> Self {
        Self { settings }
    }
}

impl Collector for UnitsCollector {
    fn name(&self) -> &'static str {
        "units"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let limit = self.settings.max_units.clamp(1, MAX_UNITS);
        let found = census(&context.paths.cgroup_root(), limit)?;
        if found.truncated {
            let detail = format!("more than {limit} cgroups, the counts are partial");
            context.notes().degrade(Reason::new(ReasonCode::Limited, detail));
        }
        let mut buffer = SampleBuffer::new(context.at);
        for (index, kind) in KINDS.iter().enumerate() {
            let labels = Labels::single("kind", *kind);
            buffer.labeled_count(&UNIT_COUNT, &labels, found.count[index]);
            buffer.labeled_count(&UNIT_POPULATED_COUNT, &labels, found.populated[index]);
        }
        buffer.count(&UNIT_TEMPLATE_INSTANCES, found.templates);
        buffer.count(&UNIT_USER_SLICES, found.user_slices);
        buffer.count(&UNIT_FROZEN_COUNT, found.frozen);
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::fs;

    use sysora_telemetry::CapabilityState;

    use super::{UnitsCollector, UnitsSettings, census, kind_index};
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, value_where};

    fn unit(host: &FakeHost, path: &str, events: &str) {
        let directory = host.paths().cgroup_root().join(path);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("cgroup.events"), events).unwrap();
    }

    fn systemd_host() -> FakeHost {
        let host = FakeHost::new();
        unit(&host, "init.scope", "populated 1\nfrozen 0\n");
        unit(&host, "system.slice", "populated 1\nfrozen 0\n");
        unit(&host, "system.slice/ssh.service", "populated 1\nfrozen 0\n");
        unit(&host, "system.slice/cron.service", "populated 0\nfrozen 0\n");
        unit(&host, "system.slice/getty@tty1.service", "populated 1\nfrozen 0\n");
        unit(&host, "system.slice/getty@tty2.service", "populated 1\nfrozen 1\n");
        unit(&host, "system.slice/docker.socket", "populated 0\nfrozen 0\n");
        unit(&host, "user.slice", "populated 1\nfrozen 0\n");
        unit(&host, "user.slice/user-1000.slice", "populated 1\nfrozen 0\n");
        unit(&host, "user.slice/user-1000.slice/session-3.scope", "populated 1\nfrozen 0\n");
        unit(&host, "machine", "populated 0\nfrozen 0\n");
        host
    }

    #[test]
    fn names_are_sorted_into_kinds_by_their_suffix() {
        assert_eq!(kind_index("a.service"), 0);
        assert_eq!(kind_index("a.scope"), 1);
        assert_eq!(kind_index("a.slice"), 2);
        assert_eq!(kind_index("a.socket"), 3);
        assert_eq!(kind_index("a.mount"), 4);
        assert_eq!(kind_index("docker"), 5);
        assert_eq!(kind_index("a.timer"), 5);
    }

    #[test]
    fn the_census_counts_kinds_populated_templates_user_slices_and_frozen_units() {
        let host = systemd_host();
        let found = census(&host.paths().cgroup_root(), 100).unwrap();
        assert_eq!(found.count, [4, 2, 3, 1, 0, 1]);
        assert_eq!(found.populated, [3, 2, 3, 0, 0, 0]);
        assert_eq!(found.templates, 2);
        assert_eq!(found.user_slices, 1);
        assert_eq!(found.frozen, 1);
        assert!(!found.truncated);
    }

    #[test]
    fn the_collector_reports_every_kind_with_zeros_and_the_totals() {
        let host = systemd_host();
        let samples =
            UnitsCollector::new(UnitsSettings::default()).collect(&host.context(0)).unwrap();
        assert_eq!(samples.len(), 12 + 3);
        assert!((value_where(&samples, "unit.count", "kind", "service") - 4.0).abs() < 1e-9);
        assert!(
            (value_where(&samples, "unit.populated_count", "kind", "service") - 3.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "unit.count", "kind", "mount")).abs() < 1e-9);
    }

    #[test]
    fn a_walk_over_the_limit_is_partial_and_marks_the_round_limited() {
        let host = systemd_host();
        let mut collector = UnitsCollector::new(UnitsSettings { max_units: 3 });
        let context = host.context(0);
        let samples = collector.collect(&context).unwrap();
        let total: f64 = samples
            .iter()
            .filter(|sample| sample.metric.name() == "unit.count")
            .map(|sample| sample.value)
            .sum();
        assert!((total - 3.0).abs() < 1e-9);
        assert_eq!(degradations(&context).len(), 1);
    }

    #[test]
    fn the_walk_stops_at_the_depth_limit() {
        let host = FakeHost::new();
        let mut path = String::new();
        for level in 0..12 {
            write!(path, "l{level}.slice/").unwrap();
            unit(&host, &path, "populated 1\n");
        }
        let found = census(&host.paths().cgroup_root(), 1_000).unwrap();
        assert_eq!(found.count[2], 6);
    }

    #[test]
    fn a_host_without_cgroup_v2_is_unsupported() {
        let host = FakeHost::new();
        let error =
            UnitsCollector::new(UnitsSettings::default()).collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }

    #[test]
    fn files_and_unreadable_events_are_not_units() {
        let host = FakeHost::new();
        let root = host.paths().cgroup_root();
        fs::create_dir_all(root.join("a.service")).unwrap();
        fs::write(root.join("cgroup.controllers"), "cpu\n").unwrap();
        let found = census(&root, 10).unwrap();
        assert_eq!(found.count[0], 1);
        assert_eq!(found.populated[0], 0);
    }

    #[test]
    fn the_settings_are_strict_toml() {
        let settings: UnitsSettings = toml::from_str("max_units = 5").unwrap();
        assert_eq!(settings.max_units, 5);
        assert!(toml::from_str::<UnitsSettings>("max = 5").is_err());
        assert_eq!(toml::from_str::<UnitsSettings>("").unwrap(), UnitsSettings::default());
    }
}
