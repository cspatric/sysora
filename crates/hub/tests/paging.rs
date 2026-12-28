#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::path::PathBuf;

use serde_json::Value;
use support::{Env, incident, operator_env, plain_agent, wait_for};
use sysora_agent::Sink;
use sysora_observers::IncidentChange;
use sysora_uplink::Parts;

fn ids(page: &Value, field: &str) -> Vec<String> {
    page[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().or_else(|| row["host_id"].as_str()).unwrap().to_owned())
        .collect()
}

fn count(page: &Value, field: &str) -> usize {
    page[field].as_array().unwrap().len()
}

struct Fixture {
    env: Env,
    agents: Vec<Parts>,
    globex: Parts,
    hosts: Vec<String>,
    operator: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let env = operator_env();
        let mut agents = Vec::new();
        let mut hosts = Vec::new();
        for index in 0..3_u64 {
            let (identity, host) = env.enroll_host("acme", &format!("node-{index}"));
            let mut parts = plain_agent(&env, &identity, &format!("node-{index}"));
            let batch: Vec<_> = (0..2)
                .map(|offset| {
                    incident(
                        "boot-1",
                        1 + offset,
                        &format!("memory-{index}-{offset}"),
                        IncidentChange::Opened,
                    )
                })
                .collect();
            parts.sink.publish(&batch).unwrap();
            agents.push(parts);
            hosts.push(host);
        }
        let (globex_identity, _) = env.enroll_host("globex", "node-g");
        let mut globex = plain_agent(&env, &globex_identity, "node-g");
        globex.sink.publish(&[incident("boot-1", 1, "secret-1", IncidentChange::Opened)]).unwrap();
        wait_for("the incidents", || {
            env.incidents("acme").len() == 6 && env.incidents("globex").len() == 1
        });
        let (operator, _) = env.enroll_operator("acme", "alice");
        Self { env, agents, globex, hosts, operator }
    }

    fn local(&self, target: &str) -> (u16, Value) {
        self.env.api("GET", target, None)
    }

    fn remote(&self, target: &str) -> (u16, Value) {
        self.env.operator_get(&self.operator, target).unwrap()
    }

    fn stop(self) {
        for parts in self.agents {
            parts.uplink.stop();
        }
        self.globex.uplink.stop();
    }
}

#[test]
fn hosts_page_in_id_order_and_the_cursor_is_the_last_host() {
    let fixture = Fixture::new();
    let (code, first) = fixture.local("/v1/hosts?tenant=acme&limit=2");
    assert_eq!(code, 200, "{first}");
    assert_eq!(count(&first, "hosts"), 2);
    let next = first["next"].as_str().unwrap().to_owned();
    let (_, second) = fixture.local(&format!("/v1/hosts?tenant=acme&limit=2&after={next}"));
    assert_eq!(count(&second, "hosts"), 1);
    assert_eq!(second["next"], Value::Null);
    let mut paged = ids(&first, "hosts");
    paged.extend(ids(&second, "hosts"));
    let mut expected = fixture.hosts.clone();
    expected.sort();
    assert_eq!(paged, expected);
    let (_, everything) = fixture.local("/v1/hosts?tenant=acme");
    assert_eq!(count(&everything, "hosts"), 3);
    assert_eq!(everything["next"], Value::Null);
    let (_, one) = fixture.remote(&format!("/v1/hosts?host={}", fixture.hosts[1]));
    assert_eq!(ids(&one, "hosts"), [fixture.hosts[1].clone()]);
    let (_, remote_page) = fixture.remote("/v1/hosts?limit=2");
    assert_eq!(ids(&remote_page, "hosts"), ids(&first, "hosts"));
    for bad in ["limit=0", "limit=1001", "limit=x", "limit=-1"] {
        assert_eq!(fixture.local(&format!("/v1/hosts?tenant=acme&{bad}")).0, 400, "{bad}");
    }
    fixture.stop();
}

#[test]
fn incidents_page_newest_first_and_a_cursor_never_crosses_a_tenant() {
    let fixture = Fixture::new();
    let (_, newest) = fixture.local("/v1/incidents?tenant=acme&limit=4");
    let mut seen = ids(&newest, "incidents");
    assert_eq!(seen.len(), 4);
    let cursor = newest["next"].as_str().unwrap().to_owned();
    let (_, rest) = fixture.remote(&format!("/v1/incidents?limit=4&before={cursor}"));
    assert_eq!(rest["next"], Value::Null);
    seen.extend(ids(&rest, "incidents"));
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 6);
    assert!(!seen.iter().any(|id| id == "secret-1"));
    let (_, foreign) = fixture.remote(&format!("/v1/incidents?before={cursor}&limit=100"));
    assert!(!ids(&foreign, "incidents").iter().any(|id| id == "secret-1"));
    let (_, mine) = fixture.local("/v1/incidents?tenant=globex");
    assert_eq!(ids(&mine, "incidents"), ["secret-1"]);
    let (_, by_id) = fixture
        .local(&format!("/v1/incidents?tenant=acme&host={}&id=memory-1-1", fixture.hosts[1]));
    assert_eq!(ids(&by_id, "incidents"), ["memory-1-1"]);
    assert!(by_id["incidents"][0]["received_ms"].as_u64().unwrap() > 0);
    for bad in ["before=x", "before=1.zz.00", "since=x", "since=1.2.3.4", "since=head&open=true"] {
        assert_eq!(fixture.local(&format!("/v1/incidents?tenant=acme&{bad}")).0, 400, "{bad}");
    }
    assert_eq!(
        fixture.local(&format!("/v1/incidents?tenant=acme&since=head&before={cursor}")).0,
        400
    );
    fixture.stop();
}

#[test]
fn the_change_feed_reports_each_change_once_and_a_resolution_as_a_change() {
    let mut fixture = Fixture::new();
    let (_, head) = fixture.remote("/v1/incidents?since=head");
    assert_eq!(count(&head, "incidents"), 0);
    let head = head["next"].as_str().unwrap().to_owned();
    let (_, quiet) = fixture.remote(&format!("/v1/incidents?since={head}"));
    assert_eq!(count(&quiet, "incidents"), 0);
    assert_eq!(quiet["next"], head.as_str());
    fixture.agents[0]
        .sink
        .publish(&[incident("boot-1", 9, "memory-0-0", IncidentChange::Resolved)])
        .unwrap();
    wait_for("the resolution", || {
        let (_, feed) = fixture.remote(&format!("/v1/incidents?since={head}"));
        ids(&feed, "incidents") == ["memory-0-0"]
    });
    let (_, feed) = fixture.remote(&format!("/v1/incidents?since={head}"));
    assert_eq!(feed["incidents"][0]["state"], "resolved");
    let after = feed["next"].as_str().unwrap().to_owned();
    assert_ne!(after, head);
    let (_, none) = fixture.remote(&format!("/v1/incidents?since={after}"));
    assert_eq!(count(&none, "incidents"), 0);
    let (_, from_start) = fixture.local("/v1/incidents?tenant=acme&since=0..&limit=1000");
    assert_eq!(count(&from_start, "incidents"), 6);
    fixture.stop();
}
