use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysora_graph::{CgroupRecord, CgroupScan, Scan};
use sysora_host::HostPaths;
use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode, Sample, lossy_f64};

use crate::buffer::SampleBuffer;
use crate::container::{ContainerNames, ContainerNamesSettings};
use crate::discover::{self, DiscoverySettings};
use crate::error::is_absent_kind;
use crate::glob;
use crate::math::percent_of;
use crate::metric::{
    CGROUP_CPU_LIMIT_CORES, CGROUP_CPU_THROTTLED_PERCENT, CGROUP_CPU_USAGE_CORES,
    CGROUP_IO_READ_BYTES_PER_SECOND, CGROUP_IO_WRITE_BYTES_PER_SECOND, CGROUP_MEMORY_CURRENT_BYTES,
    CGROUP_MEMORY_HIGH_EVENTS_TOTAL, CGROUP_MEMORY_LIMIT_BYTES, CGROUP_MEMORY_LIMIT_HITS_TOTAL,
    CGROUP_MEMORY_OOM_KILLS_TOTAL, CGROUP_MEMORY_USED_PERCENT, CGROUP_MEMORY_WORKING_SET_BYTES,
    CGROUP_PIDS_CURRENT, CGROUP_PIDS_LIMIT, CGROUP_PIDS_LIMIT_HITS_TOTAL, CGROUP_PIDS_USED_PERCENT,
    CGROUP_PRESSURE_FULL_AVG10, CGROUP_PRESSURE_FULL_STALL_PERCENT, CGROUP_PRESSURE_SOME_AVG10,
    CGROUP_PRESSURE_SOME_STALL_PERCENT,
};
use crate::parse::{read_limit, read_number, read_optional, read_text, space_pairs};
use crate::pressure::{parse_pressure, stall_percent};
use crate::{CollectContext, CollectError, Collector, RateTracker, Step};

const SELF_LABEL: &str = "self";
const ROOT_LABEL: &str = "root";
const PRESSURE_RESOURCES: [&str; 3] = ["cpu", "memory", "io"];
const MICROSECONDS_PER_SECOND: f64 = 1_000_000.0;
const MAX_IO_DEVICES: usize = 16;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CgroupSettings {
    pub include_self: bool,
    pub paths: Vec<String>,
    pub max_cgroups: usize,
    pub names: ContainerNamesSettings,
    pub discovery: DiscoverySettings,
}

impl Default for CgroupSettings {
    fn default() -> Self {
        Self {
            include_self: true,
            paths: Vec::new(),
            max_cgroups: 16,
            names: ContainerNamesSettings::default(),
            discovery: DiscoverySettings::default(),
        }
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

const NAMED_PATHS: usize = 3;

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn summarize(paths: &[String]) -> String {
    let shown: Vec<&str> = paths.iter().take(NAMED_PATHS).map(String::as_str).collect();
    match paths.len().saturating_sub(NAMED_PATHS) {
        0 => shown.join(", "),
        rest => format!("{} and {rest} more", shown.join(", ")),
    }
}

#[derive(Debug, Default)]
struct Findings {
    reasons: Vec<Reason>,
}

impl Findings {
    fn add(&mut self, code: ReasonCode, detail: impl Into<String>) {
        self.reasons.push(Reason::new(code, detail));
    }

    fn push(&mut self, reason: Reason) {
        self.reasons.push(reason);
    }

    fn append(&mut self, other: Self) {
        self.reasons.extend(other.reasons);
    }

    fn into_reason(self) -> Option<Reason> {
        let mut reasons = self.reasons.into_iter();
        let first = reasons.next()?;
        let detail =
            reasons.fold(first.detail, |joined, next| format!("{joined}; {}", next.detail));
        Some(Reason::new(first.code, detail))
    }
}

#[derive(Debug)]
struct Selection {
    scopes: Vec<Scope>,
    findings: Findings,
    not_measured: usize,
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

fn pressure_text(
    context: &CollectContext<'_>,
    scope: &Scope,
    path: &Path,
    labels: &Labels,
) -> Option<String> {
    let source = match read_text(path) {
        Ok(text) => return Some(text),
        Err(CollectError::Read { source, .. }) => source,
        Err(_) => return None,
    };
    let (state, reason) = if source.kind() == io::ErrorKind::PermissionDenied {
        (
            CapabilityState::Denied,
            Reason::new(
                ReasonCode::PermissionDenied,
                format!("cannot read {}: {source}", path.display()),
            ),
        )
    } else if is_absent_kind(source.kind()) && scope.directory.is_dir() {
        (
            CapabilityState::Unsupported,
            Reason::new(
                ReasonCode::NotPresent,
                format!(
                    "{} does not exist: the kernel has no pressure stall information for \
                     cgroups, it is switched off with cgroup_disable=pressure or psi=0, or \
                     cgroup.pressure is 0 for this cgroup",
                    path.display()
                ),
            ),
        )
    } else {
        return None;
    };
    context.notes().signal(&CGROUP_PRESSURE_SOME_AVG10, labels, state, reason);
    None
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
                "high" => buffer.labeled_count(&CGROUP_MEMORY_HIGH_EVENTS_TOTAL, labels, total),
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
    if let Some(text) = read_optional(&directory.join("pids.events"))?
        && let Some((_, value)) = space_pairs(&text).find(|(key, _)| *key == "max")
        && let Ok(total) = value.parse::<u64>()
    {
        buffer.labeled_count(&CGROUP_PIDS_LIMIT_HITS_TOTAL, labels, total);
    }
    Ok(())
}

struct Shortfalls {
    unreadable: Vec<glob::Unreadable>,
    missing: Vec<String>,
    dropped: Vec<String>,
    capped: Vec<String>,
}

fn selection_findings(shortfalls: &Shortfalls, max_cgroups: usize) -> Findings {
    let mut findings = Findings::default();
    if let Some(first) = shortfalls.unreadable.first() {
        let code = if first.kind == io::ErrorKind::PermissionDenied {
            ReasonCode::PermissionDenied
        } else {
            ReasonCode::Faulted
        };
        let directories: Vec<String> = shortfalls
            .unreadable
            .iter()
            .map(|entry| {
                if entry.directory.is_empty() {
                    "the cgroup root".to_owned()
                } else {
                    entry.directory.clone()
                }
            })
            .collect();
        findings.add(code, format!("cannot list {}: {}", summarize(&directories), first.kind));
    }
    if !shortfalls.missing.is_empty() {
        let noun = counted(
            shortfalls.missing.len(),
            "configured cgroup directory",
            "configured cgroup directories",
        );
        findings.add(
            ReasonCode::NotPresent,
            format!("{noun} not found: {}", summarize(&shortfalls.missing)),
        );
    }
    if !shortfalls.dropped.is_empty() {
        let noun = counted(shortfalls.dropped.len(), "cgroup", "cgroups");
        let detail = format!(
            "max_cgroups is {}: {noun} not measured: {}",
            max_cgroups,
            summarize(&shortfalls.dropped)
        );
        findings.add(ReasonCode::Limited, detail);
    }
    if !shortfalls.capped.is_empty() {
        let noun = counted(shortfalls.capped.len(), "wildcard path", "wildcard paths");
        let detail = format!(
            "{noun} reached the scan limit of {} entries per directory, so cgroups may be missing: {}",
            glob::MAX_DIRECTORY_ENTRIES,
            summarize(&shortfalls.capped)
        );
        findings.add(ReasonCode::Limited, detail);
    }
    findings
}

struct ScopeRead {
    samples: Vec<Sample>,
    failure: Option<CollectError>,
    devices_cut: bool,
}

#[derive(Debug, Default)]
pub struct CgroupCollector {
    settings: CgroupSettings,
    rates: RateTracker,
    names: Option<ContainerNames>,
    rounds: u64,
    discovered: Vec<Scope>,
    discovery_note: Option<String>,
}

impl CgroupCollector {
    pub fn new(settings: CgroupSettings) -> Self {
        let names = settings.names.enabled.then(|| ContainerNames::new(settings.names.clone()));
        Self {
            settings,
            rates: RateTracker::new(),
            names,
            rounds: 0,
            discovered: Vec::new(),
            discovery_note: None,
        }
    }

    fn select(&self, paths: &HostPaths) -> Result<Selection, CollectError> {
        let root = paths.cgroup_root();
        if !root.join("cgroup.controllers").exists() {
            return Err(CollectError::Unsupported(format!(
                "cgroup v2 is not mounted at {}",
                root.display()
            )));
        }
        let mut found = Vec::new();
        if self.settings.include_self {
            let own = read_optional(&paths.proc_path("self/cgroup"))?;
            if let Some(relative) = own.as_deref().and_then(self_cgroup_path) {
                let directory = root.join(relative);
                if directory.is_dir() {
                    found.push(Scope { label: own_label(&root, relative).to_owned(), directory });
                }
            }
        }
        let mut missing = Vec::new();
        let mut capped = Vec::new();
        let mut unreadable = Vec::new();
        for configured in self.settings.paths.iter().filter(|path| is_contained(path)) {
            if glob::has_wildcard(configured) {
                let expansion = glob::expand(&root, configured);
                if expansion.capped {
                    capped.push(configured.clone());
                }
                unreadable.extend(expansion.unreadable);
                found.extend(
                    expansion
                        .matches
                        .into_iter()
                        .map(|label| Scope { directory: root.join(&label), label }),
                );
            } else {
                let directory = root.join(configured.trim_start_matches('/'));
                if directory.is_dir() {
                    found.push(Scope { label: configured.clone(), directory });
                } else {
                    missing.push(configured.clone());
                }
            }
        }
        let measured: HashSet<PathBuf> =
            found.iter().map(|scope| scope.directory.clone()).collect();
        found.extend(
            self.discovered
                .iter()
                .filter(|scope| scope.directory.is_dir() && !measured.contains(&scope.directory))
                .cloned(),
        );
        let mut labels = HashSet::new();
        found.retain(|scope| labels.insert(scope.label.clone()));
        let kept = found.len().min(self.settings.max_cgroups);
        let dropped: Vec<String> =
            found.split_off(kept).into_iter().map(|scope| scope.label).collect();
        let not_measured = dropped.len();
        let mut listed = HashSet::new();
        missing.retain(|path| listed.insert(path.clone()));
        let findings = selection_findings(
            &Shortfalls { unreadable, missing, dropped, capped },
            self.settings.max_cgroups,
        );
        Ok(Selection { scopes: found, findings, not_measured })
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

    fn io(
        &mut self,
        context: &CollectContext<'_>,
        scope: &Scope,
        labels: &Labels,
        buffer: &mut SampleBuffer,
    ) -> Result<bool, CollectError> {
        let Some(text) = read_optional(&scope.directory.join("io.stat"))? else { return Ok(false) };
        let cut = text.lines().filter(|line| !line.trim().is_empty()).count() > MAX_IO_DEVICES;
        for line in text.lines().take(MAX_IO_DEVICES) {
            let mut fields = line.split_whitespace();
            let Some(device) = fields.next().filter(|device| device.contains(':')) else {
                continue;
            };
            let device_labels = labels.with("device", device.to_owned());
            for field in fields {
                let Some((key, value)) = field.split_once('=') else { continue };
                let Ok(total) = value.parse::<u64>() else { continue };
                let metric = match key {
                    "rbytes" => &CGROUP_IO_READ_BYTES_PER_SECOND,
                    "wbytes" => &CGROUP_IO_WRITE_BYTES_PER_SECOND,
                    _ => continue,
                };
                let step = self.rates.rate(
                    &format!("{}\0{device}\0{key}", scope.label),
                    total,
                    context.elapsed,
                );
                if let Some(rate) = context.settle(metric, &device_labels, step) {
                    buffer.labeled(metric, &device_labels, rate);
                }
            }
        }
        Ok(cut)
    }

    fn pressure(
        &mut self,
        context: &CollectContext<'_>,
        scope: &Scope,
        labels: &Labels,
        buffer: &mut SampleBuffer,
    ) {
        for resource in PRESSURE_RESOURCES {
            let path = scope.directory.join(format!("{resource}.pressure"));
            let labels = labels.with("resource", resource);
            let Some(text) = pressure_text(context, scope, &path, &labels) else { continue };
            let Ok(parsed) = parse_pressure(&path, &text) else { continue };
            for (line, average, stall, kind) in [
                (
                    parsed.some,
                    &CGROUP_PRESSURE_SOME_AVG10,
                    &CGROUP_PRESSURE_SOME_STALL_PERCENT,
                    "some",
                ),
                (
                    parsed.full,
                    &CGROUP_PRESSURE_FULL_AVG10,
                    &CGROUP_PRESSURE_FULL_STALL_PERCENT,
                    "full",
                ),
            ] {
                let Some(line) = line else {
                    for metric in [average, stall] {
                        context.notes().signal(
                            metric,
                            &labels,
                            CapabilityState::Unsupported,
                            Reason::new(
                                ReasonCode::NotPresent,
                                format!("{} has no {kind} line", path.display()),
                            ),
                        );
                    }
                    continue;
                };
                buffer.labeled(average, &labels, line.avg10);
                let Some(total) = line.total_micros else { continue };
                let key = format!("{}\0pressure.{resource}.{kind}", scope.label);
                let step = self.rates.rate(&key, total, context.elapsed);
                if let Some(rate) = context.settle(stall, &labels, step) {
                    buffer.labeled(stall, &labels, stall_percent(rate));
                }
            }
        }
    }

    fn refresh_discovery(&mut self, context: &CollectContext<'_>) {
        let settings = self.settings.discovery.clone();
        let due = self.rounds.is_multiple_of(u64::from(settings.every.max(1)));
        self.rounds += 1;
        if !settings.enabled || !due {
            return;
        }
        let root = context.paths.cgroup_root();
        let walk = discover::walk(&root, &settings);
        self.discovery_note = discover::shortfall(walk.completeness, &settings);
        self.discovered = discover::busiest(&walk.found, settings.top)
            .into_iter()
            .map(|found| {
                let label = found.path.trim_start_matches('/').to_owned();
                Scope { directory: root.join(&label), label }
            })
            .collect();
        context.observe(Scan::Cgroups(CgroupScan {
            at: context.at,
            completeness: walk.completeness,
            records: walk
                .found
                .into_iter()
                .map(|found| CgroupRecord { id: found.id, path: found.path })
                .collect(),
        }));
    }

    fn read_scope(
        &mut self,
        context: &CollectContext<'_>,
        scope: &Scope,
        container: Option<&str>,
    ) -> ScopeRead {
        let mut labels = Labels::single("cgroup", scope.label.clone());
        if let Some(name) = container {
            labels = labels.with("container", name.to_owned());
        }
        let mut buffer = SampleBuffer::new(context.at);
        let mut failure = None;
        let mut devices_cut = false;
        for outcome in [
            memory(context, scope, &labels, &mut buffer),
            self.cpu(context, scope, &labels, &mut buffer),
            pids(scope, &labels, &mut buffer),
        ] {
            if let Err(error) = outcome {
                failure.get_or_insert(error);
            }
        }
        match self.io(context, scope, &labels, &mut buffer) {
            Ok(cut) => devices_cut = cut,
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
        self.pressure(context, scope, &labels, &mut buffer);
        ScopeRead { samples: buffer.finish(), failure, devices_cut }
    }
}

impl Collector for CgroupCollector {
    fn name(&self) -> &'static str {
        "cgroup"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        self.refresh_discovery(context);
        let Selection { scopes, findings: selection, not_measured } = self.select(context.paths)?;
        context.notes().capped(not_measured);
        let names_reason = self.names.as_mut().and_then(|names| {
            names.refresh(context.elapsed, scopes.iter().map(|scope| scope.label.as_str()))
        });
        let mut samples = Vec::new();
        let mut first_failure = None;
        let mut read_any = false;
        let mut cut = Vec::new();
        for scope in &scopes {
            let container = self
                .names
                .as_ref()
                .and_then(|names| names.name_of(&scope.label))
                .map(str::to_owned);
            let read = self.read_scope(context, scope, container.as_deref());
            read_any |= read.failure.is_none() || !read.samples.is_empty();
            samples.extend(read.samples);
            if read.devices_cut {
                cut.push(scope.label.clone());
            }
            if let Some(error) = read.failure {
                first_failure.get_or_insert((scope.label.as_str(), error));
            }
        }
        let present: HashSet<&str> = scopes.iter().map(|scope| scope.label.as_str()).collect();
        self.rates
            .retain(|key| key.split_once('\0').is_some_and(|(label, _)| present.contains(label)));
        let mut findings = Findings::default();
        match first_failure {
            Some((_, error)) if !read_any => return Err(error),
            Some((label, error)) => {
                let (_, code) = error.capability();
                findings.add(code, format!("cgroup {label}: {error}"));
            }
            None => {}
        }
        findings.append(selection);
        if !cut.is_empty() {
            let noun = counted(cut.len(), "cgroup", "cgroups");
            findings.add(
                ReasonCode::Limited,
                format!(
                    "io.stat lists more than {MAX_IO_DEVICES} devices, only the first {MAX_IO_DEVICES} are reported for {noun}: {}",
                    summarize(&cut)
                ),
            );
        }
        if let Some(note) = &self.discovery_note {
            findings.add(ReasonCode::Limited, note.clone());
        }
        if let Some(reason) = names_reason {
            findings.push(reason);
        }
        if let Some(reason) = findings.into_reason() {
            context.notes().degrade(reason);
        }
        Ok(samples)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use sysora_telemetry::{CapabilityState, GapReason, ReasonCode};

    use super::{
        CgroupCollector, CgroupSettings, ContainerNamesSettings, cpu_limit_cores, is_contained,
        self_cgroup_path,
    };
    use crate::testing::{
        FakeHost, FakeRuntime, Reply, answer, assert_close, count, degradations, has,
        interruptions, listing, signals, value_where,
    };
    use crate::{CollectContext, Collector};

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

    fn apart_from_pressure(
        found: Vec<(String, CapabilityState)>,
    ) -> Vec<(String, CapabilityState)> {
        found.into_iter().filter(|(name, _)| !name.starts_with("cgroup.pressure_")).collect()
    }

    fn pressure_signals(
        found: Vec<(String, CapabilityState)>,
        state: CapabilityState,
    ) -> Vec<String> {
        found
            .into_iter()
            .filter(|(name, found)| name.starts_with("cgroup.pressure_") && *found == state)
            .map(|(name, _)| name)
            .collect()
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
            pressure_signals(signals(&context), CapabilityState::Denied),
            ["cgroup.pressure_some_avg10"]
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
            apart_from_pressure(signals(&context)),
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
        assert_eq!(apart_from_pressure(signals(&context)), []);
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
            ..CgroupSettings::default()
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
            ..CgroupSettings::default()
        }
    }

    fn notes_of(context: &CollectContext<'_>) -> Vec<(ReasonCode, String)> {
        degradations(context).into_iter().map(|reason| (reason.code, reason.detail)).collect()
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
        let host = container_host();
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(samples, Vec::new());
        assert_eq!(notes_of(&context), []);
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
    fn escaping_paths_are_ignored_without_a_note() {
        let host = host();
        let context = host.context(0);
        let settings = only(&["../../etc", "a/../../b", "../*"], 16);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(samples, Vec::new());
        assert_eq!(notes_of(&context), []);
    }

    #[test]
    fn a_missing_literal_path_degrades_the_source() {
        let host = host();
        let context = host.context(0);
        let samples =
            CgroupCollector::new(only(&["does/not/exist"], 16)).collect(&context).unwrap();
        assert_eq!(samples, Vec::new());
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::NotPresent,
                "1 configured cgroup directory not found: does/not/exist".to_owned()
            )]
        );
    }

    #[test]
    fn a_literal_path_that_is_not_a_directory_counts_as_missing() {
        let host = container_host();
        let context = host.context(0);
        let settings = only(&["system.slice/docker-eee.scope"], 16);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(samples, Vec::new());
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::NotPresent,
                "1 configured cgroup directory not found: system.slice/docker-eee.scope".to_owned()
            )]
        );
    }

    #[test]
    fn missing_paths_make_one_note_that_names_three_and_counts_the_rest() {
        let table = [
            (vec!["m1"], "1 configured cgroup directory not found: m1"),
            (vec!["m1", "m2", "m3"], "3 configured cgroup directories not found: m1, m2, m3"),
            (
                vec!["m1", "m2", "m3", "m4"],
                "4 configured cgroup directories not found: m1, m2, m3 and 1 more",
            ),
            (
                vec!["m1", "m2", "m3", "m4", "m5"],
                "5 configured cgroup directories not found: m1, m2, m3 and 2 more",
            ),
            (vec!["m1", "m1", "m2"], "2 configured cgroup directories not found: m1, m2"),
        ];
        for (paths, detail) in table {
            let host = host();
            let context = host.context(0);
            let settings = only(&paths, 16);
            CgroupCollector::new(settings).collect(&context).unwrap();
            assert_eq!(
                notes_of(&context),
                [(ReasonCode::NotPresent, detail.to_owned())],
                "{paths:?}"
            );
        }
    }

    #[test]
    fn healthy_paths_are_still_measured_when_another_is_missing() {
        let host = container_host();
        let context = host.context(0);
        let settings = only(&["system.slice/docker-aaa.scope", "gone"], 16);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(scopes_of(&samples), ["system.slice/docker-aaa.scope"]);
        assert_eq!(
            notes_of(&context),
            [(ReasonCode::NotPresent, "1 configured cgroup directory not found: gone".to_owned())]
        );
    }

    #[test]
    fn a_missing_path_is_reported_again_on_every_round() {
        let host = host();
        let mut collector = CgroupCollector::new(only(&["gone"], 16));
        for seconds in [0, 10, 20] {
            let context = host.context(seconds);
            collector.collect(&context).unwrap();
            assert_eq!(notes_of(&context).len(), 1, "round at {seconds}");
        }
    }

    #[test]
    fn a_path_that_appears_later_stops_being_reported() {
        let host = host();
        let mut collector = CgroupCollector::new(only(&["late"], 16));
        let first = host.context(0);
        collector.collect(&first).unwrap();
        assert_eq!(notes_of(&first).len(), 1);
        scope_files(&host, "fs/cgroup/late", 1, 1, 0);
        let second = host.context(10);
        let samples = collector.collect(&second).unwrap();
        assert_eq!(scopes_of(&samples), ["late"]);
        assert_eq!(notes_of(&second), []);
    }

    #[test]
    fn the_cgroup_cap_keeps_the_first_scopes_and_says_what_it_left_out() {
        let host = host();
        scope_files(&host, "fs/cgroup/other", 1, 1, 0);
        let settings = CgroupSettings {
            include_self: true,
            paths: vec!["other".to_owned()],
            max_cgroups: 1,
            ..CgroupSettings::default()
        };
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
        assert_close(own(&samples, "cgroup.pids_current"), 25.0);
        assert_eq!(
            notes_of(&context),
            [(ReasonCode::Limited, "max_cgroups is 1: 1 cgroup not measured: other".to_owned())]
        );
        assert_eq!(context.notes().take_capped(), 1);
    }

    #[test]
    fn a_wildcard_cut_by_the_cap_names_what_was_not_measured() {
        let host = container_host();
        let context = host.context(0);
        let settings = only(&["system.slice/docker-*.scope"], 1);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(scopes_of(&samples), ["system.slice/docker-aaa.scope"]);
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::Limited,
                "max_cgroups is 1: 2 cgroups not measured: \
                 system.slice/docker-bbb.scope, system.slice/docker-ccc.scope"
                    .to_owned()
            )]
        );
        assert_eq!(context.notes().take_capped(), 2);
    }

    #[test]
    fn the_cap_note_names_three_scopes_and_counts_the_rest() {
        let host = host();
        for index in 1..=6 {
            scope_files(&host, &format!("fs/cgroup/pods/p{index}"), 1, 1, 0);
        }
        let context = host.context(0);
        let samples = CgroupCollector::new(only(&["pods/*"], 1)).collect(&context).unwrap();
        assert_eq!(scopes_of(&samples), ["pods/p1"]);
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::Limited,
                "max_cgroups is 1: 5 cgroups not measured: pods/p2, pods/p3, pods/p4 and 2 more"
                    .to_owned()
            )]
        );
    }

    #[test]
    fn a_selection_that_exactly_fills_the_cap_is_not_reported() {
        let host = container_host();
        let context = host.context(0);
        let settings = only(&["system.slice/docker-*.scope"], 3);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pids_current"), 3);
        assert_eq!(notes_of(&context), []);
    }

    #[test]
    fn findings_of_one_round_share_one_note_that_keeps_the_first_code() {
        let host = container_host();
        let context = host.context(0);
        let settings = only(&["gone", "system.slice/docker-*.scope"], 1);
        CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::NotPresent,
                "1 configured cgroup directory not found: gone; \
                 max_cgroups is 1: 2 cgroups not measured: \
                 system.slice/docker-bbb.scope, system.slice/docker-ccc.scope"
                    .to_owned()
            )]
        );
    }

    #[test]
    fn a_broken_scope_and_a_missing_path_share_one_note() {
        let host = host();
        host.sys("fs/cgroup/broken/memory.current", "lots\n");
        let settings = CgroupSettings {
            include_self: true,
            paths: vec!["broken".to_owned(), "gone".to_owned()],
            max_cgroups: 16,
            ..CgroupSettings::default()
        };
        let context = host.context(0);
        CgroupCollector::new(settings).collect(&context).unwrap();
        let notes = notes_of(&context);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].1.starts_with("cgroup broken: "), "{notes:?}");
        assert!(
            notes[0].1.ends_with("; 1 configured cgroup directory not found: gone"),
            "{notes:?}"
        );
    }

    #[test]
    fn an_unreadable_directory_under_a_wildcard_degrades_with_permission_denied() {
        let host = container_host();
        let slice = host.paths().cgroup_root().join("system.slice");
        fs::set_permissions(&slice, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = fs::read_dir(&slice).is_err();
        let context = host.context(0);
        let settings = only(&["system.slice/docker-*.scope"], 16);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        fs::set_permissions(&slice, fs::Permissions::from_mode(0o755)).unwrap();
        if !denied {
            return;
        }
        assert_eq!(samples, Vec::new());
        assert_eq!(
            notes_of(&context),
            [(
                ReasonCode::PermissionDenied,
                "cannot list system.slice: permission denied".to_owned()
            )]
        );
    }

    #[test]
    fn a_directory_larger_than_the_scan_limit_is_reported_as_limited() {
        let host = host();
        let big = host.paths().cgroup_root().join("big");
        fs::create_dir_all(&big).unwrap();
        for index in 0..=crate::glob::MAX_DIRECTORY_ENTRIES {
            fs::create_dir(big.join(format!("c{index}"))).unwrap();
        }
        let context = host.context(0);
        CgroupCollector::new(only(&["big/c*"], 16)).collect(&context).unwrap();
        let notes = notes_of(&context);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, ReasonCode::Limited);
        assert!(
            notes[0].1.ends_with(
                "; 1 wildcard path reached the scan limit of 4096 entries per directory, \
                 so cgroups may be missing: big/c*"
            ),
            "{notes:?}"
        );
    }

    #[test]
    fn a_broken_scope_does_not_hide_the_healthy_ones() {
        let host = host();
        host.sys("fs/cgroup/broken/memory.current", "lots\n");
        let settings = CgroupSettings {
            include_self: true,
            paths: vec!["broken".to_owned()],
            max_cgroups: 16,
            ..CgroupSettings::default()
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
        fs::remove_dir_all(host.paths().cgroup_root().join("system.slice")).unwrap();
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_eq!(samples, Vec::new());
        assert!(collector.rates.is_empty());
    }

    #[test]
    fn settings_default_to_observing_the_own_cgroup() {
        let settings = CgroupSettings::default();
        assert!(settings.include_self);
        assert_eq!(settings.paths, Vec::<String>::new());
        assert_eq!(settings.names, ContainerNamesSettings::default());
        assert!(!settings.names.enabled);
        let parsed: CgroupSettings = toml::from_str("paths = [\"system.slice\"]").unwrap();
        assert_eq!(parsed.paths, ["system.slice"]);
        assert!(toml::from_str::<CgroupSettings>("include-self = false").is_err());
    }

    #[test]
    fn the_names_table_nests_under_the_cgroup_table_and_is_strict() {
        let parsed: CgroupSettings = toml::from_str(
            "paths = [\"system.slice/docker-*.scope\"]\n[names]\nenabled = true\n\
             socket = \"/run/podman/podman.sock\"\n",
        )
        .unwrap();
        assert_eq!(parsed.paths, ["system.slice/docker-*.scope"]);
        assert!(parsed.names.enabled);
        assert_eq!(parsed.names.socket, Path::new("/run/podman/podman.sock"));
        assert_eq!(parsed.names.timeout, Duration::from_millis(500));
        assert_eq!(parsed.names.retry, Duration::from_secs(30));
        assert!(toml::from_str::<CgroupSettings>("[names]\nbogus = 1\n").is_err());
        let text = toml::to_string(&parsed).unwrap();
        assert_eq!(toml::from_str::<CgroupSettings>(&text).unwrap(), parsed);
    }

    fn hex(digit: char) -> String {
        digit.to_string().repeat(64)
    }

    fn docker_host(ids: &[&str]) -> FakeHost {
        let host = host();
        for id in ids {
            scope_files(&host, &format!("fs/cgroup/system.slice/docker-{id}.scope"), 1, 1, 0);
        }
        host
    }

    fn naming(socket: &Path, paths: &[&str]) -> CgroupSettings {
        let names = ContainerNamesSettings {
            enabled: true,
            socket: socket.to_path_buf(),
            timeout: Duration::from_millis(400),
            retry: Duration::from_secs(30),
        };
        CgroupSettings { names, ..only(paths, 16) }
    }

    fn series_of<'a>(
        samples: &'a [sysora_telemetry::Sample],
        scope: &str,
    ) -> Vec<&'a sysora_telemetry::Sample> {
        samples.iter().filter(|sample| sample.labels.get("cgroup") == Some(scope)).collect()
    }

    #[test]
    fn a_resolved_name_is_a_second_label_on_every_series_of_the_scope() {
        let (web, db) = (hex('a'), hex('b'));
        let host = docker_host(&[&web, &db]);
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"]), (&db, &["/db"])]));
        let settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(notes_of(&context), []);
        for (id, name) in [(&web, "web"), (&db, "db")] {
            let scope = format!("system.slice/docker-{id}.scope");
            let series = series_of(&samples, &scope);
            assert!(series.iter().any(|sample| sample.metric.name() == "cgroup.pids_current"));
            assert!(
                series.iter().any(|sample| sample.metric.name() == "cgroup.pressure_some_avg10")
            );
            assert!(series.iter().all(|sample| sample.labels.get("container") == Some(name)));
        }
    }

    #[test]
    fn the_cgroup_label_stays_the_path_when_a_name_is_added() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        let scope = format!("system.slice/docker-{web}.scope");
        assert_close(value_where(&samples, "cgroup.pids_current", "cgroup", &scope), 25.0);
        assert_close(value_where(&samples, "cgroup.pids_current", "container", "web"), 25.0);
    }

    #[test]
    fn scopes_that_are_not_containers_keep_a_single_label_and_cause_no_lookup() {
        let host = host();
        scope_files(&host, "fs/cgroup/kubepods.slice/pod1", 1, 1, 0);
        let runtime = FakeRuntime::start(listing(&[]));
        let settings = CgroupSettings {
            include_self: true,
            ..naming(&runtime.socket(), &["kubepods.slice/pod1"])
        };
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pids_current"), 2);
        assert!(samples.iter().all(|sample| sample.labels.get("container").is_none()));
        assert_eq!(notes_of(&context), []);
        assert_eq!(runtime.accepted(), 0);
    }

    #[test]
    fn names_that_are_switched_off_cause_no_lookup_and_no_note() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let mut settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        settings.names.enabled = false;
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pids_current"), 1);
        assert!(samples.iter().all(|sample| sample.labels.get("container").is_none()));
        assert_eq!(notes_of(&context), []);
        assert_eq!(runtime.accepted(), 0);
    }

    #[test]
    fn a_missing_socket_leaves_the_series_unnamed_and_degrades_the_source_once() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let absent = tempfile::tempdir().unwrap().path().join("docker.sock");
        let settings = naming(&absent, &["system.slice/docker-*.scope"]);
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert!(has(&samples, "cgroup.pids_current"));
        assert!(samples.iter().all(|sample| sample.labels.get("container").is_none()));
        let notes = notes_of(&context);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, ReasonCode::NotPresent);
        assert!(notes[0].1.starts_with("container names on "), "{notes:?}");
        assert!(notes[0].1.ends_with("the socket does not exist"), "{notes:?}");
    }

    #[test]
    fn a_failing_lookup_that_later_succeeds_changes_the_series_identity_once() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(answer(500, ""));
        let settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        let scope = format!("system.slice/docker-{web}.scope");
        let mut collector = CgroupCollector::new(settings);

        let first = host.context(0);
        let samples = collector.collect(&first).unwrap();
        assert!(
            series_of(&samples, &scope)
                .iter()
                .all(|sample| sample.labels.get("container").is_none())
        );
        let notes = notes_of(&first);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, ReasonCode::Malformed);

        runtime.reply(listing(&[(&web, &["/web"])]));
        let second = host.context(10);
        let samples = collector.collect(&second).unwrap();
        assert!(
            series_of(&samples, &scope)
                .iter()
                .all(|sample| sample.labels.get("container").is_none())
        );
        assert_eq!(notes_of(&second).len(), 1);

        scope_files(&host, &format!("fs/cgroup/{scope}"), 10_000_001, 2, 0);
        let third = host.context(30);
        let samples = collector.collect(&third).unwrap();
        assert!(
            series_of(&samples, &scope)
                .iter()
                .all(|sample| sample.labels.get("container") == Some("web"))
        );
        assert_close(value_where(&samples, "cgroup.cpu_usage_cores", "container", "web"), 0.5);
        assert_eq!(notes_of(&third), []);
        assert_eq!(runtime.accepted(), 2);
    }

    #[test]
    fn a_runtime_that_never_answers_does_not_hold_the_round_back() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(Reply::Silent);
        let mut settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        settings.names.timeout = Duration::from_millis(150);
        let context = host.context(0);
        let started = Instant::now();
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(has(&samples, "cgroup.pids_current"));
        assert!(samples.iter().all(|sample| sample.labels.get("container").is_none()));
        let notes = notes_of(&context);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, ReasonCode::DeadlineExceeded);
    }

    #[test]
    fn a_failing_lookup_and_a_missing_path_share_one_note() {
        let web = hex('a');
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(answer(500, ""));
        let settings = naming(&runtime.socket(), &["gone", "system.slice/docker-*.scope"]);
        let context = host.context(0);
        CgroupCollector::new(settings).collect(&context).unwrap();
        let notes = notes_of(&context);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, ReasonCode::NotPresent);
        assert!(
            notes[0]
                .1
                .starts_with("1 configured cgroup directory not found: gone; container names on "),
            "{notes:?}"
        );
        assert!(notes[0].1.ends_with("the runtime answered with HTTP status 500"), "{notes:?}");
    }

    #[test]
    fn the_second_round_reuses_the_names_and_keeps_the_rates() {
        let web = hex('a');
        let dir = format!("fs/cgroup/system.slice/docker-{web}.scope");
        let host = docker_host(&[&web]);
        let runtime = FakeRuntime::start(listing(&[(&web, &["/web"])]));
        let settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        let mut collector = CgroupCollector::new(settings);
        collector.collect(&host.context(0)).unwrap();
        scope_files(&host, &dir, 10_000_001, 2, 0);
        let samples = collector.collect(&host.context(10)).unwrap();
        assert_close(value_where(&samples, "cgroup.cpu_usage_cores", "container", "web"), 1.0);
        assert_eq!(runtime.accepted(), 1);
    }

    #[test]
    fn a_recreated_container_gets_the_same_name_once_the_retry_interval_has_passed() {
        let (old, new) = (hex('a'), hex('b'));
        let host = docker_host(&[&old]);
        let runtime = FakeRuntime::start(listing(&[(&old, &["/web"])]));
        let settings = naming(&runtime.socket(), &["system.slice/docker-*.scope"]);
        let mut collector = CgroupCollector::new(settings);
        let samples = collector.collect(&host.context(0)).unwrap();
        assert_close(value_where(&samples, "cgroup.pids_current", "container", "web"), 25.0);

        fs::remove_dir_all(
            host.paths().cgroup_root().join(format!("system.slice/docker-{old}.scope")),
        )
        .unwrap();
        scope_files(&host, &format!("fs/cgroup/system.slice/docker-{new}.scope"), 1, 1, 0);
        runtime.reply(listing(&[(&new, &["/web"])]));

        let between = host.context(10);
        let samples = collector.collect(&between).unwrap();
        let scope = format!("system.slice/docker-{new}.scope");
        assert_eq!(scopes_of(&samples), [scope.as_str()]);
        assert!(samples.iter().all(|sample| sample.labels.get("container").is_none()));
        assert_eq!(notes_of(&between), []);
        assert_eq!(runtime.accepted(), 1);

        let later = host.context(30);
        let samples = collector.collect(&later).unwrap();
        assert_close(value_where(&samples, "cgroup.pids_current", "cgroup", &scope), 25.0);
        assert_close(value_where(&samples, "cgroup.pids_current", "container", "web"), 25.0);
        assert_eq!(runtime.accepted(), 2);
    }

    fn collect_at(
        collector: &mut CgroupCollector,
        host: &FakeHost,
        seconds: u64,
    ) -> Vec<sysora_telemetry::Sample> {
        collector.collect(&host.context(seconds)).unwrap()
    }

    #[test]
    fn memory_high_events_and_pids_limit_hits_are_cumulative_counters() {
        let host = host();
        host.sys(&format!("{SELF_DIR}/memory.events"), "low 0\nhigh 12\nmax 7\noom_kill 1\n")
            .sys(&format!("{SELF_DIR}/pids.events"), "max 5\n");
        let samples = collect_at(&mut CgroupCollector::new(CgroupSettings::default()), &host, 0);
        assert_close(own(&samples, "cgroup.memory_high_events_total"), 12.0);
        assert_close(own(&samples, "cgroup.pids_limit_hits_total"), 5.0);
    }

    #[test]
    fn without_a_pids_events_file_there_is_no_hit_counter() {
        let host = host();
        let samples = collect_at(&mut CgroupCollector::new(CgroupSettings::default()), &host, 0);
        assert!(!has(&samples, "cgroup.pids_limit_hits_total"));
        assert_close(own(&samples, "cgroup.memory_high_events_total"), 0.0);
    }

    #[test]
    fn io_stat_gives_a_read_and_write_rate_per_device() {
        let host = host();
        let io = format!("{SELF_DIR}/io.stat");
        host.sys(&io, "8:0 rbytes=1000 wbytes=2000 rios=1 wios=2 dbytes=0 dios=0\n259:1 rbytes=500 wbytes=0 rios=1 wios=0\n");
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        let first = collect_at(&mut collector, &host, 0);
        assert!(!has(&first, "cgroup.io_read_bytes_per_second"));
        host.sys(&io, "8:0 rbytes=11000 wbytes=2500 rios=1 wios=2\n259:1 rbytes=500 wbytes=40500 rios=1 wios=0\n");
        let second = collect_at(&mut collector, &host, 10);
        let rate = |name: &str, device: &str| {
            second
                .iter()
                .find(|s| s.metric.name() == name && s.labels.get("device") == Some(device))
                .map(|s| s.value)
        };
        assert_close(rate("cgroup.io_read_bytes_per_second", "8:0").unwrap(), 1_000.0);
        assert_close(rate("cgroup.io_write_bytes_per_second", "8:0").unwrap(), 50.0);
        assert_close(rate("cgroup.io_read_bytes_per_second", "259:1").unwrap(), 0.0);
        assert_close(rate("cgroup.io_write_bytes_per_second", "259:1").unwrap(), 4_050.0);
    }

    fn device_lines(count: u32) -> String {
        (0..count)
            .map(|minor| "8:".to_owned() + &minor.to_string() + " rbytes=1 wbytes=2\n")
            .collect()
    }

    #[test]
    fn more_io_devices_than_the_cap_are_reported_as_a_limit_not_dropped_silently() {
        let host = host();
        let lines = device_lines(20);
        host.sys(&format!("{SELF_DIR}/io.stat"), &lines);
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        let context = host.context(0);
        let samples = collector.collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.io_read_bytes_per_second"), 0);
        let reasons = degradations(&context);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, ReasonCode::Limited);
        assert!(
            reasons[0].detail.contains("only the first 16 are reported"),
            "{}",
            reasons[0].detail
        );
        let exact = device_lines(16);
        host.sys(&format!("{SELF_DIR}/io.stat"), &exact);
        let context = host.context(10);
        collector.collect(&context).unwrap();
        assert_eq!(degradations(&context).len(), 0);
    }

    #[test]
    fn a_device_line_cut_short_or_with_other_keys_is_ignored_without_failing() {
        let host = host();
        host.sys(&format!("{SELF_DIR}/io.stat"), "garbage\n8:0 dbytes=1 rbytes=x\n8:0 rbytes\n");
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        collect_at(&mut collector, &host, 0);
        let samples = collect_at(&mut collector, &host, 10);
        assert!(!has(&samples, "cgroup.io_read_bytes_per_second"));
    }

    #[test]
    fn a_counter_reset_in_io_stat_is_a_discontinuity_not_a_rate() {
        let host = host();
        let io = format!("{SELF_DIR}/io.stat");
        host.sys(&io, "8:0 rbytes=9000 wbytes=9000\n");
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        collect_at(&mut collector, &host, 0);
        host.sys(&io, "8:0 rbytes=10 wbytes=10\n");
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "cgroup.io_read_bytes_per_second"));
        assert_eq!(interruptions(&context).len(), 2);
    }

    #[test]
    fn the_stall_percent_of_a_cgroup_comes_from_the_growth_of_its_totals() {
        let host = host();
        let memory = format!("{SELF_DIR}/memory.pressure");
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        collect_at(&mut collector, &host, 0);
        host.sys(&memory, "some avg10=1.00 avg60=0.50 avg300=0.10 total=1100100\nfull avg10=0.25 avg60=0.10 avg300=0.05 total=250050\n");
        let samples = collect_at(&mut collector, &host, 10);
        let stall = |name: &str| {
            samples
                .iter()
                .find(|s| s.metric.name() == name && s.labels.get("resource") == Some("memory"))
                .map(|s| s.value)
                .unwrap()
        };
        assert_close(stall("cgroup.pressure_some_stall_percent"), 11.0);
        assert_close(stall("cgroup.pressure_full_stall_percent"), 2.5);
    }

    const SLICE_CPU: &str = "some avg10=0.00 avg60=0.17 avg300=0.87 total=2055247952\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=207514778\n";
    const SLICE_MEMORY: &str = "some avg10=0.00 avg60=0.00 avg300=0.04 total=200270027\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=153103555\n";
    const SLICE_IO: &str = "some avg10=0.20 avg60=1.61 avg300=0.92 total=778546138\nfull avg10=0.18 avg60=1.50 avg300=0.79 total=593551698\n";

    #[test]
    fn the_three_pressure_files_of_a_real_slice_give_stall_percents_for_some_and_full() {
        let host = host();
        let file = |name: &str| format!("{SELF_DIR}/{name}.pressure");
        host.sys(&file("cpu"), SLICE_CPU)
            .sys(&file("memory"), SLICE_MEMORY)
            .sys(&file("io"), SLICE_IO);
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        let first = collect_at(&mut collector, &host, 0);
        assert!(!has(&first, "cgroup.pressure_some_stall_percent"));
        assert_eq!(count(&first, "cgroup.pressure_some_avg10"), 3);
        assert_eq!(count(&first, "cgroup.pressure_full_avg10"), 3);
        host.sys(&file("cpu"), "some avg10=0.00 avg60=0.17 avg300=0.87 total=2056247952\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=207764778\n")
            .sys(&file("memory"), "some avg10=0.00 avg60=0.00 avg300=0.04 total=200320027\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=153103555\n")
            .sys(&file("io"), "some avg10=0.20 avg60=1.61 avg300=0.92 total=780546138\nfull avg10=0.18 avg60=1.50 avg300=0.79 total=595051698\n");
        let samples = collect_at(&mut collector, &host, 10);
        let stall = |name: &str, resource: &str| {
            samples
                .iter()
                .find(|s| s.metric.name() == name && s.labels.get("resource") == Some(resource))
                .map(|s| s.value)
                .unwrap()
        };
        assert_close(stall("cgroup.pressure_some_stall_percent", "cpu"), 10.0);
        assert_close(stall("cgroup.pressure_full_stall_percent", "cpu"), 2.5);
        assert_close(stall("cgroup.pressure_some_stall_percent", "memory"), 0.5);
        assert_close(stall("cgroup.pressure_full_stall_percent", "memory"), 0.0);
        assert_close(stall("cgroup.pressure_some_stall_percent", "io"), 20.0);
        assert_close(stall("cgroup.pressure_full_stall_percent", "io"), 15.0);
        assert_eq!(count(&samples, "cgroup.pressure_some_stall_percent"), 3);
        assert_eq!(count(&samples, "cgroup.pressure_full_stall_percent"), 3);
    }

    #[test]
    fn a_cgroup_without_pressure_files_is_unsupported_for_each_resource() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory\n")
            .proc("self/cgroup", "0::/slice\n")
            .sys("fs/cgroup/slice/memory.current", "1000\n");
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.pressure_some_avg10"), 0);
        assert_eq!(count(&samples, "cgroup.pressure_some_stall_percent"), 0);
        assert_eq!(
            pressure_signals(signals(&context), CapabilityState::Unsupported),
            ["cgroup.pressure_some_avg10"; 3]
        );
        assert_eq!(degradations(&context), []);
    }

    #[test]
    fn a_cgroup_that_does_not_exist_is_not_reported_as_lacking_pressure() {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "memory\n").proc("self/cgroup", "0::/gone\n");
        let context = host.context(0);
        let _ = CgroupCollector::default().collect(&context);
        assert_eq!(
            pressure_signals(signals(&context), CapabilityState::Unsupported),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_cpu_file_without_a_full_line_has_no_full_series_and_says_so() {
        let host = host();
        let context = host.context(0);
        let samples = CgroupCollector::default().collect(&context).unwrap();
        let cpu = |name: &str| {
            samples
                .iter()
                .filter(|s| s.metric.name() == name && s.labels.get("resource") == Some("cpu"))
                .count()
        };
        assert_eq!(cpu("cgroup.pressure_some_avg10"), 1);
        assert_eq!(cpu("cgroup.pressure_full_avg10"), 0);
        let unsupported = pressure_signals(signals(&context), CapabilityState::Unsupported);
        assert!(unsupported.iter().any(|name| name == "cgroup.pressure_full_avg10"));
        assert!(unsupported.iter().any(|name| name == "cgroup.pressure_full_stall_percent"));
    }

    #[test]
    fn a_cgroup_that_switches_pressure_off_and_on_starts_a_new_segment() {
        let host = host();
        let memory = format!("{SELF_DIR}/memory.pressure");
        let mut collector = CgroupCollector::new(CgroupSettings::default());
        host.sys(&memory, SLICE_MEMORY);
        collect_at(&mut collector, &host, 0);
        fs::remove_file(host.paths().sys_path(&memory)).unwrap();
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert!(!samples.iter().any(|s| {
            s.metric.name().starts_with("cgroup.pressure_")
                && s.labels.get("resource") == Some("memory")
        }));
        assert!(
            pressure_signals(signals(&context), CapabilityState::Unsupported)
                .iter()
                .any(|name| name == "cgroup.pressure_some_avg10")
        );
        host.sys(&memory, "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n");
        let context = host.context(20);
        let samples = collector.collect(&context).unwrap();
        assert!(!has(&samples, "cgroup.pressure_full_stall_percent"));
        assert_eq!(count(&samples, "cgroup.pressure_some_avg10"), 2);
        assert!(interruptions(&context).iter().any(|(name, reason)| {
            name.contains("cgroup.pressure_some_stall_percent")
                && *reason == GapReason::CounterReset
        }));
    }

    fn discovery_settings(top: usize) -> CgroupSettings {
        CgroupSettings {
            include_self: false,
            discovery: super::DiscoverySettings {
                enabled: true,
                max_depth: 4,
                max_walked: 100,
                top,
                every: 1,
            },
            ..CgroupSettings::default()
        }
    }

    fn discovery_host() -> FakeHost {
        let host = FakeHost::new();
        host.sys("fs/cgroup/cgroup.controllers", "cpu memory io pids\n");
        for (path, bytes) in [
            ("system.slice", 1_000),
            ("system.slice/a.service", 100),
            ("system.slice/b.service", 900),
            ("user.slice", 50),
        ] {
            host.sys(&format!("fs/cgroup/{path}/memory.current"), &format!("{bytes}\n"));
        }
        host
    }

    #[test]
    fn discovery_is_off_by_default_and_hands_nothing_to_the_graph() {
        let host = discovery_host();
        let context = host.context(0);
        let samples = CgroupCollector::new(CgroupSettings {
            include_self: false,
            ..CgroupSettings::default()
        })
        .collect(&context)
        .unwrap();
        assert_eq!(samples.len(), 0);
        assert_eq!(context.take_scans().len(), 0);
    }

    #[test]
    fn discovery_measures_the_busiest_cgroups_and_reports_the_whole_tree_to_the_graph() {
        let host = discovery_host();
        let context = host.context(0);
        let samples = CgroupCollector::new(discovery_settings(2)).collect(&context).unwrap();
        let measured: std::collections::BTreeSet<&str> = samples
            .iter()
            .filter(|s| s.metric.name() == "cgroup.memory_current_bytes")
            .filter_map(|s| s.labels.get("cgroup"))
            .collect();
        assert_eq!(
            measured,
            std::collections::BTreeSet::from(["system.slice", "system.slice/b.service"])
        );
        let scans = context.take_scans();
        assert_eq!(scans.len(), 1);
        let sysora_graph::Scan::Cgroups(scan) = &scans[0] else { panic!("not a cgroup scan") };
        let paths: Vec<&str> = scan.records.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/",
                "/system.slice",
                "/system.slice/a.service",
                "/system.slice/b.service",
                "/user.slice"
            ]
        );
        assert_eq!(scan.completeness, sysora_graph::Completeness::Complete);
        let ids: std::collections::BTreeSet<u64> = scan.records.iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 5);
    }

    #[test]
    fn the_walk_repeats_every_n_rounds_and_the_chosen_cgroups_stay_measured_between_walks() {
        let host = discovery_host();
        let mut settings = discovery_settings(1);
        settings.discovery.every = 3;
        let mut collector = CgroupCollector::new(settings);
        let mut walks = 0;
        for round in 0..6_u64 {
            let context = host.context(round * 10);
            let samples = collector.collect(&context).unwrap();
            walks += context.take_scans().len();
            assert_eq!(count(&samples, "cgroup.memory_current_bytes"), 1, "round {round}");
        }
        assert_eq!(walks, 2);
    }

    #[test]
    fn a_walk_that_hit_its_cap_degrades_the_collector_and_says_why() {
        let host = discovery_host();
        let mut settings = discovery_settings(1);
        settings.discovery.max_walked = 16;
        for index in 0..40 {
            host.sys(&format!("fs/cgroup/pad{index:02}/memory.current"), "1\n");
        }
        let context = host.context(0);
        CgroupCollector::new(settings).collect(&context).unwrap();
        let reasons = degradations(&context);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, ReasonCode::Limited);
        assert!(
            reasons[0].detail.contains("stopped after 16 directories"),
            "{}",
            reasons[0].detail
        );
    }

    #[test]
    fn a_discovered_cgroup_that_is_already_measured_is_not_measured_twice() {
        let host = discovery_host();
        let mut settings = discovery_settings(3);
        settings.paths = vec!["system.slice/b.service".to_owned()];
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        let labels: Vec<&str> = samples
            .iter()
            .filter(|s| s.metric.name() == "cgroup.memory_current_bytes")
            .filter_map(|s| s.labels.get("cgroup"))
            .collect();
        assert_eq!(labels.iter().filter(|label| **label == "system.slice/b.service").count(), 1);
        assert_eq!(labels.len(), 3);
    }

    #[test]
    fn configured_cgroups_keep_their_place_when_the_cap_leaves_no_room_for_discovered_ones() {
        let host = discovery_host();
        let mut settings = discovery_settings(3);
        settings.paths = vec!["user.slice".to_owned()];
        settings.max_cgroups = 1;
        let samples = CgroupCollector::new(settings).collect(&host.context(0)).unwrap();
        let labels: Vec<&str> = samples
            .iter()
            .filter(|s| s.metric.name() == "cgroup.memory_current_bytes")
            .filter_map(|s| s.labels.get("cgroup"))
            .collect();
        assert_eq!(labels, ["user.slice"]);
    }

    #[test]
    fn discovered_cgroups_count_against_the_cgroup_cap() {
        let host = discovery_host();
        let mut settings = discovery_settings(3);
        settings.max_cgroups = 1;
        let context = host.context(0);
        let samples = CgroupCollector::new(settings).collect(&context).unwrap();
        assert_eq!(count(&samples, "cgroup.memory_current_bytes"), 1);
        assert!(degradations(&context)[0].detail.contains("max_cgroups is 1"));
    }

    #[test]
    fn discovery_settings_are_strict_and_nest_under_the_cgroup_table() {
        let settings: CgroupSettings =
            toml::from_str("[discovery]\nenabled = true\ntop = 4").unwrap();
        assert!(settings.discovery.enabled);
        assert_eq!(settings.discovery.top, 4);
        assert_eq!(settings.discovery.max_walked, 2_048);
        assert!(toml::from_str::<CgroupSettings>("[discovery]\nenable = true").is_err());
    }
}
