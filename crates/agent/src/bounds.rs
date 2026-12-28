use sysora_event_engine::MAX_OWNERS;

use crate::flow::RECORD_BYTES_ESTIMATE;
use crate::history::MAX_BASELINE_BYTES;
use crate::{Config, SinkConfig};

pub const POINT_BYTES: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundKind {
    Queue,
    Buffer,
    Cap,
}

impl BoundKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Buffer => "buffer",
            Self::Cap => "cap",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub name: &'static str,
    pub kind: BoundKind,
    pub limit: u64,
    pub unit: &'static str,
    pub memory_bytes: u64,
    pub when_full: &'static str,
    pub counted_in: &'static str,
}

fn number(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

pub fn bounds(config: &Config) -> Vec<Bound> {
    let mut list = core_bounds(config);
    list.extend(collector_bounds(config));
    list.extend(optional_bounds(config));
    list
}

fn core_bounds(config: &Config) -> Vec<Bound> {
    let store = &config.store;
    let series = number(store.max_series);
    let points = number(store.capacity_per_series.get());
    vec![
        Bound {
            name: "store.max_series",
            kind: BoundKind::Cap,
            limit: series,
            unit: "series",
            memory_bytes: series.saturating_mul(points).saturating_mul(POINT_BYTES),
            when_full: "a sample for a new series is rejected",
            counted_in: "agent.samples_rejected_total",
        },
        Bound {
            name: "store.capacity_per_series",
            kind: BoundKind::Buffer,
            limit: points,
            unit: "points per series",
            memory_bytes: 0,
            when_full: "the oldest point is overwritten",
            counted_in: "by design, not counted",
        },
        Bound {
            name: "store.owners",
            kind: BoundKind::Cap,
            limit: number(MAX_OWNERS),
            unit: "owners",
            memory_bytes: 0,
            when_full: "samples of a new owner are stored but have no quota",
            counted_in: "by design, not counted",
        },
        Bound {
            name: "flow.sink_queue_records",
            kind: BoundKind::Queue,
            limit: number(config.flow.sink_queue_records),
            unit: "records per sink",
            memory_bytes: number(config.flow.sink_queue_records)
                .saturating_mul(RECORD_BYTES_ESTIMATE)
                .saturating_mul(number(config.sinks.len().max(1))),
            when_full: "the oldest or the newest record is dropped, as flow.drop says",
            counted_in: "agent.sink_dropped_total",
        },
        Bound {
            name: "observers.incidents.max_members",
            kind: BoundKind::Cap,
            limit: number(config.observers.incidents.max_members),
            unit: "findings per incident",
            memory_bytes: 0,
            when_full: "the oldest cleared finding leaves the incident, or the new finding is left out when all are active",
            counted_in: "by design, not counted",
        },
        Bound {
            name: "governor.recent_changes",
            kind: BoundKind::Buffer,
            limit: number(crate::agent::RECENT_CHANGES),
            unit: "level changes",
            memory_bytes: 0,
            when_full: "the oldest change is forgotten, the series keep the total",
            counted_in: "agent.governor_transitions_total",
        },
        Bound {
            name: "models.memory_budget_mb",
            kind: BoundKind::Cap,
            limit: config.models.memory_budget_mb,
            unit: "MiB",
            memory_bytes: config.models.memory_budget_mb.saturating_mul(1024 * 1024),
            when_full: "the model that does not fit is rejected",
            counted_in: "agent.models_rejected",
        },
        Bound {
            name: "store.baselines.read_limit",
            kind: BoundKind::Cap,
            limit: MAX_BASELINE_BYTES,
            unit: "bytes",
            memory_bytes: 0,
            when_full: "the file is not parsed and is ignored with the reason",
            counted_in: "the baselines state in the status file",
        },
    ]
}

fn collector_bounds(config: &Config) -> Vec<Bound> {
    let collectors = &config.collectors;
    let mut list = Vec::new();
    for (name, limit, unit) in [
        ("collectors.filesystem.max_mounts", collectors.filesystem.max_mounts, "mounts"),
        ("collectors.cgroup.max_cgroups", collectors.cgroup.max_cgroups, "cgroups"),
        ("collectors.disk.max_devices", collectors.disk.max_devices, "devices"),
        ("collectors.network.max_interfaces", collectors.network.max_interfaces, "interfaces"),
    ] {
        list.push(Bound {
            name,
            kind: BoundKind::Cap,
            limit: number(limit),
            unit,
            memory_bytes: 0,
            when_full: "the items beyond it are not measured",
            counted_in: "agent.caps_hit_total",
        });
    }
    list
}

fn optional_bounds(config: &Config) -> Vec<Bound> {
    let store = &config.store;
    let mut list = Vec::new();
    if store.owner_quota > 0 {
        list.push(Bound {
            name: "store.owner_quota",
            kind: BoundKind::Cap,
            limit: number(store.owner_quota),
            unit: "series per owner",
            memory_bytes: 0,
            when_full: "a sample for a new series of that owner is rejected",
            counted_in: "agent.caps_hit_total",
        });
    }
    if store.tiers.enabled {
        let tiers = store.tiers.tier_config();
        list.push(Bound {
            name: "store.tiers.max_series",
            kind: BoundKind::Cap,
            limit: number(tiers.max_series),
            unit: "series",
            memory_bytes: number(tiers.declared_bytes()),
            when_full: "the series is not tiered",
            counted_in: "agent.caps_hit_total",
        });
        list.push(Bound {
            name: "store.tiers.buckets",
            kind: BoundKind::Buffer,
            limit: tiers.specs.iter().map(|spec| number(spec.capacity)).sum(),
            unit: "buckets per series",
            memory_bytes: 0,
            when_full: "the oldest bucket is overwritten",
            counted_in: "by design, not counted",
        });
    }
    if config.recorder.enabled {
        list.push(Bound {
            name: "recorder.max_bytes",
            kind: BoundKind::Buffer,
            limit: config.recorder.max_bytes,
            unit: "bytes per file",
            memory_bytes: 0,
            when_full: "the file rotates and the oldest one beyond recorder.keep is deleted",
            counted_in: "by design, not counted",
        });
    }
    if let Some(bytes) = config
        .sinks
        .iter()
        .filter_map(|sink| match sink {
            SinkConfig::File { max_bytes, .. } => Some(*max_bytes),
            SinkConfig::Stdout {} => None,
        })
        .max()
    {
        list.push(Bound {
            name: "sinks.max_bytes",
            kind: BoundKind::Buffer,
            limit: bytes,
            unit: "bytes per file",
            memory_bytes: 0,
            when_full: "the file rotates and the oldest one beyond keep is deleted",
            counted_in: "by design, not counted",
        });
    }
    list
}

pub fn declared_memory_bytes(config: &Config) -> u64 {
    bounds(config)
        .iter()
        .filter(|bound| bound.name != "models.memory_budget_mb")
        .map(|bound| bound.memory_bytes)
        .fold(0, u64::saturating_add)
}
