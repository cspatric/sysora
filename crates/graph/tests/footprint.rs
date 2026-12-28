#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;

use sysora_graph::{
    CgroupRecord, CgroupScan, Completeness, DescriptorReport, DescriptorScan, DeviceNumber,
    FileKey, FileRecord, FileScan, Graph, GraphSettings, Listing, MountKey, MountRecord, MountScan,
    ProcessKey, ProcessRecord, ProcessScan, Protocol, Scan, SocketKey, SocketRecord, SocketScan,
    SocketState, SocketTable,
};
use sysora_telemetry::Timestamp;

const PROCESSES: u32 = 6_000;
const SOCKETS: u64 = 12_000;
const MOUNTS: u32 = 100;
const FILES: u64 = 100;
const GROUPS: u64 = 500;
const HELD: u32 = 15;

fn resident_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap()
}

fn at(milliseconds: u64) -> Timestamp {
    Timestamp::from_unix_millis(milliseconds)
}

fn build_cgroups(graph: &mut Graph) {
    graph.apply(&Scan::Cgroups(CgroupScan {
        at: at(1_000),
        completeness: Completeness::Complete,
        records: (0..GROUPS)
            .map(|id| CgroupRecord {
                id: id + 1,
                path: if id == 0 {
                    "/".to_owned()
                } else {
                    format!("/g{}.slice/svc-{id}.service", id % 50)
                },
            })
            .collect(),
    }));
}

fn build_mounts_and_files(graph: &mut Graph) {
    let mounts: Vec<MountRecord> = (0..MOUNTS)
        .map(|id| MountRecord {
            key: MountKey { namespace: 1, id },
            device: DeviceNumber::new(8, id),
            mount_point: format!("/mnt/volume-{id}"),
            file_system: "ext4".to_owned(),
            source: format!("/dev/sd{id}"),
        })
        .collect();
    graph.apply(&Scan::Mounts(MountScan {
        at: at(1_000),
        namespace: 1,
        completeness: Completeness::Complete,
        mounts,
    }));
    let files: Vec<FileRecord> = (0..FILES)
        .map(|inode| FileRecord {
            key: FileKey { device: DeviceNumber::new(8, 1), inode },
            path: format!("/var/log/example/service-{inode}.log"),
        })
        .collect();
    graph.apply(&Scan::Files(FileScan {
        at: at(1_000),
        completeness: Completeness::Complete,
        files,
    }));
}

fn build_processes(graph: &mut Graph) {
    for chunk in (1..=PROCESSES).collect::<Vec<u32>>().chunks(500) {
        let records: Vec<ProcessRecord> = chunk
            .iter()
            .map(|pid| ProcessRecord {
                key: ProcessKey::new(*pid, u64::from(*pid) + 10),
                parent: Some(if *pid == 1 { 0 } else { pid / 2 }),
                name: format!("worker-{pid}"),
                state: 'S',
                cgroup: Some(format!(
                    "/g{}.slice/svc-{}.service",
                    u64::from(*pid) % 50,
                    1 + u64::from(*pid) % (GROUPS - 1)
                )),
            })
            .collect();
        graph.apply(&Scan::Processes(ProcessScan {
            at: at(2_000),
            listing: Listing::Truncated,
            completeness: Completeness::Partial { examined: 500, total: PROCESSES },
            records,
        }));
    }
}

fn build_sockets(graph: &mut Graph) {
    let remote = |inode: u64| -> SocketAddr {
        format!("198.51.100.{}:{}", inode % 250 + 1, 1_024 + inode % 40_000).parse().unwrap()
    };
    for chunk in (0..SOCKETS).collect::<Vec<u64>>().chunks(500) {
        let sockets: Vec<SocketRecord> = chunk
            .iter()
            .map(|inode| SocketRecord {
                key: SocketKey::new(1, *inode),
                protocol: Protocol::Tcp,
                local: format!("192.0.2.10:{}", 1_024 + inode % 60_000).parse().unwrap(),
                remote: remote(*inode),
                state: SocketState::Established,
            })
            .collect();
        graph.apply(&Scan::Sockets(SocketScan {
            at: at(3_000),
            tables: vec![SocketTable {
                netns: 1,
                completeness: Completeness::Partial { examined: 1, total: 2 },
                sockets,
            }],
        }));
    }
}

fn build_descriptors(graph: &mut Graph) {
    for chunk in (1..=PROCESSES).collect::<Vec<u32>>().chunks(250) {
        let reports: Vec<DescriptorReport> = chunk
            .iter()
            .map(|pid| DescriptorReport {
                process: ProcessKey::new(*pid, u64::from(*pid) + 10),
                sockets: (0..2_u64)
                    .map(|offset| SocketKey::new(1, (u64::from(*pid) * 2 + offset) % SOCKETS))
                    .collect(),
                mounts: (0..HELD / 2)
                    .map(|offset| MountKey { namespace: 1, id: (pid + offset) % MOUNTS })
                    .collect(),
                files: (0..HELD - HELD / 2)
                    .map(|offset| FileKey {
                        device: DeviceNumber::new(8, 1),
                        inode: u64::from(pid + offset) % FILES,
                    })
                    .collect(),
                complete: true,
            })
            .collect();
        graph.apply(&Scan::Descriptors(DescriptorScan {
            at: at(4_000),
            completeness: Completeness::Complete,
            reports,
        }));
    }
}

fn build(graph: &mut Graph) {
    build_cgroups(graph);
    build_mounts_and_files(graph);
    build_processes(graph);
    build_sockets(graph);
    build_descriptors(graph);
}

#[test]
fn a_graph_at_its_default_bounds_stays_inside_the_documented_budget() {
    let before = resident_kib();
    let mut graph = Graph::new(GraphSettings::default(), 5).unwrap();
    build(&mut graph);
    let after = resident_kib();
    let stats = graph.stats();
    let estimate_kib = u64::try_from(stats.estimated_bytes).unwrap() / 1024;
    let measured_kib = after.saturating_sub(before);
    println!(
        "entities {} edges {} open {} estimate {} KiB measured resident growth {} KiB",
        stats.entities, stats.edges, stats.open_edges, estimate_kib, measured_kib
    );
    assert!(stats.entities <= 20_000);
    assert!(stats.edges <= 100_000);
    assert!(stats.edges > 60_000, "the workload must be dense enough to matter: {}", stats.edges);
    assert!(stats.estimated_bytes <= 24 * 1024 * 1024);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
    assert!(
        measured_kib <= 24 * 1024,
        "resident growth {measured_kib} KiB is over the 24 MiB budget"
    );
    assert!(
        measured_kib * 2 <= estimate_kib * 3,
        "the estimate {estimate_kib} KiB understates {measured_kib} KiB by more than 1.5x"
    );
}
