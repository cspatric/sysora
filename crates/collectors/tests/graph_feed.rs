#![allow(clippy::unwrap_used, clippy::cast_precision_loss)]

use std::collections::BTreeSet;
use std::time::Duration;

use sysora_collectors::{CollectorKind, CollectorsSettings};
use sysora_fixtures::{FakeHost, FdTarget, ProcessSpec, Rng, SocketSpec, Transport};
use sysora_fixtures::{TCP_ESTABLISHED, write_socket_tables};
use sysora_graph::{EntityKey, Graph, GraphSettings, ProcessKey, Relation, SocketKey};
use sysora_telemetry::Timestamp;

const NETNS: u64 = 4_026_531_840;
const CGROUPS: [&str; 4] =
    ["/", "/system.slice/a.service", "/system.slice/b.service", "/user.slice"];

type Tuple = (Relation, String, String);

struct World {
    host: FakeHost,
    specs: Vec<ProcessSpec>,
    sockets: Vec<SocketSpec>,
}

fn socket(inode: u64, port: u16) -> SocketSpec {
    SocketSpec {
        transport: Transport::Tcp,
        local: "192.0.2.10".parse().unwrap(),
        local_port: port,
        remote: "198.51.100.7".parse().unwrap(),
        remote_port: 443,
        state: TCP_ESTABLISHED,
        inode,
        uid: 0,
    }
}

fn build(rng: &mut Rng, count: u32, denied: bool) -> World {
    let mut host = FakeHost::new().unwrap();
    host.write("sys/fs/cgroup/cgroup.controllers", "memory pids\n").unwrap();
    for path in CGROUPS.iter().filter(|path| **path != "/") {
        host.write(format!("sys/fs/cgroup{path}/memory.current"), "100\n").unwrap();
    }
    host.write("sys/fs/cgroup/memory.current", "1000\n").unwrap();
    host.write("proc/self/statm", "5000 1000 200 50 0 800 0\n").unwrap();
    host.write(
        "proc/self/stat",
        "1234 (agent) S 1 1234 1234 0 -1 4194560 500 0 0 0 100 50 0 0 20 0 8 0 100\n",
    )
    .unwrap();
    host.write("proc/self/status", "Name:\tagent\nThreads:\t6\n").unwrap();
    let mut specs = Vec::new();
    let mut sockets = Vec::new();
    for index in 0..count {
        let pid = 100 + index;
        let parent =
            if index == 0 { 1 } else { 100 + u32::try_from(rng.below(u64::from(index))).unwrap() };
        let mut spec = ProcessSpec::new(pid, parent, "worker");
        (*rng.pick(&CGROUPS).unwrap()).clone_into(&mut spec.cgroup);
        for _ in 0..rng.below(4) {
            let inode = 50_000 + u64::from(pid) * 10 + sockets.len() as u64 % 10;
            let inode = inode + 1_000_000 * sockets.len() as u64;
            sockets.push(socket(inode, 20_000 + u16::try_from(sockets.len() % 40_000).unwrap()));
            spec.fds.push(FdTarget::Socket(inode));
        }
        specs.push(spec);
    }
    let init = ProcessSpec::new(1, 0, "init");
    init.write(&mut host).unwrap();
    for spec in &specs {
        spec.write(&mut host).unwrap();
        write_socket_tables(&mut host, &format!("proc/{}/net", spec.pid), &sockets).unwrap();
        if denied && spec.pid % 5 == 0 {
            host.deny(format!("proc/{}/fd", spec.pid)).unwrap();
        }
    }
    World { host, specs, sockets }
}

fn settings() -> CollectorsSettings {
    let mut settings = CollectorsSettings {
        enabled: [CollectorKind::Process, CollectorKind::Cgroup].into(),
        ..CollectorsSettings::default()
    };
    settings.process.scan = true;
    settings.process.every = 1;
    settings.process.detail = 0;
    settings.process.pss = 0;
    settings.process.mounts = false;
    settings.process.descriptors = 1_024;
    settings.process.max_reads = 65_536;
    settings.process.time_budget = Duration::from_secs(5);
    settings.cgroup.include_self = false;
    settings.cgroup.discovery.enabled = true;
    settings.cgroup.discovery.every = 1;
    settings.cgroup.discovery.top = 0;
    settings
}

fn truth(graph: &Graph, world: &World, readable: impl Fn(&ProcessSpec) -> bool) -> BTreeSet<Tuple> {
    let mut set = BTreeSet::new();
    let present: BTreeSet<u32> = world.specs.iter().map(|spec| spec.pid).chain([1]).collect();
    if let Some(root) = graph.cgroup_by_path("/") {
        let init = EntityKey::Process(ProcessKey::new(1, 1_001));
        set.insert((
            Relation::MemberOf,
            format!("{init:?}"),
            format!("{:?}", graph.key_of(root.id).unwrap()),
        ));
    }
    for spec in &world.specs {
        let me = format!("{:?}", EntityKey::Process(ProcessKey::new(spec.pid, spec.start_ticks)));
        if present.contains(&spec.parent) {
            let parent = world.specs.iter().find(|other| other.pid == spec.parent);
            let start = parent.map_or(1_001, |other| other.start_ticks);
            let key = EntityKey::Process(ProcessKey::new(spec.parent, start));
            set.insert((Relation::ParentOf, format!("{key:?}"), me.clone()));
        }
        if let Some(cgroup) = graph.cgroup_by_path(&spec.cgroup) {
            let key = graph.key_of(cgroup.id).unwrap();
            set.insert((Relation::MemberOf, me.clone(), format!("{key:?}")));
        }
        if readable(spec) {
            for fd in &spec.fds {
                if let FdTarget::Socket(inode) = fd {
                    let key = EntityKey::Socket(SocketKey::new(NETNS, *inode));
                    set.insert((Relation::Owns, me.clone(), format!("{key:?}")));
                }
            }
        }
    }
    set
}

fn observed(graph: &Graph) -> BTreeSet<Tuple> {
    graph
        .edges()
        .filter(sysora_graph::Edge::is_open)
        .filter(|edge| {
            matches!(edge.relation, Relation::ParentOf | Relation::MemberOf | Relation::Owns)
        })
        .map(|edge| {
            (
                edge.relation,
                format!("{:?}", graph.key_of(edge.from).unwrap()),
                format!("{:?}", graph.key_of(edge.to).unwrap()),
            )
        })
        .collect()
}

fn run(seed: u64, denied: bool, churn: bool) -> (usize, usize, usize) {
    let mut rng = Rng::new(seed);
    let count = 30 + u32::try_from(rng.below(120)).unwrap();
    let mut world = build(&mut rng, count, denied);
    let mut collectors = settings().build();
    let mut graph = Graph::new(GraphSettings::default(), seed).unwrap();
    let rounds = 3;
    for round in 0..rounds {
        if churn && round == 2 {
            let victims: Vec<u32> =
                world.specs.iter().filter(|s| s.pid % 7 == 0).map(|s| s.pid).collect();
            for spec in world.specs.iter_mut().filter(|s| victims.contains(&s.parent)) {
                spec.parent = 1;
                spec.write(&mut world.host).unwrap();
            }
            for pid in victims {
                world.host.remove(format!("proc/{pid}")).unwrap();
                let mut reborn = ProcessSpec::new(pid, 1, "reborn");
                reborn.start_ticks = 900_000 + u64::from(pid);
                CGROUPS[1].clone_into(&mut reborn.cgroup);
                reborn.write(&mut world.host).unwrap();
                write_socket_tables(&mut world.host, &format!("proc/{pid}/net"), &world.sockets)
                    .unwrap();
                let index = world.specs.iter().position(|s| s.pid == pid).unwrap();
                world.specs[index] = reborn;
            }
        }
        let paths = world.host.paths();
        let report = collectors.collect_with_elapsed(
            &paths,
            Timestamp::from_unix_millis(round * 10_000),
            Duration::from_secs(round * 10),
        );
        graph.apply_all(&report.scans);
    }
    let expected = truth(&graph, &world, |spec| !(denied && spec.pid % 5 == 0));
    let found = observed(&graph);
    let hits = expected.intersection(&found).count();
    (hits, expected.len(), found.len())
}

fn measure(denied: bool, churn: bool) -> (f64, f64) {
    let (mut hits, mut expected, mut found) = (0, 0, 0);
    for seed in 1..=12 {
        let (h, e, f) = run(seed, denied, churn);
        hits += h;
        expected += e;
        found += f;
    }
    (hits as f64 / expected as f64, hits as f64 / found as f64)
}

#[test]
fn observed_edges_meet_the_recall_and_precision_targets_on_generated_hosts() {
    let (recall, precision) = measure(false, false);
    assert!(recall >= 0.95, "recall {recall}");
    assert!(precision >= 0.99, "precision {precision}");
}

#[test]
fn a_reused_pid_and_unreadable_descriptor_tables_do_not_create_false_edges() {
    let (recall, precision) = measure(true, true);
    assert!(recall >= 0.95, "recall {recall}");
    assert!(precision >= 0.99, "precision {precision}");
}
