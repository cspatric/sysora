use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysora_host::HostPaths;
use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::glob;
use crate::math::percent_of;
use crate::metric::{
    CGROUP_CPU_LIMIT_CORES, CGROUP_CPU_THROTTLED_PERCENT, CGROUP_CPU_USAGE_CORES,
    CGROUP_MEMORY_CURRENT_BYTES, CGROUP_MEMORY_LIMIT_BYTES, CGROUP_MEMORY_LIMIT_HITS_TOTAL,
    CGROUP_MEMORY_OOM_KILLS_TOTAL, CGROUP_MEMORY_USED_PERCENT, CGROUP_MEMORY_WORKING_SET_BYTES,
    CGROUP_PIDS_CURRENT, CGROUP_PIDS_LIMIT, CGROUP_PIDS_USED_PERCENT, CGROUP_PRESSURE_FULL_AVG10,
    CGROUP_PRESSURE_SOME_AVG10,
};
use crate::parse::{read_limit, read_noted, read_number, read_optional, space_pairs};
use crate::pressure::parse_pressure;
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

const SELF_LABEL: &str = "self";
const ROOT_LABEL: &str = "root";
const PRESSURE_RESOURCES: [&str; 3] = ["cpu", "memory", "io"];
const MICROSECONDS_PER_SECOND: f64 = 1_000_000.0;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CgroupSettings {
    pub include_self: bool,
    pub paths: Vec<String>,
    pub max_cgroups: usize,
}

impl Default for CgroupSettings {
    fn default() -> Self {
        Self { include_self: true, paths: Vec::new(), max_cgroups: 16 }
    }
}

#[derive(Clone, Debug)]
struct Scope {
    label: String,
    directory: PathBuf,
}

fn self_cgroup_path(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(|path| path.trim().trim_start_matches('/'))
}

fn own_label(root: &Path, relative: &str) -> &'static str {
    if relative.is_empty() && !root.join("cgroup.events").exists() {
        ROOT_LABEL
    } else {
        SELF_LABEL
    }
}

fn is_contained(path: &str) -> bool {
    Path::new(path).components().all(|component| {
        matches!(component, Component::Normal(_) | Component::RootDir | Component::CurDir)
    })
}

fn cpu_limit_cores(text: &str) -> Option<f64> {
    let mut fields = text.split_whitespace();
    let quota: u64 = fields.next()?.parse().ok()?;
    let period: u64 = fields.next()?.parse().ok()?;
    (period > 0).then(|| lossy_f64(quota) / lossy_f64(period))
}

fn stat_value(path: &Path, key: &str) -> Result<Option<u64>, CollectError> {
    let Some(text) = read_optional(path)? else { return Ok(None) };
    Ok(space_pairs(&text).find(|(name, _)| *name == key).and_then(|(_, value)| value.parse().ok()))
}

fn note_working_set_unavailable(context: &CollectContext<'_>, metric: &Metric, labels: &Labels) {
    let reason = Reason::new(
        ReasonCode::NotPresent,
        "memory.stat has no inactive_file, so the working set cannot be computed",
    );
    context.notes().signal(metric, labels, CapabilityState::Unsupported, reason);
}

fn memory(
    context: &CollectContext<'_>,
    scope: &Scope,
    labels: &Labels,
    buffer: &mut SampleBuffer,
) -> Result<(), CollectError> {
    let directory = &scope.directory;
    if let Some(current) = read_number(&directory.join("memory.current"))? {
        buffer.labeled_count(&CGROUP_MEMORY_CURRENT_BYTES, labels, current);
        let inactive = stat_value(&directory.join("memory.stat"), "inactive_file")?;
        let working_set = inactive.map(|inactive| current.saturating_sub(inactive));
        match working_set {
            Some(bytes) => buffer.labeled_count(&CGROUP_MEMORY_WORKING_SET_BYTES, labels, bytes),
            None => note_working_set_unavailable(context, &CGROUP_MEMORY_WORKING_SET_BYTES, labels),
        }
        if let Some(limit) = read_limit(&directory.join("memory.max"))? {
            buffer.labeled_count(&CGROUP_MEMORY_LIMIT_BYTES, labels, limit);
            match working_set {
                Some(bytes) => {
                    if let Some(percent) = percent_of(bytes, limit) {
                        buffer.labeled(&CGROUP_MEMORY_USED_PERCENT, labels, percent);
                    }
                }
                None => note_working_set_unavailable(context, &CGROUP_MEMORY_USED_PERCENT, labels),
            }
        }
    }
    if let Some(text) = read_optional(&directory.join("memory.events"))? {
        for (key, value) in space_pairs(&text) {
            let Ok(total) = value.parse::<u64>() else { continue };
            match key {
                "oom_kill" => buffer.labeled_count(&CGROUP_MEMORY_OOM_KILLS_TOTAL, labels, total),
                "max" => buffer.labeled_count(&CGROUP_MEMORY_LIMIT_HITS_TOTAL, labels, total),
                _ => {}
            }
        }
    }
    Ok(())
}

fn pids(scope: &Scope, labels: &Labels, buffer: &mut SampleBuffer) -> Result<(), CollectError> {
    let directory = &scope.directory;
    let Some(current) = read_number(&directory.join("pids.current"))? else { return Ok(()) };
    buffer.labeled_count(&CGROUP_PIDS_CURRENT, labels, current);
    if let Some(limit) = read_limit(&directory.join("pids.max"))? {
        buffer.labeled_count(&CGROUP_PIDS_LIMIT, labels, limit);
        if let Some(percent) = percent_of(current, limit) {
            buffer.labeled(&CGROUP_PIDS_USED_PERCENT, labels, percent);
        }
    }
    Ok(())
}

fn pressure(
    context: &CollectContext<'_>,
    scope: &Scope,
    labels: &Labels,
    buffer: &mut SampleBuffer,
) {
    for resource in PRESSURE_RESOURCES {
        let path = scope.directory.join(format!("{resource}.pressure"));
        let labels = labels.with("resource", resource);
        let noted = read_noted(context, &path, &CGROUP_PRESSURE_SOME_AVG10, &labels);
        let Some(text) = noted.ok().flatten() else { continue };
        let Ok(parsed) = parse_pressure(&path, &text) else { continue };
        if let Some(some) = parsed.some {
            buffer.labeled(&CGROUP_PRESSURE_SOME_AVG10, &labels, some.avg10);
        }
        if let Some(full) = parsed.full {
            buffer.labeled(&CGROUP_PRESSURE_FULL_AVG10, &labels, full.avg10);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CgroupCollector {
    settings: CgroupSettings,
    rates: RateTracker,
}

impl CgroupCollector {
    pub fn new(settings: CgroupSettings) -> Self {
        Self { settings, rates: RateTracker::new() }
    }

    fn scopes(&self, paths: &HostPaths) -> Result<Vec<Scope>, CollectError> {
        let root = paths.cgroup_root();
        if !root.join("cgroup.controllers").exists() {
            return Err(CollectError::Unsupported(format!(
                "cgroup v2 is not mounted at {}",
                root.display()
            )));
        }
        let mut scopes = Vec::new();
        if self.settings.include_self {
            let own = read_optional(&paths.proc_path("self/cgroup"))?;
            if let Some(relative) = own.as_deref().and_then(self_cgroup_path) {
                let label = own_label(&root, relative);
                scopes.push(Scope { label: label.to_owned(), directory: root.join(relative) });
            }
        }
        for configured in self.settings.paths.iter().filter(|path| is_contained(path)) {
            if glob::has_wildcard(configured) {
                scopes.extend(
                    glob::expand(&root, configured)
                        .into_iter()
                        .map(|label| Scope { directory: root.join(&label), label }),
                );
            } else {
                let directory = root.join(configured.trim_start_matches('/'));
                scopes.push(Scope { label: configured.clone(), directory });
            }
        }
        let mut labels = HashSet::new();
        Ok(scopes
            .into_iter()
            .filter(|scope| scope.directory.is_dir() && labels.insert(scope.label.clone()))
            .take(self.settings.max_cgroups)
            .collect())
    }

    fn key(scope: &Scope, field: &str) -> String {
        format!("{}\0{field}", scope.label)
    }

    fn cpu(
        &mut self,
        context: &CollectContext<'_>,
        scope: &Scope,
        labels: &Labels,
        buffer: &mut SampleBuffer,
    ) -> Result<(), CollectError> {
        if let Some(text) = read_optional(&scope.directory.join("cpu.stat"))? {
            let mut usage = None;
            let mut periods = None;
            let mut throttled = None;
            for (key, value) in space_pairs(&text) {
                let Ok(number) = value.parse::<u64>() else { continue };
                match key {
                    "usage_usec" => usage = Some(number),
                    "nr_periods" => periods = Some(number),
                    "nr_throttled" => throttled = Some(number),
                    _ => {}
                }
            }
            if let Some(total) = usage {
                let step = self.rates.rate(&Self::key(scope, "usage_usec"), total, context.elapsed);
                if let Some(rate) = context.settle(&CGROUP_CPU_USAGE_CORES, labels, step) {
                    buffer.labeled(&CGROUP_CPU_USAGE_CORES, labels, rate / MICROSECONDS_PER_SECOND);
                }
            }
            let periods =
                periods.map(|total| self.rates.delta(&Self::key(scope, "nr_periods"), total));
            let throttled =
                throttled.map(|total| self.rates.delta(&Self::key(scope, "nr_throttled"), total));
            if let Some((periods, throttled)) = periods.zip(throttled) {
                let metric = &CGROUP_CPU_THROTTLED_PERCENT;
                let reset = if periods.is_reset() { periods } else { throttled };
                context.settle(metric, labels, reset);
                if let (Step::Value(periods), Step::Value(throttled)) = (periods, throttled)
                    && let Some(percent) = percent_of(throttled, periods)
                {
                    buffer.labeled(metric, labels, percent);
                }
            }
        }
        if let Some(text) = read_optional(&scope.directory.join("cpu.max"))?
            && let Some(limit) = cpu_limit_cores(&text)
        {
            buffer.labeled(&CGROUP_CPU_LIMIT_CORES, labels, limit);
        }
        Ok(())
    }

    fn read_scope(
        &mut self,
        context: &CollectContext<'_>,
        scope: &Scope,
    ) -> (Vec<Sample>, Option<CollectError>) {
        let labels = Labels::single("cgroup", scope.label.clone());
        let mut buffer = SampleBuffer::new(context.at);
        let mut failure = None;
        for outcome in [
            memory(context, scope, &labels, &mut buffer),
            self.cpu(context, scope, &labels, &mut buffer),
            pids(scope, &labels, &mut buffer),
        ] {
            if let Err(error) = outcome {
                failure.get_or_insert(error);
            }
        }
        pressure(context, scope, &labels, &mut buffer);
        (buffer.finish(), failure)
    }
}

impl Collector for CgroupCollector {
    fn name(&self) -> &'static str {
        "cgroup"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let scopes = self.scopes(context.paths)?;
        let mut samples = Vec::new();
        let mut first_failure = None;
        let mut read_any = false;
        for scope in &scopes {
            let (scope_samples, failure) = self.read_scope(context, scope);
            read_any |= failure.is_none() || !scope_samples.is_empty();
            samples.extend(scope_samples);
            if let Some(error) = failure {
                first_failure.get_or_insert((scope.label.as_str(), error));
            }
        }
        let present: HashSet<&str> = scopes.iter().map(|scope| scope.label.as_str()).collect();
        self.rates
            .retain(|key| key.split_once('\0').is_some_and(|(label, _)| present.contains(label)));
        match first_failure {
            Some((_, error)) if !read_any => Err(error),
            Some((label, error)) => {
                let (_, code) = error.capability();
                let detail = format!("cgroup {label}: {error}");
                context.notes().degrade(Reason::new(code, detail));
                Ok(samples)
            }
            None => Ok(samples),
        }
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{CapabilityState, GapReason, ReasonCode};

    use super::{CgroupCollector, CgroupSettings, cpu_limit_cores, is_contained, self_cgroup_path};
    use crate::Collector;
    use crate::testing::{
        FakeHost, assert_close, count, degradations, has, interruptions, signals, value_where,
    };

    const SELF_DIR: &str = "fs/cgroup/system.slice/app.service";

    fn scope_files(host: &FakeHost, dir: &str, usage_usec: u64, periods: u64, throttled: u64) {
        let file = |name: &str| format!("{dir}/{name}");
        host.sys(&file("memory.current"), "1073741824\n")
            .sys(&file("memory.max"), "2147483648\n")
            .sys(
                &file("memory.stat"),
                "anon 500000000\nfile 573741824\ninactive_file 273741824\nactive_file 300000000\n",
            )
            .sys(&file("memory.events"), "low 0\nhigh 0\nmax 7\noom 2\noom_kill 1\noom_group_kill 0\n")
            .sys(
                &file("cpu.stat"),
                &format!(
                    "usage_usec {usage_usec}\nuser_usec 1\nsystem_usec 1\nnr_periods {periods}\n\
                     nr_throttled {throttled}\nthrottled_usec 500000\n"
                ),
            )
            .sys(&file("cpu.max"), "50000 100000\n")
            .sys(&file("pids.current"), "25\n")
            .sys(&file("pids.max"), "100\n")
            .sys(
                &file("memory.pressure"),
                "some avg10=1.00 avg60=0.50 avg300=0.10 total=100\nfull avg10=0.25 avg60=0.10 avg300=0.05 total=50\n",
            )
            .sys(&file("cpu.pressure"), "some avg10=3.00 avg60=2.00 avg300=1.00 total=100\n");
    }

    fn host() -> FakeHost {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "cpuset cpu io memory pids\n")
            .proc("self/cgroup", "0::/system.slice/app.service\n");
        scope_files(&host, SELF_DIR, 10_000_000, 100, 10);
        host
    }

    fn own(samples: &[sysora_telemetry::Sample], name: &str) -> f64 {
        value_where(samples, name, "cgroup", "self")
    }

    #[test]
    fn the_own_cgroup_path_comes_from_the_unified_line() {
        assert_eq!(self_cgroup_path("0::/a/b.service\n"), Some("a/b.service"));
        assert_eq!(self_cgroup_path("0::/\n"), Some(""));
        assert_eq!(self_cgroup_path("1:name=systemd:/x\n0::/y\n"), Some("y"));
        assert_eq!(self_cgroup_path("1:name=systemd:/x\n"), None);
        assert_eq!(self_cgroup_path(""), None);
    }

    #[test]
    fn only_contained_paths_are_accepted() {
        assert!(is_contained("system.slice/docker.service"));
        assert!(is_contained("/kubepods.slice"));
        assert!(!is_contained("../escape"));
        assert!(!is_contained("a/../../b"));
    }

    #[test]
    fn cpu_limits_are_quota_over_period() {
        assert_eq!(cpu_limit_cores("max 100000"), None);
        assert_eq!(cpu_limit_cores("garbage"), None);
        assert_eq!(cpu_limit_cores("100000 0"), None);
        assert_close(cpu_limit_cores("250000 100000").unwrap(), 2.5);
    }

    #[test]
    fn the_first_round_reports_levels_limits_and_events() {
        let samples = CgroupCollector::default().collect(&host().context(0)).unwrap();
        assert_close(own(&samples, "cgroup.memory_current_bytes"), 1_073_741_824.0);
        assert_close(own(&samples, "cgroup.memory_working_set_bytes"), 800_000_000.0);
        assert_close(own(&samples, "cgroup.memory_limit_bytes"), 2_147_483_648.0);
        assert_close(
            own(&samples, "cgroup.memory_used_percent"),
            800_000_000.0 / 2_147_483_648.0 * 100.0,
        );
        assert_close(own(&samples, "cgroup.memory_oom_kills_total"), 1.0);
        assert_close(own(&samples, "cgroup.memory_limit_hits_total"), 7.0);
        assert_close(own(&samples, "cgroup.cpu_limit_cores"), 0.5);
        assert_close(own(&samples, "cgroup.pids_current"), 25.0);
        assert_close(own(&samples, "cgroup.pids_limit"), 100.0);
        assert_close(own(&samples, "cgroup.pids_used_percent"), 25.0);
        assert!(!has(&samples, "cgroup.cpu_usage_cores"));
        assert!(!has(&samples, "cgroup.cpu_throttled_percent"));
    }

    #[test]
    fn the_second_round_reports_cpu_usage_and_throttling() {
        let host = host();
        let mut collector = CgroupCollector::default();
        collector.collect(&host.context(0)).unwrap();
        scope_files(&host, SELF_DIR, 20_000_000, 200, 15);
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(own(&samples, "cgroup.cpu_usage_cores"), 1.0);
        assert_close(own(&samples, "cgroup.cpu_throttled_percent"), 5.0);
    }

    #[test]
    fn counter_resets_interrupt_the_usage_and_throttling_series() {
        let host = host();
        let mut collector = CgroupCollector::default();
        collector.collect(&host.context(0)).unwrap();
        scope_files(&host, SELF_DIR, 5_000_000, 20, 2);
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "cgroup.cpu_usage_cores"));
        assert!(!has(&samples, "cgroup.cpu_throttled_percent"));
        assert_eq!(
            interruptions(&context),
            [
                ("cgroup.cpu_usage_cores".to_owned(), GapReason::CounterReset),
                ("cgroup.cpu_throttled_percent".to_owned(), GapReason::CounterReset),
            ]
        );
    }

    #[test]
    fn a_scope_that_fails_in_part_keeps_its_other_readings() {
        let host = host();
        host.sys(&format!("{SELF_DIR}/memory.current"), "lots\n");
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        assert!(!has(&samples, "cgroup.memory_current_bytes"));
        assert_close(own(&samples, "cgroup.pids_current"), 25.0);
        assert_close(own(&samples, "cgroup.cpu_limit_cores"), 0.5);
    }

    #[test]
    fn a_denied_file_degrades_the_source_and_keeps_the_other_readings() {
        let host = host();
        if !host.deny_sys(&format!("{SELF_DIR}/memory.events")) {
            return;
        }
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        assert_close(own(&samples, "cgroup.pids_current"), 25.0);
        assert_close(own(&samples, "cgroup.memory_current_bytes"), 1_073_741_824.0);
        let reasons = degradations(&context);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, ReasonCode::PermissionDenied);
    }

    #[test]
    fn a_denied_pressure_file_is_reported_for_its_resource() {
        let host = host();
        if !host.deny_sys(&format!("{SELF_DIR}/memory.pressure")) {
            return;
        }
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pressure_some_avg10"), 1);
        assert_eq!(
            signals(&context),
            [("cgroup.pressure_some_avg10".to_owned(), CapabilityState::Denied)]
        );
    }

    #[test]
    fn pressure_is_labelled_by_cgroup_and_resource() {
        let samples = CgroupCollector::default().collect(&host().context(0)).unwrap();
        let memory = samples
            .iter()
            .find(|sample| {
                sample.metric.name() == "cgroup.pressure_some_avg10"
                    && sample.labels.get("resource") == Some("memory")
            })
            .unwrap();
        assert_close(memory.value, 1.0);
        assert_eq!(memory.labels.get("cgroup"), Some("self"));
        assert_eq!(count(&samples, "cgroup.pressure_some_avg10"), 2);
        assert_eq!(count(&samples, "cgroup.pressure_full_avg10"), 1);
    }

    #[test]
    fn unbounded_limits_have_no_limit_series() {
        let host = host();
        host.sys(&format!("{SELF_DIR}/memory.max"), "max\n")
            .sys(&format!("{SELF_DIR}/pids.max"), "max\n")
            .sys(&format!("{SELF_DIR}/cpu.max"), "max 100000\n");
        let samples = CgroupCollector::default().collect(&host.context(0)).unwrap();
        assert!(has(&samples, "cgroup.memory_working_set_bytes"));
        assert!(!has(&samples, "cgroup.memory_limit_bytes"));
        assert!(!has(&samples, "cgroup.memory_used_percent"));
        assert!(!has(&samples, "cgroup.pids_limit"));
        assert!(!has(&samples, "cgroup.pids_used_percent"));
        assert!(!has(&samples, "cgroup.cpu_limit_cores"));
    }

    #[test]
    fn controllers_that_are_not_enabled_are_skipped() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "cpu\n")
            .proc("self/cgroup", "0::/slice\n")
            .sys("fs/cgroup/slice/cpu.max", "100000 100000\n");
        let samples = CgroupCollector::default().collect(&host.context(0)).unwrap();
        assert_eq!(samples.len(), 1);
        assert_close(own(&samples, "cgroup.cpu_limit_cores"), 1.0);
    }

    #[test]
    fn a_missing_inactive_file_omits_the_working_set_instead_of_using_usage() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory\n")
            .proc("self/cgroup", "0::/slice\n")
            .sys("fs/cgroup/slice/memory.current", "1000\n")
            .sys("fs/cgroup/slice/memory.max", "4000\n")
            .sys("fs/cgroup/slice/memory.stat", "anon 1\nfile 2\n");
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        assert_close(own(&samples, "cgroup.memory_current_bytes"), 1000.0);
        assert_close(own(&samples, "cgroup.memory_limit_bytes"), 4000.0);
        assert!(!has(&samples, "cgroup.memory_working_set_bytes"));
        assert!(!has(&samples, "cgroup.memory_used_percent"));
        assert_eq!(
            signals(&context),
            [
                ("cgroup.memory_working_set_bytes".to_owned(), CapabilityState::Unsupported),
                ("cgroup.memory_used_percent".to_owned(), CapabilityState::Unsupported),
            ]
        );
    }

    #[test]
    fn a_working_set_is_reported_without_a_signal_when_the_counter_exists() {
        let host = host();
        let context = host.context(0);
        CgroupCollector::default().collect(&context).unwrap();
        assert_eq!(signals(&context), []);
    }

    #[test]
    fn cgroup_v1_hosts_are_unsupported() {
        let host = FakeHost::new();
        host.proc("self/cgroup", "12:memory:/x\n");
        let error = CgroupCollector::default().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn namespaced_containers_see_their_own_cgroup_at_the_root() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory pids\n")
            .sys("fs/cgroup/cgroup.events", "populated 1\nfrozen 0\n")
            .proc("self/cgroup", "0::/\n")
            .sys("fs/cgroup/pids.current", "4\n");
        let samples = CgroupCollector::default().collect(&host.context(0)).unwrap();
        assert_close(own(&samples, "cgroup.pids_current"), 4.0);
    }

    #[test]
    fn the_host_root_cgroup_is_not_presented_as_the_agent_own() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory pids\n")
            .proc("self/cgroup", "0::/\n")
            .sys("fs/cgroup/pids.current", "400\n");
        let samples = CgroupCollector::default().collect(&host.context(0)).unwrap();
        assert_close(value_where(&samples, "cgroup.pids_current", "cgroup", "root"), 400.0);
        assert!(
            samples.iter().all(|sample| sample.labels.get("cgroup") != Some("self")),
            "{samples:?}"
        );
    }

    #[test]
    fn extra_paths_are_labelled_by_their_path() {
        let host = host();
        scope_files(&host, "fs/cgroup/kubepods.slice/pod1", 1, 1, 0);
        let settings = CgroupSettings {
            include_self: false,
            paths: vec!["kubepods.slice/pod1".to_owned(), "kubepods.slice/pod1".to_owned()],
            max_cgroups: 16,
        };
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_close(
            value_where(&samples, "cgroup.pids_current", "cgroup", "kubepods.slice/pod1"),
            25.0,
        );
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
    }

    fn only(paths: &[&str], max_cgroups: usize) -> CgroupSettings {
        CgroupSettings {
            include_self: false,
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            max_cgroups,
        }
    }

    fn scopes_of(samples: &[sysora_telemetry::Sample]) -> Vec<String> {
        samples
            .iter()
            .filter(|sample| sample.metric.name() == "cgroup.pids_current")
            .filter_map(|sample| sample.labels.get("cgroup").map(str::to_owned))
            .collect()
    }

    fn container_host() -> FakeHost {
        let host = host();
        for id in ["bbb", "aaa", "ccc"] {
            scope_files(&host, &format!("fs/cgroup/system.slice/docker-{id}.scope"), 1, 1, 0);
        }
        scope_files(&host, "fs/cgroup/system.slice/docker-ddd.service", 1, 1, 0);
        host.sys("fs/cgroup/system.slice/docker-eee.scope", "a file and not a directory\n");
        host
    }

    #[test]
    fn a_wildcard_selects_the_matching_directories_in_name_order() {
        let settings = only(&["system.slice/docker-*.scope"], 16);
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_eq!(
            scopes_of(&samples),
            [
                "system.slice/docker-aaa.scope",
                "system.slice/docker-bbb.scope",
                "system.slice/docker-ccc.scope",
            ]
        );
    }

    #[test]
    fn an_expanded_scope_is_labelled_with_its_matched_relative_path() {
        let settings = only(&["/system.slice/docker-a*.scope"], 16);
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_close(
            value_where(&samples, "cgroup.pids_current", "cgroup", "system.slice/docker-aaa.scope"),
            25.0,
        );
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
    }

    #[test]
    fn a_wildcard_that_matches_nothing_is_not_an_error() {
        let settings = only(&["system.slice/podman-*.scope", "missing.slice/*"], 16);
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn a_wildcard_path_cannot_leave_the_cgroup_root() {
        let host = container_host();
        host.sys("fs/decoy/pids.current", "9\n");
        let settings = only(&["../*", "system.slice/../../*"], 16);
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn a_literal_path_and_a_wildcard_naming_the_same_cgroup_make_one_series() {
        let settings = only(&["system.slice/docker-bbb.scope", "system.slice/docker-*.scope"], 16);
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_eq!(
            scopes_of(&samples),
            [
                "system.slice/docker-bbb.scope",
                "system.slice/docker-aaa.scope",
                "system.slice/docker-ccc.scope",
            ]
        );
    }

    #[test]
    fn the_cap_keeps_the_first_matches_by_name() {
        let settings = only(&["system.slice/docker-*.scope"], 2);
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_eq!(
            scopes_of(&samples),
            ["system.slice/docker-aaa.scope", "system.slice/docker-bbb.scope"]
        );
    }

    #[test]
    fn the_own_cgroup_shares_the_cap_with_the_expanded_scopes() {
        let settings = CgroupSettings { include_self: true, ..only(&["system.slice/docker-*"], 2) };
        let samples = CgroupCollector::new(settings).collect(&container_host().context(0)).unwrap();
        assert_eq!(scopes_of(&samples), ["self", "system.slice/docker-aaa.scope"]);
    }

    #[test]
    fn a_wildcard_can_stand_in_several_components() {
        let host = host();
        for pod in ["burstable.slice/pod2", "besteffort.slice/pod1", "besteffort.slice/other"] {
            scope_files(&host, &format!("fs/cgroup/kubepods.slice/{pod}"), 1, 1, 0);
        }
        let settings = only(&["kubepods.slice/*/pod*"], 16);
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_eq!(
            scopes_of(&samples),
            ["kubepods.slice/besteffort.slice/pod1", "kubepods.slice/burstable.slice/pod2"]
        );
    }

    #[test]
    fn escaping_and_missing_paths_are_ignored() {
        let host = host();
        let settings = CgroupSettings {
            include_self: false,
            paths: vec!["../../etc".to_owned(), "does/not/exist".to_owned()],
            max_cgroups: 16,
        };
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn the_cgroup_cap_keeps_the_first_scopes() {
        let host = host();
        scope_files(&host, "fs/cgroup/other", 1, 1, 0);
        let settings =
            CgroupSettings { include_self: true, paths: vec!["other".to_owned()], max_cgroups: 1 };
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
        assert_close(own(&samples, "cgroup.pids_current"), 25.0);
    }

    #[test]
    fn a_broken_scope_does_not_hide_the_healthy_ones() {
        let host = host();
        host.sys("fs/cgroup/broken/memory.current", "lots\n");
        let settings = CgroupSettings {
            include_self: true,
            paths: vec!["broken".to_owned()],
            max_cgroups: 16,
        };
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        assert!(has(&samples, "cgroup.pids_current"));
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
    }

    #[test]
    fn when_every_scope_is_broken_the_error_surfaces() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory\n")
            .proc("self/cgroup", "0::/slice\n")
            .sys("fs/cgroup/slice/memory.current", "lots\n");
        let error = CgroupCollector::default().collect(&host.context(0)).unwrap_err();
        assert!(!error.is_unavailable());
    }

    #[test]
    fn rates_of_vanished_cgroups_are_forgotten() {
        let host = host();
        let mut collector = CgroupCollector::default();
        collector.collect(&host.context(0)).unwrap();
        assert!(!collector.rates.is_empty());
        std::fs::remove_dir_all(host.paths().cgroup_root().join("system.slice")).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(samples, Vec::new());
        assert!(collector.rates.is_empty());
    }

    #[test]
    fn settings_default_to_observing_the_own_cgroup() {
        let settings = CgroupSettings::default();
        assert!(settings.include_self);
        assert_eq!(settings.paths, Vec::<String>::new());
        let parsed: CgroupSettings = toml::from_str("paths = [\"system.slice\"]").unwrap();
        assert_eq!(parsed.paths, ["system.slice"]);
        assert!(toml::from_str::<CgroupSettings>("include-self = false").is_err());
    }
}
