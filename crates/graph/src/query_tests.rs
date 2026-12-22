use std::time::Duration;

use crate::testing::{at, complete, graph, graph_with, id_of, process_key, record, socket, table};
use crate::{
    CgroupRecord, CgroupScan, Completeness, DescriptorReport, DescriptorScan, Direction, EntityKey,
    EvidenceSpan, GraphSettings, InferredEdge, InferredKind, Method, Neighborhood, ProcessKey,
    Protocol, Relation, RelationSet, Remote, Scan, SocketScan, SocketState, Source, Unavailable,
    UnknownReason,
};

fn chain() -> crate::Graph {
    let mut graph = graph();
    graph.apply(&complete(
        1_000,
        vec![
            record(1, 0, 10, None),
            record(2, 1, 20, None),
            record(3, 2, 30, None),
            record(4, 3, 40, None),
        ],
    ));
    graph
}

#[test]
fn ancestors_walk_up_and_stop_at_the_limit() {
    let graph = chain();
    let leaf = id_of(&graph, &process_key(4, 40));
    let names: Vec<String> = graph
        .ancestors(leaf, 10)
        .into_iter()
        .map(|id| graph.get(id).unwrap().key.to_string())
        .collect();
    assert_eq!(names, vec!["process:3@30", "process:2@20", "process:1@10"]);
    assert_eq!(graph.ancestors(leaf, 2).len(), 2);
    assert_eq!(graph.children_of(id_of(&graph, &process_key(2, 20))).len(), 1);
}

#[test]
fn neighbors_respect_depth_and_report_the_edges_between_the_nodes() {
    let graph = chain();
    let root = id_of(&graph, &process_key(2, 20));
    let one = graph.neighbors(root, &Neighborhood::default(), at(2_000)).unwrap();
    assert_eq!(one.nodes.len(), 3);
    assert_eq!(one.edges.len(), 2);
    let two = graph
        .neighbors(root, &Neighborhood { depth: 2, ..Neighborhood::default() }, at(2_000))
        .unwrap();
    assert_eq!(two.nodes.len(), 4);
    assert_eq!(two.edges.len(), 3);
    let direction =
        Neighborhood { direction: Direction::Outgoing, depth: 4, ..Neighborhood::default() };
    let down = graph.neighbors(root, &direction, at(2_000)).unwrap();
    assert_eq!(down.nodes.len(), 3);
}

#[test]
fn neighbor_queries_are_bounded_and_say_when_they_truncate() {
    let mut graph = graph();
    let mut records = vec![record(1, 0, 1, None)];
    records.extend((2..=100).map(|pid| record(pid, 1, u64::from(pid) + 5, None)));
    graph.apply(&complete(1_000, records));
    let root = id_of(&graph, &process_key(1, 1));
    let view = graph
        .neighbors(root, &Neighborhood { max_nodes: 10, ..Neighborhood::default() }, at(2_000))
        .unwrap();
    assert_eq!(view.nodes.len(), 10);
    assert!(view.truncated);
    assert!(
        view.edges
            .iter()
            .all(|edge| view.nodes.contains(&edge.from) && view.nodes.contains(&edge.to))
    );
    let huge = graph
        .neighbors(
            root,
            &Neighborhood { depth: 200, max_nodes: usize::MAX, ..Neighborhood::default() },
            at(2_000),
        )
        .unwrap();
    assert_eq!(huge.nodes.len(), 100);
}

#[test]
fn a_relation_filter_limits_the_walk() {
    let graph = chain();
    let root = id_of(&graph, &process_key(2, 20));
    let query = Neighborhood {
        relations: RelationSet::none().with(Relation::MemberOf),
        ..Neighborhood::default()
    };
    let view = graph.neighbors(root, &query, at(2_000)).unwrap();
    assert_eq!(view.nodes, vec![root]);
    assert_eq!(view.edges.len(), 0);
}

#[test]
fn inactive_edges_are_hidden_unless_asked_for() {
    let mut graph = graph_with(GraphSettings {
        short_lived: Duration::from_millis(1),
        ..GraphSettings::default()
    });
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None), record(2, 1, 20, None)]));
    graph.apply(&complete(2_000, vec![record(1, 0, 10, None), record(2, 0, 20, None)]));
    let root = id_of(&graph, &process_key(2, 20));
    let hidden = graph.neighbors(root, &Neighborhood::default(), at(3_000)).unwrap();
    assert_eq!(hidden.edges.len(), 0);
    let shown = graph
        .neighbors(
            root,
            &Neighborhood { include_inactive: true, ..Neighborhood::default() },
            at(3_000),
        )
        .unwrap();
    assert_eq!(shown.edges.len(), 1);
    assert!(!shown.edges[0].is_open());
}

#[test]
fn inferred_edges_come_back_in_their_own_field_and_only_on_request() {
    let mut graph = chain();
    let two = id_of(&graph, &process_key(2, 20));
    let four = id_of(&graph, &process_key(4, 40));
    graph.propose_inferred(
        InferredEdge {
            from: two,
            to: four,
            kind: InferredKind::CoVaries,
            score: 0.7,
            method: Method::LaggedCorrelation,
            evidence: EvidenceSpan { start: at(0), end: at(100), samples: 10 },
            lag_samples: 0,
            proposed_at: at(0),
            refreshed_at: at(0),
        },
        at(1_500),
    );
    let plain = graph
        .neighbors(two, &Neighborhood { depth: 3, ..Neighborhood::default() }, at(2_000))
        .unwrap();
    assert_eq!(plain.inferred.len(), 0);
    assert_eq!(plain.edges.len(), 3);
    let with = graph
        .neighbors(
            two,
            &Neighborhood { depth: 3, include_inferred: true, ..Neighborhood::default() },
            at(2_000),
        )
        .unwrap();
    assert_eq!(with.inferred.len(), 1);
    assert_eq!(with.edges.len(), 3);
    assert!(with.edges.iter().all(|edge| edge.relation == Relation::ParentOf));
}

#[test]
fn a_missing_root_has_no_view() {
    let graph = chain();
    assert!(
        graph.neighbors(crate::EntityId::new(9_999), &Neighborhood::default(), at(1)).is_none()
    );
}

#[test]
fn paths_follow_open_edges_and_respect_the_length_limit() {
    let graph = chain();
    let one = id_of(&graph, &process_key(1, 10));
    let four = id_of(&graph, &process_key(4, 40));
    assert_eq!(graph.path_between(one, four, 3).unwrap().len(), 4);
    assert!(graph.path_between(one, four, 2).is_none());
    assert_eq!(graph.path_between(one, one, 0), Some(vec![one]));
    assert!(graph.path_between(one, crate::EntityId::new(9_999), 5).is_none());
}

#[test]
fn gaps_say_which_scans_never_ran_failed_or_went_stale() {
    let mut graph = graph();
    let gaps = graph.gaps(at(1_000));
    assert_eq!(gaps.len(), Source::ALL.len() - 1);
    assert!(gaps.iter().all(|gap| gap.reason == UnknownReason::NeverScanned));
    graph.apply(&complete(1_000, vec![record(1, 0, 10, None)]));
    graph.apply(&Scan::Cgroups(CgroupScan {
        at: at(1_000),
        completeness: Completeness::Unavailable { reason: Unavailable::Denied },
        records: Vec::new(),
    }));
    graph.apply(&Scan::Sockets(SocketScan {
        at: at(1_000),
        tables: vec![
            table(1, Completeness::Complete, Vec::new()),
            table(2, Completeness::Unavailable { reason: Unavailable::Denied }, Vec::new()),
        ],
    }));
    let gaps = graph.gaps(at(1_500));
    let find = |source: Source| gaps.iter().find(|gap| gap.source == source).map(|gap| gap.reason);
    assert_eq!(find(Source::Processes), None);
    assert_eq!(
        find(Source::Cgroups),
        Some(UnknownReason::Unavailable { cause: Unavailable::Denied })
    );
    assert_eq!(find(Source::Sockets), Some(UnknownReason::Partial { examined: 1, total: 2 }));
    assert_eq!(find(Source::Mounts), Some(UnknownReason::NeverScanned));
    let later = graph.gaps(at(1_000 + 700_000));
    let stale = later.iter().find(|gap| gap.source == Source::Processes).map(|gap| gap.reason);
    assert_eq!(stale, Some(UnknownReason::Stale { age_ms: 700_000 }));
}

#[test]
fn a_capped_read_is_reported_as_a_gap_that_says_how_far_it_got() {
    let mut graph = graph();
    graph.apply(&Scan::Cgroups(CgroupScan {
        at: at(1_000),
        completeness: Completeness::Capped { examined: 2_048 },
        records: Vec::new(),
    }));
    let gaps = graph.gaps(at(1_500));
    let found = gaps.iter().find(|gap| gap.source == Source::Cgroups).map(|gap| gap.reason);
    assert_eq!(found, Some(UnknownReason::Capped { examined: 2_048 }));
    let json = serde_json::to_string(&found).unwrap();
    assert_eq!(json, r#"{"reason":"capped","examined":2048}"#);
}

#[test]
fn views_carry_only_the_gaps_of_the_relations_they_used() {
    let graph = chain();
    let root = id_of(&graph, &process_key(2, 20));
    let query = Neighborhood {
        relations: RelationSet::none().with(Relation::ParentOf),
        ..Neighborhood::default()
    };
    let view = graph.neighbors(root, &query, at(2_000)).unwrap();
    assert_eq!(view.gaps.len(), 0);
    let all = graph.neighbors(root, &Neighborhood::default(), at(2_000)).unwrap();
    assert!(all.gaps.iter().any(|gap| gap.source == Source::Sockets));
}

#[test]
fn connections_link_processes_through_their_sockets() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(10, 1, 100, None), record(20, 1, 200, None)]));
    graph.apply(&Scan::Sockets(SocketScan {
        at: at(1_100),
        tables: vec![table(
            1,
            Completeness::Complete,
            vec![
                socket(
                    1,
                    500,
                    Protocol::Tcp,
                    "127.0.0.1:50000",
                    "127.0.0.1:8080",
                    SocketState::Established,
                ),
                socket(
                    1,
                    501,
                    Protocol::Tcp,
                    "127.0.0.1:8080",
                    "127.0.0.1:50000",
                    SocketState::Established,
                ),
                socket(
                    1,
                    502,
                    Protocol::Tcp,
                    "192.0.2.10:44000",
                    "198.51.100.7:443",
                    SocketState::Established,
                ),
            ],
        )],
    }));
    let owner = |pid: u32, started: u64, sockets: &[u64]| DescriptorReport {
        process: ProcessKey::new(pid, started),
        sockets: sockets.iter().map(|inode| crate::SocketKey::new(1, *inode)).collect(),
        mounts: Vec::new(),
        files: Vec::new(),
        complete: true,
    };
    graph.apply(&Scan::Descriptors(DescriptorScan {
        at: at(1_200),
        completeness: Completeness::Complete,
        reports: vec![owner(10, 100, &[500, 502]), owner(20, 200, &[501])],
    }));
    let client = id_of(&graph, &process_key(10, 100));
    let server = id_of(&graph, &process_key(20, 200));
    assert_eq!(graph.dependencies_of(client), vec![server]);
    assert_eq!(graph.dependencies_of(server), vec![client]);
    let connections = graph.connections_of(client);
    assert_eq!(connections.len(), 2);
    assert!(connections.iter().any(|connection| matches!(connection.remote, Remote::Peer { .. })));
    assert!(connections
        .iter()
        .any(|connection| matches!(connection.remote, Remote::Local { owner: Some(owner), .. } if owner == server)));
}

#[test]
fn a_connected_socket_with_an_unknown_owner_stays_unknown() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(10, 1, 100, None)]));
    graph.apply(&Scan::Sockets(SocketScan {
        at: at(1_100),
        tables: vec![table(
            1,
            Completeness::Complete,
            vec![
                socket(
                    1,
                    500,
                    Protocol::Tcp,
                    "127.0.0.1:50000",
                    "127.0.0.1:8080",
                    SocketState::Established,
                ),
                socket(
                    1,
                    501,
                    Protocol::Tcp,
                    "127.0.0.1:8080",
                    "127.0.0.1:50000",
                    SocketState::Established,
                ),
            ],
        )],
    }));
    graph.apply(&Scan::Descriptors(DescriptorScan {
        at: at(1_200),
        completeness: Completeness::Complete,
        reports: vec![DescriptorReport {
            process: ProcessKey::new(10, 100),
            sockets: vec![crate::SocketKey::new(1, 500)],
            mounts: Vec::new(),
            files: Vec::new(),
            complete: true,
        }],
    }));
    let client = id_of(&graph, &process_key(10, 100));
    let connections = graph.connections_of(client);
    assert_eq!(connections.len(), 1);
    assert!(matches!(connections[0].remote, Remote::Local { owner: None, .. }));
    assert_eq!(graph.dependencies_of(client).len(), 0);
}

#[test]
fn the_unit_and_container_of_a_process_come_from_its_cgroup() {
    let mut graph = graph();
    let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let path = format!("/system.slice/runtime-{id}.scope");
    graph.apply(&Scan::Cgroups(CgroupScan {
        at: at(1_000),
        completeness: Completeness::Complete,
        records: vec![
            CgroupRecord { id: 1, path: "/".to_owned() },
            CgroupRecord { id: 2, path: "/system.slice".to_owned() },
            CgroupRecord { id: 4, path: path.clone() },
        ],
    }));
    graph.apply(&complete(2_000, vec![record(10, 1, 100, Some(&path))]));
    let process = id_of(&graph, &process_key(10, 100));
    let container = graph.container_of(process).unwrap();
    assert_eq!(graph.get(container).unwrap().key.to_string(), "container:0123456789ab");
    assert_eq!(graph.members_of(graph.cgroup_of(process).unwrap()), vec![process]);
    assert!(graph.unit_of(process).is_some());
    let root = graph.cgroup_by_path("/").unwrap().id;
    assert_eq!(graph.subgroups_of(root).len(), 1);
    assert_eq!(graph.subgroups_of(graph.cgroup_by_path("/system.slice").unwrap().id).len(), 1);
    assert!(graph.container_of(id_of(&graph, &EntityKey::Cgroup { id: 1 })).is_none());
}
