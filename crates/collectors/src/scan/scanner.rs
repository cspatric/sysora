use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use rustix::param::{clock_ticks_per_second, page_size};
use sysora_graph::{
    Completeness, Listing, ProcessKey, ProcessRecord, ProcessScan, Scan, Unavailable,
};
use sysora_telemetry::{Reason, ReasonCode, Sample};

use super::detail::SLOW_PSS_READ;
use super::gate::Gate;
use super::settings::{FAMILIES, ProcessSettings};
use super::stat::{self, clean_name};
use super::table::{Interner, Tracked, Units};
use super::topology::{Io, Topology};
use crate::{CollectContext, Note};

const STAT_BYTES: usize = 4_096;
const CGROUP_BYTES: usize = 4_096;
const CGROUP_RECHECK_EXAMINATIONS: u32 = 10;
const STALE_PASSES: u64 = 32;
const MAX_CGROUP_PATH: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tier {
    pub(crate) ok: usize,
    pub(crate) denied: usize,
    pub(crate) absent: usize,
    pub(crate) failed: usize,
}

impl Tier {
    pub(crate) fn miss(&mut self, why: Unavailable) {
        match why {
            Unavailable::Denied => self.denied += 1,
            Unavailable::Absent => self.absent += 1,
            Unavailable::Failed => self.failed += 1,
        }
    }

    pub(crate) const fn attempted(&self) -> usize {
        self.ok + self.denied + self.absent + self.failed
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PassStats {
    pub(crate) pass: u64,
    pub(crate) listed: usize,
    pub(crate) truncated: bool,
    pub(crate) stat: Tier,
    pub(crate) malformed: usize,
    pub(crate) untracked: usize,
    pub(crate) reads: usize,
    pub(crate) duration: Duration,
    pub(crate) io: Tier,
    pub(crate) fds: Tier,
    pub(crate) pss: Tier,
    pub(crate) fd_capped: usize,
    pub(crate) detail_planned: usize,
    pub(crate) detail_skipped: usize,
    pub(crate) pss_planned: usize,
    pub(crate) pss_skipped: usize,
    pub(crate) pss_slow: usize,
    pub(crate) emitted: usize,
    pub(crate) sockets: Tier,
    pub(crate) descriptors: Tier,
    pub(crate) unresolved_cgroups: usize,
}

impl PassStats {
    pub(crate) const fn examined(&self) -> usize {
        self.stat.ok
    }

    pub(crate) const fn attempted(&self) -> usize {
        self.stat.attempted() + self.malformed
    }
}

struct Plan {
    incumbents: Vec<u32>,
    fresh: Vec<u32>,
    rotation: Vec<u32>,
}

pub(crate) struct Scanner {
    pub(super) settings: ProcessSettings,
    pub(super) units: Units,
    round: u64,
    pub(super) pass: u64,
    cursor: u32,
    fresh_cursor: u32,
    pub(super) tracked: HashMap<u32, Tracked>,
    interner: Interner,
    pub(super) incumbents: [Vec<(u32, u64)>; FAMILIES],
    topology: Topology,
    replay: Vec<Note>,
    pub(super) last: PassStats,
    pub(super) slow_pss: Duration,
}

pub(crate) fn clamp32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn cgroup_path(text: &str) -> Option<String> {
    let line = text.lines().find_map(|line| line.strip_prefix("0::"))?.trim();
    let path = line.strip_suffix(" (deleted)").unwrap_or(line);
    let sound = path.starts_with('/')
        && path.len() <= MAX_CGROUP_PATH
        && !path.split('/').any(|part| part == ".." || part == ".");
    sound.then(|| path.to_owned())
}

impl Scanner {
    pub(crate) fn new(settings: ProcessSettings) -> Self {
        let units = Units {
            ticks_per_second: clock_ticks_per_second(),
            page_bytes: u64::try_from(page_size()).unwrap_or(4_096),
            window: settings.growth_window,
        };
        Self {
            settings,
            units,
            round: 0,
            pass: 0,
            cursor: 0,
            fresh_cursor: 0,
            tracked: HashMap::new(),
            interner: Interner::default(),
            incumbents: std::array::from_fn(|_| Vec::new()),
            topology: Topology::default(),
            replay: Vec::new(),
            last: PassStats::default(),
            slow_pss: SLOW_PSS_READ,
        }
    }

    pub(crate) fn run(&mut self, context: &CollectContext<'_>) -> Vec<Sample> {
        let due = self.round.is_multiple_of(u64::from(self.settings.every));
        self.round += 1;
        if due {
            self.pass(context)
        } else {
            for note in &self.replay {
                context.notes().push(note.clone());
            }
            Vec::new()
        }
    }

    fn wants_namespaces(&self) -> bool {
        self.settings.sockets || self.settings.mounts || self.settings.descriptors > 0
    }

    fn pass(&mut self, context: &CollectContext<'_>) -> Vec<Sample> {
        let started = Instant::now();
        self.pass += 1;
        let mut gate = Gate::new(self.settings.max_reads, self.settings.time_budget);
        let mut stats = PassStats { pass: self.pass, ..PassStats::default() };
        let listed = match gate.listing(context.paths.proc(), self.settings.max_listed) {
            Some(Ok(listed)) => listed,
            Some(Err(why)) => return self.unlisted(context, Listing::Unavailable(why), &stats),
            None => return self.unlisted(context, Listing::Truncated, &stats),
        };
        stats.listed = listed.pids.len();
        stats.truncated = listed.truncated;
        let pids = listed.pids;
        let cap = self.settings.tier_zero_reads();
        let mut records = Vec::new();
        let plan = self.plan(&pids, cap);
        for pid in plan.incumbents {
            if !gate.is_open_below(cap) {
                break;
            }
            self.examine(pid, context, &mut gate, &mut stats, &mut records);
        }
        let fresh_limit = (gate.spent() + cap.div_ceil(2)).min(cap);
        for pid in plan.fresh {
            if !gate.is_open_below(fresh_limit) {
                break;
            }
            self.examine(pid, context, &mut gate, &mut stats, &mut records);
            self.fresh_cursor = pid;
        }
        for pid in plan.rotation {
            if !gate.is_open_below(cap) {
                break;
            }
            self.examine(pid, context, &mut gate, &mut stats, &mut records);
            self.cursor = pid;
        }
        self.detail(context, &mut gate, &mut stats);
        let mut scans = vec![Self::process_scan(context, &pids, &stats, records)];
        let mut io = Io { context, gate: &mut gate, stats: &mut stats, scans: &mut scans };
        self.topology.run(&self.settings, &self.tracked, &pids, &mut io);
        for scan in scans {
            context.observe(scan);
        }
        self.forget(&pids, !stats.truncated);
        self.interner.prune();
        stats.reads = gate.spent();
        stats.duration = started.elapsed();
        let samples = self.emit(context, &mut stats);
        self.settle(context, stats);
        samples
    }

    fn unlisted(
        &mut self,
        context: &CollectContext<'_>,
        listing: Listing,
        stats: &PassStats,
    ) -> Vec<Sample> {
        let (completeness, detail) = match &listing {
            Listing::Unavailable(why) => (
                Completeness::Unavailable { reason: *why },
                format!("the process directory could not be listed: {why:?}"),
            ),
            _ => (
                Completeness::Capped { examined: 0 },
                "the time budget ended before the process directory was listed".to_owned(),
            ),
        };
        context.observe(Scan::Processes(ProcessScan {
            at: context.at,
            listing,
            completeness,
            records: Vec::new(),
        }));
        let code = if matches!(completeness, Completeness::Unavailable { .. }) {
            ReasonCode::Faulted
        } else {
            ReasonCode::Limited
        };
        let notes = vec![Note::Degrade(Reason::new(code, detail))];
        self.last = stats.clone();
        self.replay.clone_from(&notes);
        for note in notes {
            context.notes().push(note);
        }
        Vec::new()
    }

    fn process_scan(
        context: &CollectContext<'_>,
        pids: &[u32],
        stats: &PassStats,
        records: Vec<ProcessRecord>,
    ) -> Scan {
        let examined = clamp32(stats.examined());
        let completeness = if stats.truncated {
            Completeness::Capped { examined }
        } else {
            Completeness::partial(examined, clamp32(stats.listed))
        };
        let listing =
            if stats.truncated { Listing::Truncated } else { Listing::Complete(pids.to_vec()) };
        Scan::Processes(ProcessScan { at: context.at, listing, completeness, records })
    }

    fn plan(&self, pids: &[u32], cap: usize) -> Plan {
        let incumbents: Vec<u32> = {
            let mut seen = HashSet::new();
            self.incumbents
                .iter()
                .flatten()
                .map(|(pid, _)| *pid)
                .filter(|pid| pids.binary_search(pid).is_ok() && seen.insert(*pid))
                .take(cap)
                .collect()
        };
        let taken: HashSet<u32> = incumbents.iter().copied().collect();
        let sweep = |after: u32| {
            let start = pids.partition_point(|pid| *pid <= after);
            pids[start..].iter().chain(&pids[..start]).copied()
        };
        let fresh = sweep(self.fresh_cursor)
            .filter(|pid| !self.tracked.contains_key(pid))
            .take(cap.div_ceil(2))
            .collect();
        let rotation = if self.tracked.is_empty() {
            Vec::new()
        } else {
            sweep(self.cursor)
                .filter(|pid| self.tracked.contains_key(pid) && !taken.contains(pid))
                .take(cap)
                .collect()
        };
        Plan { incumbents, fresh, rotation }
    }

    fn examine(
        &mut self,
        pid: u32,
        context: &CollectContext<'_>,
        gate: &mut Gate,
        stats: &mut PassStats,
        records: &mut Vec<ProcessRecord>,
    ) {
        let base = context.paths.proc_path(pid.to_string());
        let text = match gate.read(&base.join("stat"), STAT_BYTES) {
            None => return,
            Some(Err(why)) => {
                stats.stat.miss(why);
                return;
            }
            Some(Ok(text)) => text,
        };
        let Some(stat) = stat::parse(&text).filter(|stat| stat.pid == pid) else {
            stats.malformed += 1;
            return;
        };
        stats.stat.ok += 1;
        let name = clean_name(&stat.comm);
        let shared = self.interner.intern(&name);
        let (units, pass, now) = (self.units, self.pass, context.elapsed);
        let known = self.tracked.get(&pid).map(|entry| entry.start == stat.start_ticks);
        match known {
            Some(true) => {
                if let Some(entry) = self.tracked.get_mut(&pid) {
                    entry.advance(&stat, shared, now, &units);
                    entry.examined = pass;
                }
            }
            Some(false) => {
                self.tracked.insert(pid, Tracked::first(&stat, shared, now, &units, pass));
            }
            None if self.tracked.len() < self.settings.max_tracked => {
                self.tracked.insert(pid, Tracked::first(&stat, shared, now, &units, pass));
            }
            None => stats.untracked += 1,
        }
        let cgroup = self.refresh_links(pid, &base, gate, stats);
        records.push(ProcessRecord {
            key: ProcessKey::new(pid, stat.start_ticks),
            parent: (stat.parent != 0).then_some(stat.parent),
            name,
            state: stat.state,
            cgroup,
        });
    }

    fn refresh_links(
        &mut self,
        pid: u32,
        base: &std::path::Path,
        gate: &mut Gate,
        stats: &mut PassStats,
    ) -> Option<String> {
        let wants_namespaces = self.wants_namespaces();
        let entry = self.tracked.get_mut(&pid)?;
        let due = entry.cgroup.is_none() || entry.cgroup_age >= CGROUP_RECHECK_EXAMINATIONS;
        if due {
            match gate.read(&base.join("cgroup"), CGROUP_BYTES) {
                Some(Ok(text)) => match cgroup_path(&text) {
                    Some(path) => {
                        entry.cgroup = Some(self.interner.intern(&path));
                        entry.cgroup_age = 0;
                    }
                    None => stats.unresolved_cgroups += 1,
                },
                Some(Err(_)) => stats.unresolved_cgroups += 1,
                None => {}
            }
        } else {
            entry.cgroup_age += 1;
        }
        if wants_namespaces && !entry.namespaces_read {
            if let Some(result) = gate.link(&base.join("ns/net")) {
                entry.net = result.ok().and_then(|text| super::reader::bracketed_id(&text, "net"));
                entry.namespaces_read = true;
            }
            if let Some(result) = gate.link(&base.join("ns/mnt")) {
                entry.mnt = result.ok().and_then(|text| super::reader::bracketed_id(&text, "mnt"));
            }
        }
        entry.cgroup.as_ref().map(ToString::to_string)
    }

    fn forget(&mut self, pids: &[u32], complete: bool) {
        let pass = self.pass;
        if complete {
            self.tracked.retain(|pid, _| pids.binary_search(pid).is_ok());
        } else {
            self.tracked.retain(|_, entry| pass.saturating_sub(entry.examined) <= STALE_PASSES);
        }
        let tracked = &self.tracked;
        for family in &mut self.incumbents {
            family.retain(|(pid, _)| tracked.contains_key(pid));
        }
        self.topology.forget(&self.tracked);
    }

    fn settle(&mut self, context: &CollectContext<'_>, stats: PassStats) {
        let notes = self.notes(&stats);
        self.replay.clone_from(&notes);
        for note in notes {
            context.notes().push(note);
        }
        self.last = stats;
    }
}

#[cfg(test)]
impl Scanner {
    pub(crate) fn with_slow_pss(mut self, threshold: Duration) -> Self {
        self.slow_pss = threshold;
        self
    }

    pub(crate) fn tracked_len(&self) -> usize {
        self.tracked.len()
    }

    pub(crate) fn last(&self) -> &PassStats {
        &self.last
    }
}

#[cfg(test)]
mod tests {
    use super::cgroup_path;

    #[test]
    fn the_unified_hierarchy_line_gives_the_cgroup_path() {
        assert_eq!(
            cgroup_path("0::/system.slice/a.service\n"),
            Some("/system.slice/a.service".into())
        );
        assert_eq!(
            cgroup_path("12:cpu:/legacy\n0::/user.slice/s.scope\n"),
            Some("/user.slice/s.scope".into())
        );
        assert_eq!(cgroup_path("0::/gone.scope (deleted)\n"), Some("/gone.scope".into()));
        assert_eq!(cgroup_path("0::/\n"), Some("/".into()));
    }

    #[test]
    fn paths_that_cannot_be_resolved_on_the_host_are_not_guessed() {
        assert_eq!(cgroup_path(""), None);
        assert_eq!(cgroup_path("12:cpu:/legacy\n"), None);
        assert_eq!(cgroup_path("0::relative/path\n"), None);
        assert_eq!(cgroup_path("0::/../other.slice\n"), None);
        assert_eq!(cgroup_path("0::/a/./b\n"), None);
        assert_eq!(cgroup_path(&format!("0::/{}\n", "x".repeat(600))), None);
    }
}
