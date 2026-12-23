use std::collections::HashSet;

use sysora_telemetry::{
    CapabilityState, Labels, Metric, Reason, ReasonCode, Sample, SeriesKey, count_as_f64, lossy_f64,
};

use super::detail::{FD_COUNT_CAP, SLOW_PSS_PASSES, SLOW_PSS_READ};
use super::rank::{self, Candidate};
use super::scanner::{PassStats, Scanner, Tier};
use super::settings::FAMILIES;
use super::table::Tracked;
use crate::buffer::SampleBuffer;
use crate::metric::{
    PROCESS_COUNT, PROCESS_CPU_CORES, PROCESS_IO_READ_BYTES_PER_SECOND,
    PROCESS_IO_WRITE_BYTES_PER_SECOND, PROCESS_MEMORY_GROWTH_BYTES_PER_SECOND,
    PROCESS_MEMORY_PSS_BYTES, PROCESS_MEMORY_RSS_BYTES, PROCESS_OPEN_FILES,
    PROCESS_SCAN_COVERAGE_PERCENT, PROCESS_SCAN_DURATION_SECONDS, PROCESS_SCAN_READS,
    PROCESS_THREADS,
};
use crate::{CollectContext, Note};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    Cpu,
    Rss,
    Pss,
    Growth,
    IoRead,
    IoWrite,
    OpenFiles,
    Threads,
}

impl Family {
    pub(crate) const ALL: [Self; FAMILIES] = [
        Self::Cpu,
        Self::Rss,
        Self::Pss,
        Self::Growth,
        Self::IoRead,
        Self::IoWrite,
        Self::OpenFiles,
        Self::Threads,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }

    fn metric(self) -> Metric {
        match self {
            Self::Cpu => PROCESS_CPU_CORES,
            Self::Rss => PROCESS_MEMORY_RSS_BYTES,
            Self::Pss => PROCESS_MEMORY_PSS_BYTES,
            Self::Growth => PROCESS_MEMORY_GROWTH_BYTES_PER_SECOND,
            Self::IoRead => PROCESS_IO_READ_BYTES_PER_SECOND,
            Self::IoWrite => PROCESS_IO_WRITE_BYTES_PER_SECOND,
            Self::OpenFiles => PROCESS_OPEN_FILES,
            Self::Threads => PROCESS_THREADS,
        }
    }

    fn value(self, entry: &Tracked, pass: u64) -> Option<f64> {
        let fresh = entry.examined == pass;
        let detailed = entry.detailed == pass;
        let positive = |value: f64| (value > 0.0).then_some(value);
        match self {
            Self::Cpu => entry.cores.filter(|_| fresh).and_then(positive),
            Self::Rss => fresh.then(|| lossy_f64(entry.rss)),
            Self::Pss => entry.pss.filter(|_| entry.weighed == pass).map(lossy_f64),
            Self::Growth => entry.growth.filter(|_| fresh).and_then(positive),
            Self::IoRead => {
                entry.io_rates.filter(|_| detailed).and_then(|rates| positive(rates.read))
            }
            Self::IoWrite => {
                entry.io_rates.filter(|_| detailed).and_then(|rates| positive(rates.write))
            }
            Self::OpenFiles => entry.fds.filter(|_| detailed).map(f64::from),
            Self::Threads => fresh.then(|| f64::from(entry.threads)),
        }
    }
}

fn series_labels(pid: u32, entry: &Tracked) -> Labels {
    Labels::single("pid", pid.to_string())
        .with("start", entry.start.to_string())
        .with("name", entry.name.to_string())
}

fn signal(metric: &Metric, state: CapabilityState, reason: Reason) -> Note {
    Note::Signal { key: SeriesKey::new(metric.shared_name(), Labels::new()), state, reason }
}

struct TierReport<'a> {
    what: &'a str,
    tier: &'a Tier,
    planned: usize,
    skipped: usize,
    slow: Option<String>,
}

fn tier_note(metrics: &[&Metric], report: &TierReport<'_>, notes: &mut Vec<Note>) {
    let TierReport { what, tier, planned, skipped, slow } = report;
    if tier.denied == 0 && *skipped == 0 && slow.is_none() {
        return;
    }
    let mut parts = Vec::new();
    if tier.denied > 0 {
        parts.push(format!(
            "cannot read {what} of {} of {} candidate processes: permission denied",
            tier.denied,
            tier.attempted()
        ));
    }
    if *skipped > 0 {
        parts.push(format!(
            "the time budget ended before {skipped} of {planned} selected processes were read"
        ));
    }
    parts.extend(slow.clone());
    let (state, code) = if tier.denied > 0 {
        let state = if tier.ok == 0 { CapabilityState::Denied } else { CapabilityState::Degraded };
        (state, ReasonCode::PermissionDenied)
    } else {
        (CapabilityState::Degraded, ReasonCode::Limited)
    };
    let detail = parts.join("; ");
    for metric in metrics {
        notes.push(signal(metric, state, Reason::new(code, detail.clone())));
    }
}

impl Scanner {
    pub(super) fn emit(
        &mut self,
        context: &CollectContext<'_>,
        stats: &mut PassStats,
    ) -> Vec<Sample> {
        let mut buffer = SampleBuffer::new(context.at);
        let pass = self.pass;
        let mut emitted = 0;
        for family in Family::ALL {
            let known: HashSet<(u32, u64)> =
                self.incumbents[family.index()].iter().copied().collect();
            let candidates: Vec<Candidate> = self
                .tracked
                .iter()
                .filter_map(|(pid, entry)| {
                    let value = family.value(entry, pass)?;
                    Some(Candidate {
                        pid: *pid,
                        value,
                        incumbent: known.contains(&(*pid, entry.start)),
                    })
                })
                .collect();
            let picked = rank::pick(candidates, self.settings.top_k);
            let mut next = Vec::with_capacity(picked.len());
            for candidate in &picked {
                let Some(entry) = self.tracked.get(&candidate.pid) else { continue };
                buffer.labeled(
                    &family.metric(),
                    &series_labels(candidate.pid, entry),
                    candidate.value,
                );
                next.push((candidate.pid, entry.start));
                emitted += 1;
            }
            self.incumbents[family.index()] = next;
        }
        if !stats.truncated {
            buffer.gauge(&PROCESS_COUNT, count_as_f64(stats.listed));
        }
        let coverage = if stats.listed == 0 {
            100.0
        } else {
            count_as_f64(stats.attempted()) / count_as_f64(stats.listed) * 100.0
        };
        buffer.gauge(&PROCESS_SCAN_COVERAGE_PERCENT, coverage.min(100.0));
        buffer.gauge(&PROCESS_SCAN_DURATION_SECONDS, stats.duration.as_secs_f64());
        buffer.gauge(&PROCESS_SCAN_READS, count_as_f64(stats.reads));
        stats.emitted = emitted;
        buffer.finish()
    }

    pub(super) fn notes(&self, stats: &PassStats) -> Vec<Note> {
        let mut notes = Vec::new();
        let detail =
            |what, tier, planned, skipped| TierReport { what, tier, planned, skipped, slow: None };
        tier_note(
            &[&PROCESS_IO_READ_BYTES_PER_SECOND, &PROCESS_IO_WRITE_BYTES_PER_SECOND],
            &detail("io", &stats.io, stats.detail_planned, stats.detail_skipped),
            &mut notes,
        );
        tier_note(
            &[&PROCESS_OPEN_FILES],
            &detail(
                "the descriptor directory",
                &stats.fds,
                stats.detail_planned,
                stats.detail_skipped,
            ),
            &mut notes,
        );
        let slow = (stats.pss_slow > 0).then(|| {
            format!(
                "smaps_rollup took longer than {} ms for {} processes, which are skipped for {} passes",
                SLOW_PSS_READ.as_millis(),
                stats.pss_slow,
                SLOW_PSS_PASSES
            )
        });
        tier_note(
            &[&PROCESS_MEMORY_PSS_BYTES],
            &TierReport {
                what: "smaps_rollup",
                tier: &stats.pss,
                planned: stats.pss_planned,
                skipped: stats.pss_skipped,
                slow,
            },
            &mut notes,
        );
        let mut limits = Vec::new();
        if stats.truncated {
            limits.push(format!(
                "the process listing stopped at {} entries (max_listed is {} or the time budget ended)",
                stats.listed, self.settings.max_listed
            ));
        }
        if stats.attempted() < stats.listed {
            limits.push(format!(
                "examined {} of {} processes this pass, the rest are read in rotation (max_reads is {})",
                stats.attempted(),
                stats.listed,
                self.settings.max_reads
            ));
        }
        if stats.untracked > 0 {
            limits.push(format!(
                "{} processes were not tracked because max_tracked is {}",
                stats.untracked, self.settings.max_tracked
            ));
        }
        if stats.fd_capped > 0 {
            limits.push(format!(
                "descriptor counts stop at {FD_COUNT_CAP} for {} processes",
                stats.fd_capped
            ));
        }
        if !limits.is_empty() {
            notes.push(Note::Degrade(Reason::new(ReasonCode::Limited, limits.join("; "))));
        } else if stats.stat.denied > 0 {
            notes.push(Note::Degrade(Reason::new(
                ReasonCode::PermissionDenied,
                format!("cannot read stat of {} processes", stats.stat.denied),
            )));
        }
        notes
    }
}
