use std::time::{Duration, Instant};

use sysora_graph::Unavailable;
use sysora_telemetry::lossy_f64;

use super::emit::Family;
use super::gate::Gate;
use super::rank::{self, Candidate};
use super::scanner::{PassStats, Scanner};
use super::table::Tracked;
use crate::CollectContext;
use crate::parse::colon_pairs;

const IO_BYTES: usize = 2_048;
const SMAPS_BYTES: usize = 4_096;
pub(crate) const FD_COUNT_CAP: usize = 262_144;
pub(crate) const SLOW_PSS_READ: Duration = Duration::from_millis(10);
pub(crate) const SLOW_PSS_PASSES: u64 = 32;

pub(crate) fn parse_io(text: &str) -> Option<(u64, u64)> {
    let mut read = None;
    let mut write = None;
    for (key, value) in colon_pairs(text) {
        match key {
            "read_bytes" => read = value.parse().ok(),
            "write_bytes" => write = value.parse().ok(),
            _ => {}
        }
    }
    read.zip(write)
}

pub(crate) fn parse_pss(text: &str) -> Option<u64> {
    let (_, value) = colon_pairs(text).find(|(key, _)| *key == "Pss")?;
    let kibibytes: u64 = value.split_whitespace().next()?.parse().ok()?;
    Some(kibibytes.saturating_mul(1_024))
}

fn leaders(
    entries: &std::collections::HashMap<u32, Tracked>,
    pass: u64,
    share: usize,
    key: impl Fn(&Tracked) -> Option<f64>,
) -> Vec<u32> {
    let candidates: Vec<Candidate> = entries
        .iter()
        .filter(|(_, entry)| entry.examined == pass)
        .filter_map(|(pid, entry)| {
            key(entry).map(|value| Candidate { pid: *pid, value, incumbent: false })
        })
        .collect();
    rank::pick(candidates, share).into_iter().map(|candidate| candidate.pid).collect()
}

impl Scanner {
    pub(super) fn detail(
        &mut self,
        context: &CollectContext<'_>,
        gate: &mut Gate,
        stats: &mut PassStats,
    ) {
        let detailed = self.detail_candidates();
        stats.detail_planned = detailed.len();
        for (index, pid) in detailed.iter().enumerate() {
            if !gate.is_open() {
                stats.detail_skipped = detailed.len() - index;
                break;
            }
            self.read_io(*pid, context, gate, stats);
            self.count_descriptors(*pid, context, gate, stats);
        }
        let weighed = self.weight_candidates();
        stats.pss_planned = weighed.len();
        for (index, pid) in weighed.iter().enumerate() {
            if !gate.is_open() {
                stats.pss_skipped = weighed.len() - index;
                break;
            }
            self.read_pss(*pid, context, gate, stats);
        }
    }

    fn detail_candidates(&self) -> Vec<u32> {
        if self.settings.detail == 0 {
            return Vec::new();
        }
        let share = self.settings.detail.div_ceil(3);
        let pass = self.pass;
        let mut chosen = leaders(&self.tracked, pass, share, |entry| entry.cores);
        chosen.extend(leaders(&self.tracked, pass, share, |entry| Some(lossy_f64(entry.rss))));
        chosen.extend(leaders(&self.tracked, pass, share, |entry| Some(f64::from(entry.threads))));
        for family in [Family::IoRead, Family::IoWrite, Family::OpenFiles] {
            for (pid, start) in &self.incumbents[family.index()] {
                let fresh = self
                    .tracked
                    .get(pid)
                    .is_some_and(|entry| entry.start == *start && entry.examined == pass);
                if fresh {
                    chosen.push(*pid);
                }
            }
        }
        chosen.sort_unstable();
        chosen.dedup();
        chosen
    }

    fn weight_candidates(&self) -> Vec<u32> {
        if self.settings.pss == 0 {
            return Vec::new();
        }
        let pass = self.pass;
        leaders(&self.tracked, pass, self.settings.pss, |entry| {
            (entry.pss_resume <= pass).then(|| lossy_f64(entry.rss))
        })
    }

    fn read_io(
        &mut self,
        pid: u32,
        context: &CollectContext<'_>,
        gate: &mut Gate,
        stats: &mut PassStats,
    ) {
        let path = context.paths.proc_path(format!("{pid}/io"));
        let Some(outcome) = gate.read(&path, IO_BYTES) else { return };
        let now = context.elapsed;
        let pass = self.pass;
        match outcome {
            Ok(text) => match (parse_io(&text), self.tracked.get_mut(&pid)) {
                (Some((read, write)), Some(entry)) => {
                    entry.observe_io(read, write, now);
                    entry.detailed = pass;
                    stats.io.ok += 1;
                }
                _ => stats.io.miss(Unavailable::Failed),
            },
            Err(why) => stats.io.miss(why),
        }
    }

    fn count_descriptors(
        &mut self,
        pid: u32,
        context: &CollectContext<'_>,
        gate: &mut Gate,
        stats: &mut PassStats,
    ) {
        let path = context.paths.proc_path(format!("{pid}/fd"));
        let Some(outcome) = gate.count(&path, FD_COUNT_CAP) else { return };
        let pass = self.pass;
        match outcome {
            Ok((count, capped)) => {
                if let Some(entry) = self.tracked.get_mut(&pid) {
                    entry.fds = Some(u32::try_from(count).unwrap_or(u32::MAX));
                    entry.detailed = pass;
                    stats.fds.ok += 1;
                    stats.fd_capped += usize::from(capped);
                }
            }
            Err(why) => stats.fds.miss(why),
        }
    }

    fn read_pss(
        &mut self,
        pid: u32,
        context: &CollectContext<'_>,
        gate: &mut Gate,
        stats: &mut PassStats,
    ) {
        let path = context.paths.proc_path(format!("{pid}/smaps_rollup"));
        let started = Instant::now();
        let Some(outcome) = gate.read(&path, SMAPS_BYTES) else { return };
        let pass = self.pass;
        if started.elapsed() > self.slow_pss
            && let Some(entry) = self.tracked.get_mut(&pid)
        {
            entry.pss_resume = pass + SLOW_PSS_PASSES;
            stats.pss_slow += 1;
        }
        match outcome {
            Ok(text) => match (parse_pss(&text), self.tracked.get_mut(&pid)) {
                (Some(bytes), Some(entry)) => {
                    entry.pss = Some(bytes);
                    entry.weighed = pass;
                    stats.pss.ok += 1;
                }
                _ => stats.pss.miss(Unavailable::Failed),
            },
            Err(why) => stats.pss.miss(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_io, parse_pss};

    #[test]
    fn storage_bytes_not_character_counts_are_read_from_the_io_file() {
        let text = "rchar: 999\nwchar: 888\nsyscr: 1\nsyscw: 2\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 0\n";
        assert_eq!(parse_io(text), Some((4096, 8192)));
        assert_eq!(parse_io("rchar: 1\n"), None);
        assert_eq!(parse_io("read_bytes: x\nwrite_bytes: 1\n"), None);
        assert_eq!(parse_io(""), None);
    }

    #[test]
    fn proportional_set_size_is_converted_from_kibibytes() {
        let text = "00400000-7ffd0000 ---p 00000000 00:00 0   [rollup]\nRss:  1000 kB\nPss:   900 kB\nPss_Anon: 5 kB\n";
        assert_eq!(parse_pss(text), Some(900 * 1024));
        assert_eq!(parse_pss("Rss: 10 kB\n"), None);
        assert_eq!(parse_pss("Pss: many kB\n"), None);
    }
}
