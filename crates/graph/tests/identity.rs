#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, HashSet};

use sysora_fixtures::Rng;
use sysora_graph::{
    Completeness, EntityKey, Graph, GraphSettings, Listing, ProcessKey, ProcessRecord, ProcessScan,
    Relation, Scan,
};
use sysora_telemetry::Timestamp;

const PID_MAX: u32 = 48;

struct Simulated {
    started: u64,
    parent: u32,
}

struct Host {
    rng: Rng,
    ticks: u64,
    next_pid: u32,
    processes: BTreeMap<u32, Simulated>,
    ever: HashSet<(u32, u64)>,
}

impl Host {
    fn new(seed: u64) -> Self {
        let mut processes = BTreeMap::new();
        processes.insert(1, Simulated { started: 1, parent: 0 });
        let mut ever = HashSet::new();
        ever.insert((1, 1));
        Self { rng: Rng::new(seed), ticks: 10, next_pid: 2, processes, ever }
    }

    fn spawn(&mut self) {
        for _ in 0..PID_MAX {
            let pid = self.next_pid;
            self.next_pid = if self.next_pid >= PID_MAX { 2 } else { self.next_pid + 1 };
            if self.processes.contains_key(&pid) {
                continue;
            }
            let live: Vec<u32> = self.processes.keys().copied().collect();
            let parent = *self.rng.pick(&live).unwrap_or(&1);
            self.processes.insert(pid, Simulated { started: self.ticks, parent });
            self.ever.insert((pid, self.ticks));
            return;
        }
    }

    fn exit(&mut self, pid: u32) {
        if pid == 1 {
            return;
        }
        self.processes.remove(&pid);
        for process in self.processes.values_mut() {
            if process.parent == pid {
                process.parent = 1;
            }
        }
    }

    fn advance(&mut self) {
        self.ticks += self.rng.range(1, 40);
        for _ in 0..self.rng.range(0, 6) {
            self.spawn();
        }
        let live: Vec<u32> = self.processes.keys().copied().filter(|pid| *pid != 1).collect();
        for pid in live {
            if self.rng.chance(0.18) {
                self.exit(pid);
            }
        }
    }

    fn record(&self, pid: u32) -> ProcessRecord {
        let process = &self.processes[&pid];
        ProcessRecord {
            key: ProcessKey::new(pid, process.started),
            parent: Some(process.parent),
            name: format!("p{pid}"),
            state: 'S',
            cgroup: None,
        }
    }

    fn scan(&mut self, fraction: f64, complete_listing: bool) -> (Scan, Vec<u32>) {
        let pids: Vec<u32> = self.processes.keys().copied().collect();
        let mut chosen: Vec<u32> =
            pids.iter().copied().filter(|_| self.rng.chance(fraction)).collect();
        self.rng.shuffle(&mut chosen);
        let records: Vec<ProcessRecord> = chosen.iter().map(|pid| self.record(*pid)).collect();
        let listing =
            if complete_listing { Listing::Complete(pids.clone()) } else { Listing::Truncated };
        let completeness = Completeness::partial(
            u32::try_from(records.len()).unwrap(),
            u32::try_from(pids.len()).unwrap(),
        );
        let at = Timestamp::from_unix_millis(self.ticks * 10);
        (Scan::Processes(ProcessScan { at, listing, completeness, records }), chosen)
    }
}

fn live_process_keys(graph: &Graph) -> Vec<ProcessKey> {
    let mut keys: Vec<ProcessKey> = graph
        .entities()
        .filter(|entity| entity.is_live())
        .filter_map(|entity| match &entity.key {
            EntityKey::Process(key) => Some(*key),
            _ => None,
        })
        .collect();
    keys.sort();
    keys
}

fn check_no_conflation(graph: &Graph, host: &Host) {
    let live = live_process_keys(graph);
    let pids: HashSet<u32> = live.iter().map(|key| key.pid).collect();
    assert_eq!(pids.len(), live.len(), "two live entities share a pid: {live:?}");
    for key in &live {
        assert!(host.ever.contains(&(key.pid, key.started)), "phantom identity {key}");
    }
    for entity in graph.entities() {
        if let EntityKey::Process(key) = &entity.key {
            assert!(host.ever.contains(&(key.pid, key.started)), "phantom identity {key}");
        }
    }
}

fn check_exact(graph: &Graph, host: &Host) {
    let expected: Vec<ProcessKey> = host
        .processes
        .iter()
        .map(|(pid, process)| ProcessKey::new(*pid, process.started))
        .collect();
    let mut expected_sorted = expected.clone();
    expected_sorted.sort();
    assert_eq!(live_process_keys(graph), expected_sorted);
    for (pid, process) in &host.processes {
        let child =
            graph.find(&EntityKey::Process(ProcessKey::new(*pid, process.started))).unwrap();
        let parent = graph.parent_of(child.id);
        if *pid == 1 {
            assert!(parent.is_none());
            continue;
        }
        let truth = &host.processes[&process.parent];
        let expected_parent = graph
            .find(&EntityKey::Process(ProcessKey::new(process.parent, truth.started)))
            .unwrap()
            .id;
        assert_eq!(parent, Some(expected_parent), "wrong parent for pid {pid}");
    }
    let open: usize =
        graph.edges().filter(|edge| edge.relation == Relation::ParentOf && edge.is_open()).count();
    assert_eq!(open, host.processes.len() - 1);
}

#[test]
fn identity_survives_pid_reuse_under_random_lifecycles_and_partial_scans() {
    for seed in 0..40_u64 {
        let mut host = Host::new(seed + 1_000);
        let settings =
            GraphSettings { max_entities: 400, max_edges: 2_000, ..GraphSettings::default() };
        let mut graph = Graph::new(settings, seed).unwrap();
        let mut reused = 0_u32;
        for round in 0..150 {
            host.advance();
            let full = round % 5 == 4;
            let fraction = if full { 1.0 } else { host.rng.unit() };
            let listing_complete = full || host.rng.chance(0.3);
            let before: HashSet<u32> =
                live_process_keys(&graph).iter().map(|key| key.pid).collect();
            let (scan, chosen) = host.scan(fraction, listing_complete);
            graph.apply(&scan);
            check_no_conflation(&graph, &host);
            for pid in &chosen {
                let process = &host.processes[pid];
                let entity = graph
                    .find(&EntityKey::Process(ProcessKey::new(*pid, process.started)))
                    .unwrap();
                assert!(entity.is_live());
                assert_eq!(graph.process_by_pid(*pid).unwrap().id, entity.id);
                if before.contains(pid) {
                    reused += 1;
                }
            }
            if full {
                check_exact(&graph, &host);
            }
        }
        assert!(reused > 0, "seed {seed} never rescanned a known pid");
    }
}

#[test]
fn a_reused_pid_never_inherits_the_old_processes_edges() {
    let mut graph = Graph::new(GraphSettings::default(), 1).unwrap();
    let record = |pid: u32, parent: u32, started: u64| ProcessRecord {
        key: ProcessKey::new(pid, started),
        parent: Some(parent),
        name: "x".to_owned(),
        state: 'S',
        cgroup: None,
    };
    let scan = |at: u64, records: Vec<ProcessRecord>| {
        let pids = records.iter().map(|record| record.key.pid).collect();
        Scan::Processes(ProcessScan {
            at: Timestamp::from_unix_millis(at),
            listing: Listing::Complete(pids),
            completeness: Completeness::Complete,
            records,
        })
    };
    graph.apply(&scan(1_000, vec![record(1, 0, 1), record(10, 1, 100), record(11, 10, 150)]));
    let old = graph.process_by_pid(10).unwrap().id;
    assert_eq!(graph.children_of(old).len(), 1);
    graph.apply(&scan(100_000, vec![record(1, 0, 1), record(10, 1, 7_000)]));
    let fresh = graph.process_by_pid(10).unwrap().id;
    assert_ne!(old, fresh);
    assert_eq!(graph.children_of(fresh).len(), 0);
    assert!(!graph.get(old).unwrap().is_live());
}
