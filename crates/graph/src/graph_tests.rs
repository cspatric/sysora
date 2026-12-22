use std::time::Duration;

use sysora_fixtures::Rng;

use crate::testing::{at, complete, graph, graph_with, process_key, processes, record};
use crate::{
    EntityKey, EntityKind, EvidenceSpan, Graph, GraphSettings, InferredEdge, InferredKind, Listing,
    Method, ProcessKey, Relation, SocketKey,
};

fn small(max_entities: usize, max_edges: usize) -> GraphSettings {
    GraphSettings {
        max_entities,
        max_edges,
        max_bytes: 64 * 1024 * 1024,
        timeline_events: 64,
        short_lived: Duration::from_millis(1),
        ..GraphSettings::default()
    }
}

fn add_sockets(graph: &mut Graph, count: u64, time: u64) {
    add_sockets_from(graph, 0, count, time);
}

fn add_sockets_from(graph: &mut Graph, first: u64, count: u64, time: u64) {
    for inode in first..first + count {
        graph.ensure(&EntityKey::Socket(SocketKey::new(1, inode)), at(time));
    }
}

#[test]
fn the_entity_cap_holds_and_cheap_kinds_go_first() {
    let mut graph = graph_with(small(100, 1_000));
    let records: Vec<_> = (1..=60).map(|pid| record(pid, 0, u64::from(pid), None)).collect();
    graph.apply(&processes(1_000, Listing::Truncated, records));
    add_sockets(&mut graph, 300, 2_000);
    let stats = graph.stats();
    assert!(stats.entities <= 100, "{} entities", stats.entities);
    let processes =
        stats.live_by_kind.iter().find(|(kind, _)| *kind == EntityKind::Process).unwrap().1;
    assert_eq!(processes, 60);
    assert!(stats.counters.entities_evicted >= 200);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn among_equals_the_least_recently_seen_is_evicted() {
    let mut graph = graph_with(small(64, 1_000));
    add_sockets(&mut graph, 63, 1_000);
    for inode in 0..63 {
        if inode % 2 == 0 {
            graph.ensure(&EntityKey::Socket(SocketKey::new(1, inode)), at(5_000));
        }
    }
    add_sockets(&mut graph, 3, 6_000);
    for inode in 0..63_u64 {
        let key = EntityKey::Socket(SocketKey::new(1, inode));
        if inode % 2 == 0 {
            assert!(graph.find(&key).is_some(), "recently seen socket {inode} was evicted");
        }
    }
    assert!(graph.stats().entities <= 64);
}

#[test]
fn ended_entities_go_before_live_ones() {
    let mut graph = graph_with(small(64, 1_000));
    let records: Vec<_> = (1..=40).map(|pid| record(pid, 0, u64::from(pid), None)).collect();
    graph.apply(&processes(1_000, Listing::Truncated, records));
    let survivors: Vec<u32> = (1..=40).filter(|pid| pid % 4 != 0).collect();
    let listing = Listing::Complete(survivors.clone());
    graph.apply(&processes(2_000, listing, Vec::new()));
    add_sockets(&mut graph, 100, 3_000);
    for pid in survivors {
        assert!(graph.process_by_pid(pid).is_some(), "live process {pid} was evicted");
    }
}

#[test]
fn pinned_entities_are_never_evicted_and_a_full_pinned_graph_refuses_inserts() {
    let mut graph = graph_with(small(64, 1_000));
    add_sockets(&mut graph, 64, 1_000);
    let ids: Vec<_> = graph.entities().map(|entity| entity.id).collect();
    for id in ids {
        graph.set_pinned(id, true);
    }
    add_sockets_from(&mut graph, 100, 10, 2_000);
    let stats = graph.stats();
    assert_eq!(stats.entities, 64);
    assert!(stats.counters.refused >= 10);
    assert!(graph.find(&EntityKey::Socket(SocketKey::new(1, 63))).is_some());
    assert!(graph.find(&EntityKey::Socket(SocketKey::new(1, 105))).is_none());
}

#[test]
fn the_edge_cap_holds() {
    let mut graph = graph_with(small(1_000, 64));
    let mut records = vec![record(1, 0, 1, None)];
    records.extend((2..=300).map(|pid| record(pid, 1, u64::from(pid) + 10, None)));
    graph.apply(&processes(1_000, Listing::Truncated, records));
    let stats = graph.stats();
    assert!(stats.edges <= 64, "{} edges", stats.edges);
    assert!(stats.counters.edges_evicted > 0);
    assert_eq!(stats.live_entities, 300);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn the_byte_limit_holds_even_when_the_counts_would_allow_more() {
    let settings = GraphSettings {
        max_entities: 100_000,
        max_edges: 100_000,
        max_bytes: 256 * 1024,
        timeline_events: 0,
        ..GraphSettings::default()
    };
    let mut graph = graph_with(settings);
    add_sockets(&mut graph, 20_000, 1_000);
    assert!(graph.estimated_bytes() <= 256 * 1024, "{} bytes", graph.estimated_bytes());
    assert!(graph.stats().entities < 20_000);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn the_byte_estimate_matches_a_recomputation_under_random_churn() {
    let mut rng = Rng::new(99);
    let mut graph = graph_with(small(200, 600));
    let mut time = 1_000;
    for round in 0..80_u64 {
        time += 5_000;
        let count = rng.range(5, 120);
        let mut records = vec![record(1, 0, 1, None)];
        for _ in 0..count {
            let pid = u32::try_from(rng.range(2, 400)).unwrap();
            let parent = u32::try_from(rng.range(1, 30)).unwrap();
            records.push(record(pid, parent, rng.range(2, 1_000_000), None));
        }
        records.sort_by_key(|record| record.key);
        records.dedup_by_key(|record| record.key.pid);
        let listing = if rng.chance(0.3) {
            Listing::Complete(records.iter().map(|record| record.key.pid).collect())
        } else {
            Listing::Truncated
        };
        graph.apply(&processes(time, listing, records));
        add_sockets(&mut graph, rng.range(0, 40), time);
        if round % 7 == 0 {
            graph.maintain(at(time + 900_000));
        }
        let stats = graph.stats();
        assert!(stats.entities <= 200 && stats.edges <= 600);
        assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes(), "round {round}");
    }
}

#[test]
fn evicting_an_entity_removes_its_edges_from_both_sides() {
    let mut graph = graph_with(small(64, 1_000));
    graph.apply(&complete(1_000, vec![record(1, 0, 1, None), record(2, 1, 2, None)]));
    add_sockets(&mut graph, 200, 2_000);
    let parent = graph.process_by_pid(1);
    let child = graph.process_by_pid(2);
    if let (Some(parent), Some(child)) = (parent, child) {
        assert!(
            graph
                .edges()
                .all(|edge| graph.get(edge.from).is_some() && graph.get(edge.to).is_some())
        );
        assert_eq!(graph.children_of(parent.id), vec![child.id]);
    }
    assert!(
        graph.edges().all(|edge| graph.get(edge.from).is_some() && graph.get(edge.to).is_some())
    );
}

#[test]
fn entity_ids_are_never_reused() {
    let mut graph = graph_with(small(64, 1_000));
    let mut seen = std::collections::HashSet::new();
    for round in 0..10_u64 {
        add_sockets(&mut graph, 70, 1_000 * (round + 1));
        for entity in graph.entities() {
            seen.insert(entity.id);
        }
    }
    assert!(seen.len() > 64);
    let live: std::collections::HashSet<_> = graph.entities().map(|entity| entity.id).collect();
    assert!(live.len() <= 64);
}

fn inferred(from: crate::EntityId, to: crate::EntityId, score: f64) -> InferredEdge {
    InferredEdge {
        from,
        to,
        kind: InferredKind::Precedes,
        score,
        method: Method::ConditionalLagged,
        evidence: EvidenceSpan { start: at(0), end: at(1_000), samples: 100 },
        lag_samples: 2,
        proposed_at: at(0),
        refreshed_at: at(0),
    }
}

fn two_processes() -> (Graph, crate::EntityId, crate::EntityId, crate::EntityId) {
    let mut graph = graph();
    graph.apply(&complete(
        1_000,
        vec![record(1, 0, 1, None), record(2, 1, 2, None), record(3, 1, 3, None)],
    ));
    let one = graph.process_by_pid(1).unwrap().id;
    let two = graph.process_by_pid(2).unwrap().id;
    let three = graph.process_by_pid(3).unwrap().id;
    (graph, one, two, three)
}

#[test]
fn inferred_edges_live_apart_from_observed_ones() {
    let (mut graph, one, two, _) = two_processes();
    assert!(graph.propose_inferred(inferred(one, two, 0.8), at(2_000)));
    assert_eq!(graph.inferred_edges().count(), 1);
    assert!(graph.edges().all(|edge| edge.relation == Relation::ParentOf));
    let stats = graph.stats();
    assert_eq!(stats.inferred_edges, 1);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn invalid_inferred_edges_are_refused() {
    let (mut graph, one, two, _) = two_processes();
    assert!(!graph.propose_inferred(inferred(one, one, 0.5), at(2_000)));
    assert!(!graph.propose_inferred(inferred(one, two, f64::NAN), at(2_000)));
    assert!(!graph.propose_inferred(inferred(one, two, 1.5), at(2_000)));
    assert!(!graph.propose_inferred(inferred(one, two, -0.1), at(2_000)));
    let ghost = crate::EntityId::new(9_999);
    assert!(!graph.propose_inferred(inferred(one, ghost, 0.5), at(2_000)));
    assert_eq!(graph.inferred_edges().count(), 0);
}

#[test]
fn re_proposing_refreshes_and_keeps_the_first_proposal_time() {
    let (mut graph, one, two, _) = two_processes();
    graph.propose_inferred(inferred(one, two, 0.6), at(2_000));
    graph.propose_inferred(inferred(one, two, 0.9), at(5_000));
    let edge = graph.inferred_edges().next().unwrap();
    assert!((edge.score - 0.9).abs() < f64::EPSILON);
    assert_eq!(edge.proposed_at, at(2_000));
    assert_eq!(edge.refreshed_at, at(5_000));
    assert_eq!(graph.inferred_edges().count(), 1);
}

#[test]
fn the_inferred_cap_replaces_the_weakest_edge_only_with_a_stronger_one() {
    let settings = GraphSettings { max_inferred_edges: 2, ..GraphSettings::default() };
    let mut graph = graph_with(settings);
    graph.apply(&complete(
        1_000,
        vec![
            record(1, 0, 1, None),
            record(2, 1, 2, None),
            record(3, 1, 3, None),
            record(4, 1, 4, None),
        ],
    ));
    let ids: Vec<_> = (1..=4).map(|pid| graph.process_by_pid(pid).unwrap().id).collect();
    assert!(graph.propose_inferred(inferred(ids[0], ids[1], 0.5), at(2_000)));
    assert!(graph.propose_inferred(inferred(ids[0], ids[2], 0.7), at(2_000)));
    assert!(!graph.propose_inferred(inferred(ids[0], ids[3], 0.4), at(2_000)));
    assert!(graph.propose_inferred(inferred(ids[0], ids[3], 0.9), at(2_000)));
    let mut scores: Vec<f64> = graph.inferred_edges().map(|edge| edge.score).collect();
    scores.sort_by(f64::total_cmp);
    assert_eq!(scores, vec![0.7, 0.9]);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn inferred_edges_disappear_with_their_endpoints_and_can_be_retired() {
    let (mut graph, one, two, three) = two_processes();
    graph.propose_inferred(inferred(one, two, 0.8), at(2_000));
    graph.propose_inferred(inferred(one, three, 0.8), at(9_000));
    assert_eq!(graph.retire_inferred(at(5_000)), 1);
    assert_eq!(graph.inferred_edges().count(), 1);
    graph.apply(&processes(20_000, Listing::Complete(vec![1, 2]), Vec::new()));
    assert_eq!(graph.inferred_edges().count(), 0);
    assert_eq!(graph.estimated_bytes(), graph.recomputed_bytes());
}

#[test]
fn a_zero_pid_parent_leaves_a_process_without_a_parent() {
    let mut graph = graph();
    graph.apply(&complete(1_000, vec![record(1, 0, 1, None)]));
    assert!(graph.parent_of(graph.process_by_pid(1).unwrap().id).is_none());
}

#[test]
fn the_timeline_remembers_lifecycle_events_up_to_its_bound() {
    let mut graph = graph_with(GraphSettings { timeline_events: 8, ..small(1_000, 1_000) });
    let records: Vec<_> = (1..=20).map(|pid| record(pid, 0, u64::from(pid), None)).collect();
    graph.apply(&processes(1_000, Listing::Truncated, records));
    let stats = graph.stats();
    assert_eq!(stats.timeline_events, 8);
    assert!(stats.timeline_overwritten >= 12);
    let key = process_key(20, 20);
    let id = graph.find(&key).unwrap().id;
    assert_ne!(graph.events_of(id).len(), 0);
    let _ = ProcessKey::new(1, 1);
}
