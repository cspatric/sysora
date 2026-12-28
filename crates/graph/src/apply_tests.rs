use std::time::Duration;

use crate::testing::{
    at, complete, edges_of, graph, graph_with, id_of, process_key, processes, record, socket, table,
};
use crate::{
    CgroupRecord, CgroupScan, Completeness, DescriptorReport, DescriptorScan, DeviceNumber,
    EdgeState, EntityKey, FileKey, FileRecord, FileScan, GraphSettings, Listing, MountKey,
    MountRecord, MountScan, PeerAddresses, Presence, Protocol, Relation, Scan, SocketKey,
    SocketScan, SocketState, Unavailable,
};

const CONTAINER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn a_process_scan_creates_entities_with_attributes_and_parent_edges() {
    let mut graph = graph();
    let report = graph.apply(&complete(
        1_000,
        vec![record(1, 0, 10, None), record(20, 1, 50, None), record(21, 20, 60, None)],
    ));
    assert_eq!(report.entities_added, 3);
    assert_eq!(report.edges_opened, 2);
    assert_eq!(
        edges_of(&graph, Relation::ParentOf),
        vec![
            ("process:1@10".to_owned(), "process:20@50".to_owned()),
            ("process:20@50".to_owned(), "process:21@60".to_owned()),
        ]
    );
    let entity = graph.find(&process_key(20, 50)).unwrap();
    assert_eq!(entity.attributes.get(crate::Attribute::Name), Some("proc20"));
    assert_eq!(entity.attributes.get(crate::Attribute::State), Some("S"));
    assert_eq!(entity.first_seen, at(1_000));
}

#[test]
fn a_repeated_scan_refreshes_instead_of_duplicating() {
    let mut graph = graph();
    let records = vec![record(1, 0, 10, None), record(20, 1, 50, None)];
    graph.apply(&complete(1_000, records.clone()));
    let report = graph.apply(&complete(2_000, records));
    assert_eq!(report.entities_added, 0);
    assert_eq!(report.edges_opened, 0);
    assert_eq!(report.edges_refreshed, 1);
    assert_eq!(graph.stats().live_entities, 2);
    assert_eq!(graph.find(&process_key(20, 50)).unwrap().last_seen, at(2_000));
}

#[test]
fn a_reused_pid_is_a_new_entity_and_the_old_one_ends() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(500, 1, 100, None)]));
    let old = id_of(&graph, &process_key(500, 100));
    graph.apply(&complete(70_000, vec![record(1, 0, 10, None), record(500, 1, 9_000, None)]));
    let new = id_of(&graph, &process_key(500, 9_000));
    assert_ne!(old, new);
    let old_entity = graph.get(old).unwrap();
    assert_eq!(old_entity.ended, Some(at(70_000)));
    assert!(graph.get(new).unwrap().is_live());
    assert_eq!(graph.process_by_pid(500).unwrap().id, new);
    assert_eq!(graph.parent_of(new), graph.process_by_pid(1).map(|entity| entity.id));
}

#[test]
fn a_partial_listing_never_ends_processes() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(20, 1, 50, None)]));
    graph.apply(&processes(2_000, Listing::Truncated, vec![record(1, 0, 10, None)]));
    assert!(graph.find(&process_key(20, 50)).unwrap().is_live());
    graph.apply(&processes(
        3_000,
        Listing::Unavailable(Unavailable::Denied),
        vec![record(1, 0, 10, None)],
    ));
    assert!(graph.find(&process_key(20, 50)).unwrap().is_live());
}

#[test]
fn a_complete_listing_ends_the_processes_it_no_longer_contains() {
    let mut graph = graph_with(GraphSettings {
        short_lived: Duration::from_millis(1),
        ..GraphSettings::default()
    });
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(20, 1, 50, None)]));
    let child = id_of(&graph, &process_key(20, 50));
    let report = graph.apply(&processes(
        61_000,
        Listing::Complete(vec![1, 20]),
        vec![record(1, 0, 10, None)],
    ));
    assert_eq!(report.entities_ended, 0);
    let report =
        graph.apply(&processes(121_000, Listing::Complete(vec![1]), vec![record(1, 0, 10, None)]));
    assert_eq!(report.entities_ended, 1);
    let entity = graph.get(child).unwrap();
    assert_eq!(entity.ended, Some(at(121_000)));
    assert_eq!(entity.presence_at(at(130_000)), Presence::Absent);
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 0);
    assert!(graph.process_by_pid(20).is_none());
}

#[test]
fn short_lived_children_fold_into_their_parent() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(20, 1, 50, None)]));
    let parent = id_of(&graph, &process_key(1, 10));
    let report =
        graph.apply(&processes(5_000, Listing::Complete(vec![1]), vec![record(1, 0, 10, None)]));
    assert_eq!(report.entities_folded, 1);
    assert!(graph.find(&process_key(20, 50)).is_none());
    assert_eq!(graph.get(parent).unwrap().folded_children, 1);
    assert_eq!(graph.counters().folded, 1);
}

#[test]
fn a_parent_that_started_after_the_child_is_not_a_parent() {
    let mut graph = graph();
    let report =
        graph.apply(&complete(1_000, vec![record(5, 0, 900, None), record(6, 5, 100, None)]));
    assert_eq!(report.unresolved_parents, 1);
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 0);
    assert_eq!(graph.counters().unresolved_parents, 1);
}

#[test]
fn a_parent_scanned_later_is_linked_on_the_next_scan() {
    let mut graph = graph();
    graph.apply(&processes(1_000, Listing::Truncated, vec![record(20, 1, 50, None)]));
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 0);
    graph.apply(&processes(2_000, Listing::Truncated, vec![record(1, 0, 10, None)]));
    graph.apply(&processes(3_000, Listing::Truncated, vec![record(20, 1, 50, None)]));
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 1);
}

#[test]
fn reparenting_closes_the_old_edge_and_opens_the_new_one() {
    let mut graph = graph();
    graph.apply(&complete(
        1_000,
        vec![record(1, 0, 10, None), record(2, 1, 20, None), record(30, 2, 100, None)],
    ));
    graph.apply(&complete(
        2_000,
        vec![record(1, 0, 10, None), record(2, 1, 20, None), record(30, 1, 100, None)],
    ));
    assert_eq!(
        edges_of(&graph, Relation::ParentOf),
        vec![
            ("process:1@10".to_owned(), "process:2@20".to_owned()),
            ("process:1@10".to_owned(), "process:30@100".to_owned()),
        ]
    );
    let closed = graph
        .edges()
        .filter(|edge| edge.relation == Relation::ParentOf && edge.state == EdgeState::Closed)
        .count();
    assert_eq!(closed, 1);
}

fn cgroups(time: u64, completeness: Completeness, records: &[(u64, &str)]) -> Scan {
    Scan::Cgroups(CgroupScan {
        at: at(time),
        completeness,
        records: records
            .iter()
            .map(|(id, path)| CgroupRecord { id: *id, path: (*path).to_owned() })
            .collect(),
    })
}

#[test]
fn cgroups_form_a_tree_with_derived_units_and_containers() {
    let mut graph = graph();
    let container_path = format!("/system.slice/runtime-{CONTAINER}.scope");
    graph.apply(&cgroups(
        1_000,
        Completeness::Complete,
        &[
            (1, "/"),
            (2, "/system.slice"),
            (3, "/system.slice/ssh.service"),
            (4, container_path.as_str()),
        ],
    ));
    assert_eq!(edges_of(&graph, Relation::SubgroupOf).len(), 3);
    assert_eq!(
        edges_of(&graph, Relation::InUnit),
        vec![
            ("cgroup:2".to_owned(), "unit:system.slice".to_owned()),
            ("cgroup:3".to_owned(), "unit:ssh.service".to_owned()),
            ("cgroup:4".to_owned(), format!("unit:runtime-{CONTAINER}.scope")),
        ]
    );
    assert_eq!(
        edges_of(&graph, Relation::InContainer),
        vec![("cgroup:4".to_owned(), "container:0123456789ab".to_owned())]
    );
    assert_eq!(
        graph.cgroup_by_path("/system.slice/ssh.service").unwrap().key,
        EntityKey::Cgroup { id: 3 }
    );
}

#[test]
fn processes_join_the_cgroup_named_by_their_path() {
    let mut graph = graph();
    graph.apply(&cgroups(
        1_000,
        Completeness::Complete,
        &[(1, "/"), (3, "/system.slice/ssh.service")],
    ));
    let report = graph.apply(&complete(
        2_000,
        vec![
            record(1, 0, 10, Some("/")),
            record(20, 1, 50, Some("/system.slice/ssh.service")),
            record(21, 1, 60, Some("/not/discovered")),
        ],
    ));
    assert_eq!(report.unresolved_groups, 1);
    assert_eq!(
        edges_of(&graph, Relation::MemberOf),
        vec![
            ("process:1@10".to_owned(), "cgroup:1".to_owned()),
            ("process:20@50".to_owned(), "cgroup:3".to_owned()),
        ]
    );
    let process = id_of(&graph, &process_key(20, 50));
    let unit = graph.unit_of(process).unwrap();
    assert_eq!(graph.get(unit).unwrap().key.to_string(), "unit:ssh.service");
}

#[test]
fn moving_between_cgroups_replaces_the_membership_edge() {
    let mut graph = graph();
    graph.apply(&cgroups(1_000, Completeness::Complete, &[(1, "/a"), (2, "/b")]));
    graph.apply(&complete(2_000, vec![record(20, 0, 50, Some("/a"))]));
    graph.apply(&complete(3_000, vec![record(20, 0, 50, Some("/b"))]));
    assert_eq!(
        edges_of(&graph, Relation::MemberOf),
        vec![("process:20@50".to_owned(), "cgroup:2".to_owned())]
    );
}

#[test]
fn a_recreated_cgroup_with_the_same_path_is_a_new_entity() {
    let mut graph = graph();
    graph.apply(&cgroups(1_000, Completeness::Complete, &[(10, "/app")]));
    graph.apply(&cgroups(2_000, Completeness::Complete, &[(11, "/app")]));
    let old = graph.find(&EntityKey::Cgroup { id: 10 }).unwrap();
    assert_eq!(old.ended, Some(at(2_000)));
    assert_eq!(graph.cgroup_by_path("/app").unwrap().key, EntityKey::Cgroup { id: 11 });
}

#[test]
fn a_complete_cgroup_scan_ends_missing_groups_and_their_orphaned_units() {
    let mut graph = graph();
    graph.apply(&cgroups(
        1_000,
        Completeness::Complete,
        &[(1, "/"), (3, "/system.slice/a.service")],
    ));
    graph.apply(&cgroups(2_000, Completeness::Complete, &[(1, "/")]));
    assert!(!graph.find(&EntityKey::Cgroup { id: 3 }).unwrap().is_live());
    let unit = graph.entities().find(|entity| entity.key.to_string() == "unit:a.service").unwrap();
    assert!(!unit.is_live());
}

#[test]
fn a_partial_cgroup_scan_ends_nothing() {
    let mut graph = graph();
    graph.apply(&cgroups(1_000, Completeness::Complete, &[(1, "/"), (3, "/x.slice")]));
    graph.apply(&cgroups(2_000, Completeness::Partial { examined: 1, total: 2 }, &[(1, "/")]));
    assert!(graph.find(&EntityKey::Cgroup { id: 3 }).unwrap().is_live());
}

fn sockets_scan(time: u64, tables: Vec<crate::SocketTable>) -> Scan {
    Scan::Sockets(SocketScan { at: at(time), tables })
}

#[test]
fn a_listening_socket_gets_a_listener_entity() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![table(
            1,
            Completeness::Complete,
            vec![socket(
                1,
                100,
                Protocol::Tcp,
                "192.0.2.10:8080",
                "0.0.0.0:0",
                SocketState::Listen,
            )],
        )],
    ));
    assert_eq!(
        edges_of(&graph, Relation::ListensOn),
        vec![("socket:1/100".to_owned(), "listener:tcp://192.0.2.10:8080".to_owned())]
    );
}

#[test]
fn two_local_ends_of_a_connection_are_connected_to_each_other() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![table(
            1,
            Completeness::Complete,
            vec![
                socket(
                    1,
                    100,
                    Protocol::Tcp,
                    "127.0.0.1:50000",
                    "127.0.0.1:8080",
                    SocketState::Established,
                ),
                socket(
                    1,
                    101,
                    Protocol::Tcp,
                    "127.0.0.1:8080",
                    "127.0.0.1:50000",
                    SocketState::Established,
                ),
                socket(1, 102, Protocol::Tcp, "127.0.0.1:8080", "0.0.0.0:0", SocketState::Listen),
            ],
        )],
    ));
    assert_eq!(
        edges_of(&graph, Relation::ConnectedTo),
        vec![("socket:1/100".to_owned(), "socket:1/101".to_owned())]
    );
    assert_eq!(edges_of(&graph, Relation::ConnectedToPeer).len(), 0);
}

#[test]
fn a_remote_address_with_no_local_end_becomes_a_hashed_peer() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![table(
            1,
            Completeness::Complete,
            vec![socket(
                1,
                100,
                Protocol::Tcp,
                "192.0.2.10:44000",
                "198.51.100.7:443",
                SocketState::Established,
            )],
        )],
    ));
    let edges = edges_of(&graph, Relation::ConnectedToPeer);
    assert_eq!(edges.len(), 1);
    assert!(edges[0].1.starts_with("peer:tcp://"));
    assert!(!edges[0].1.contains("198.51.100.7"));
    let peer = graph.entities().find(|entity| entity.kind() == crate::EntityKind::Peer).unwrap();
    assert_eq!(peer.attributes.get(crate::Attribute::Address), None);
}

#[test]
fn clear_peer_addresses_are_kept_only_when_asked_for() {
    let mut graph = graph_with(GraphSettings {
        peer_addresses: PeerAddresses::Clear,
        ..GraphSettings::default()
    });
    graph.apply(&sockets_scan(
        1_000,
        vec![table(
            1,
            Completeness::Complete,
            vec![socket(
                1,
                100,
                Protocol::Tcp,
                "192.0.2.10:44000",
                "198.51.100.7:443",
                SocketState::Established,
            )],
        )],
    ));
    let peer = graph.entities().find(|entity| entity.kind() == crate::EntityKind::Peer).unwrap();
    assert_eq!(peer.attributes.get(crate::Attribute::Address), Some("198.51.100.7:443"));
}

#[test]
fn an_ambiguous_remote_end_is_not_guessed() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![
            table(
                1,
                Completeness::Complete,
                vec![socket(
                    1,
                    100,
                    Protocol::Tcp,
                    "10.0.0.1:5000",
                    "10.0.0.9:80",
                    SocketState::Established,
                )],
            ),
            table(
                2,
                Completeness::Complete,
                vec![socket(
                    2,
                    200,
                    Protocol::Tcp,
                    "10.0.0.9:80",
                    "10.0.0.1:5000",
                    SocketState::Established,
                )],
            ),
            table(
                3,
                Completeness::Complete,
                vec![socket(
                    3,
                    300,
                    Protocol::Tcp,
                    "10.0.0.9:80",
                    "10.0.0.1:5000",
                    SocketState::Established,
                )],
            ),
        ],
    ));
    assert_eq!(edges_of(&graph, Relation::ConnectedTo).len(), 0);
    assert_eq!(graph.counters().ambiguous_connections, 3);
}

#[test]
fn a_unique_remote_end_in_another_namespace_is_connected_when_the_address_is_routable() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![
            table(
                1,
                Completeness::Complete,
                vec![socket(
                    1,
                    100,
                    Protocol::Tcp,
                    "10.0.0.1:5000",
                    "10.0.0.9:80",
                    SocketState::Established,
                )],
            ),
            table(
                2,
                Completeness::Complete,
                vec![socket(
                    2,
                    200,
                    Protocol::Tcp,
                    "10.0.0.9:80",
                    "10.0.0.1:5000",
                    SocketState::Established,
                )],
            ),
        ],
    ));
    assert_eq!(
        edges_of(&graph, Relation::ConnectedTo),
        vec![("socket:1/100".to_owned(), "socket:2/200".to_owned())]
    );
}

#[test]
fn loopback_connections_never_cross_namespaces() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![
            table(
                1,
                Completeness::Complete,
                vec![socket(
                    1,
                    100,
                    Protocol::Tcp,
                    "127.0.0.1:5000",
                    "127.0.0.1:80",
                    SocketState::Established,
                )],
            ),
            table(
                2,
                Completeness::Complete,
                vec![socket(
                    2,
                    200,
                    Protocol::Tcp,
                    "127.0.0.1:80",
                    "127.0.0.1:5000",
                    SocketState::Established,
                )],
            ),
        ],
    ));
    assert_eq!(edges_of(&graph, Relation::ConnectedTo).len(), 0);
    assert_eq!(edges_of(&graph, Relation::ConnectedToPeer).len(), 2);
}

#[test]
fn sockets_missing_from_a_complete_table_end_and_take_their_edges_along() {
    let mut graph = graph();
    let listen = socket(1, 100, Protocol::Tcp, "192.0.2.10:8080", "0.0.0.0:0", SocketState::Listen);
    graph.apply(&sockets_scan(1_000, vec![table(1, Completeness::Complete, vec![listen])]));
    graph.apply(&sockets_scan(2_000, vec![table(1, Completeness::Complete, vec![])]));
    assert!(!graph.find(&EntityKey::Socket(SocketKey::new(1, 100))).unwrap().is_live());
    assert_eq!(edges_of(&graph, Relation::ListensOn).len(), 0);
    let listener =
        graph.entities().find(|entity| entity.kind() == crate::EntityKind::Listener).unwrap();
    assert!(!listener.is_live());
}

#[test]
fn a_partial_table_ends_nothing() {
    let mut graph = graph();
    let listen = socket(1, 100, Protocol::Tcp, "192.0.2.10:8080", "0.0.0.0:0", SocketState::Listen);
    graph.apply(&sockets_scan(1_000, vec![table(1, Completeness::Complete, vec![listen])]));
    graph.apply(&sockets_scan(
        2_000,
        vec![table(1, Completeness::Partial { examined: 1, total: 2 }, vec![])],
    ));
    assert!(graph.find(&EntityKey::Socket(SocketKey::new(1, 100))).unwrap().is_live());
}

#[test]
fn the_same_inode_in_two_namespaces_is_two_sockets() {
    let mut graph = graph();
    graph.apply(&sockets_scan(
        1_000,
        vec![
            table(
                1,
                Completeness::Complete,
                vec![socket(1, 7, Protocol::Udp, "0.0.0.0:53", "0.0.0.0:0", SocketState::Other)],
            ),
            table(
                2,
                Completeness::Complete,
                vec![socket(2, 7, Protocol::Udp, "0.0.0.0:53", "0.0.0.0:0", SocketState::Other)],
            ),
        ],
    ));
    assert_eq!(graph.stats().live_entities, 2);
}

fn descriptors(time: u64, reports: Vec<DescriptorReport>) -> Scan {
    Scan::Descriptors(DescriptorScan {
        at: at(time),
        completeness: Completeness::Complete,
        reports,
    })
}

fn report(pid: u32, started: u64, sockets: &[(u64, u64)], complete: bool) -> DescriptorReport {
    DescriptorReport {
        process: crate::ProcessKey::new(pid, started),
        sockets: sockets.iter().map(|(netns, inode)| SocketKey::new(*netns, *inode)).collect(),
        mounts: Vec::new(),
        files: Vec::new(),
        complete,
    }
}

#[test]
fn socket_ownership_comes_from_the_descriptor_table() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(20, 1, 50, None)]));
    graph.apply(&sockets_scan(
        1_500,
        vec![table(
            1,
            Completeness::Complete,
            vec![socket(
                1,
                100,
                Protocol::Tcp,
                "192.0.2.10:8080",
                "0.0.0.0:0",
                SocketState::Listen,
            )],
        )],
    ));
    let report_one = graph.apply(&descriptors(2_000, vec![report(20, 50, &[(1, 100)], true)]));
    assert_eq!(report_one.edges_opened, 1);
    let process = id_of(&graph, &process_key(20, 50));
    let listeners = graph.listeners_of(process);
    assert_eq!(listeners.len(), 1);
    assert_eq!(graph.owners_of_listener(listeners[0]), vec![process]);
    let socket_entity = graph.sockets_of(process)[0];
    assert_eq!(graph.owner_of(socket_entity), Some(process));
}

#[test]
fn a_complete_report_closes_ownership_that_is_gone_an_incomplete_one_keeps_it() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(20, 1, 50, None)]));
    graph.apply(&descriptors(2_000, vec![report(20, 50, &[(1, 100), (1, 101)], true)]));
    graph.apply(&descriptors(3_000, vec![report(20, 50, &[(1, 100)], false)]));
    assert_eq!(edges_of(&graph, Relation::Owns).len(), 2);
    graph.apply(&descriptors(4_000, vec![report(20, 50, &[(1, 100)], true)]));
    assert_eq!(
        edges_of(&graph, Relation::Owns),
        vec![("process:20@50".to_owned(), "socket:1/100".to_owned())]
    );
}

#[test]
fn a_report_for_an_unknown_process_is_counted_not_applied() {
    let mut graph = graph();
    let outcome = graph.apply(&descriptors(2_000, vec![report(999, 1, &[(1, 100)], true)]));
    assert_eq!(outcome.unknown_processes, 1);
    assert_eq!(graph.stats().entities, 0);
}

#[test]
fn processes_hold_the_mounts_and_files_their_descriptors_resolve_to() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(20, 1, 50, None)]));
    let mount_key = MountKey { namespace: 9, id: 36 };
    graph.apply(&Scan::Mounts(MountScan {
        at: at(1_500),
        namespace: 9,
        completeness: Completeness::Complete,
        mounts: vec![MountRecord {
            key: mount_key,
            device: DeviceNumber::new(8, 1),
            mount_point: "/data".to_owned(),
            file_system: "ext4".to_owned(),
            source: "/dev/sda1".to_owned(),
        }],
    }));
    let file_key = FileKey { device: DeviceNumber::new(8, 1), inode: 77 };
    graph.apply(&Scan::Files(FileScan {
        at: at(1_500),
        completeness: Completeness::Complete,
        files: vec![FileRecord { key: file_key, path: "/data/app.log".to_owned() }],
    }));
    let mut entry = report(20, 50, &[], true);
    entry.mounts = vec![mount_key];
    entry.files = vec![file_key];
    graph.apply(&descriptors(2_000, vec![entry]));
    let holds = edges_of(&graph, Relation::Holds);
    assert_eq!(holds.len(), 2);
    let file = graph.find(&EntityKey::File(file_key)).unwrap();
    assert!(file.pinned);
    assert_eq!(graph.holders_of(file.id).len(), 1);
    assert_eq!(edges_of(&graph, Relation::MountedOn).len(), 1);
    let device = graph.find(&EntityKey::Device(DeviceNumber::new(8, 1))).unwrap();
    assert_eq!(device.attributes.get(crate::Attribute::Name), Some("8:1"));
}

#[test]
fn a_vanished_mount_ends_and_so_does_its_orphaned_device() {
    let mut graph = graph();
    let record = |id: u32| MountRecord {
        key: MountKey { namespace: 9, id },
        device: DeviceNumber::new(8, 1),
        mount_point: "/data".to_owned(),
        file_system: "ext4".to_owned(),
        source: "/dev/sda1".to_owned(),
    };
    let scan = |time: u64, mounts: Vec<MountRecord>| {
        Scan::Mounts(MountScan {
            at: at(time),
            namespace: 9,
            completeness: Completeness::Complete,
            mounts,
        })
    };
    graph.apply(&scan(1_000, vec![record(36)]));
    graph.apply(&scan(2_000, vec![]));
    assert!(!graph.find(&EntityKey::Mount(MountKey { namespace: 9, id: 36 })).unwrap().is_live());
    assert!(!graph.find(&EntityKey::Device(DeviceNumber::new(8, 1))).unwrap().is_live());
}

#[test]
fn edges_nobody_refreshed_expire_and_are_then_forgotten() {
    let mut graph = graph_with(GraphSettings {
        edge_ttl: Duration::from_secs(60),
        ended_retention: Duration::from_secs(120),
        short_lived: Duration::from_secs(1),
        ..GraphSettings::default()
    });
    let records = vec![record(1, 0, 10, None), record(20, 1, 50, None)];
    graph.apply(&processes(0, Listing::Truncated, records.clone()));
    graph.apply(&processes(20_000, Listing::Truncated, records));
    graph.maintain(at(50_000));
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 1);
    graph.maintain(at(100_000));
    assert_eq!(edges_of(&graph, Relation::ParentOf).len(), 0);
    let edge = graph.edges().next().unwrap();
    assert_eq!(edge.state, EdgeState::Expired);
    assert_eq!(edge.presence_at(at(10_000)), Presence::Present);
    assert_eq!(edge.presence_at(at(60_000)), Presence::Unknown);
    graph.maintain(at(300_000));
    assert_eq!(graph.edges().count(), 0);
    assert_eq!(graph.stats().live_entities, 2);
}

#[test]
fn ended_entities_are_forgotten_after_the_retention() {
    let mut graph = graph_with(GraphSettings {
        ended_retention: Duration::from_secs(10),
        short_lived: Duration::from_millis(1),
        ..GraphSettings::default()
    });
    graph.apply(&complete(0, vec![record(1, 0, 10, None), record(20, 1, 50, None)]));
    graph.apply(&processes(5_000, Listing::Complete(vec![1]), vec![record(1, 0, 10, None)]));
    assert!(graph.find(&process_key(20, 50)).is_some());
    graph.maintain(at(30_000));
    assert!(graph.find(&process_key(20, 50)).is_none());
}

#[test]
fn recomputing_the_byte_estimate_matches_the_incremental_one_after_a_mixed_workload() {
    let mut graph = graph();
    graph.apply(&cgroups(
        1_000,
        Completeness::Complete,
        &[(1, "/"), (3, "/system.slice/a.service")],
    ));
    graph.apply(&complete(
        2_000,
        vec![record(1, 0, 10, Some("/")), record(20, 1, 50, Some("/system.slice/a.service"))],
    ));
    graph.apply(&sockets_scan(
        3_000,
        vec![table(
            1,
            Completeness::Complete,
            vec![socket(
                1,
                100,
                Protocol::Tcp,
                "192.0.2.10:44000",
                "198.51.100.7:443",
                SocketState::Established,
            )],
        )],
    ));
    graph.apply(&descriptors(4_000, vec![report(20, 50, &[(1, 100)], true)]));
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
    graph.apply(&processes(200_000, Listing::Complete(vec![1]), vec![record(1, 0, 10, Some("/"))]));
    graph.maintain(at(2_000_000));
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

fn cgroups_scan_for_coverage() -> Scan {
    cgroups(1_000, Completeness::Complete, &[(1, "/")])
}

#[test]
fn applying_a_scan_records_what_it_covered() {
    let mut graph = graph();
    assert!(graph.coverage(crate::Source::Cgroups).is_none());
    graph.apply(&cgroups_scan_for_coverage());
    let coverage = graph.coverage(crate::Source::Cgroups).unwrap();
    assert_eq!(coverage.at, at(1_000));
    assert_eq!(coverage.completeness, Completeness::Complete);
}
