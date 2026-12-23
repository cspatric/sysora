#![allow(clippy::unwrap_used, clippy::panic)]

mod common;
#[path = "../../sdk/tests/support/mod.rs"]
mod support;

use std::collections::BTreeSet;
use std::net::SocketAddr;

use common::{Reply, assert_headers, assert_no_invisible, assert_structure, encode, get_tcp};
use support::{Fleet, fleet};
use sysora_console::{Console, ConsoleSettings, Limits, Listen};
use sysora_sdk::Client;

fn start(client: &Client, limits: Limits) -> Console {
    let settings = ConsoleSettings { listen: Listen::parse("127.0.0.1:0").unwrap(), limits };
    Console::start(client, &settings).unwrap()
}

fn page(address: SocketAddr, path: &str) -> Reply {
    let reply = get_tcp(address, path);
    assert_headers(&reply);
    assert_structure(&reply.body);
    assert_no_invisible(&reply.body);
    reply
}

fn local_console(fleet: &Fleet, limits: Limits) -> (Console, SocketAddr) {
    let client = Client::unix(fleet.env.socket(), "acme").unwrap();
    let console = start(&client, limits);
    let address = console.local_address().unwrap();
    (console, address)
}

fn link(body: &str, label: &str) -> String {
    let marker = format!("\">{label}</a>");
    let end = body.find(&marker).unwrap_or_else(|| panic!("no link {label}"));
    let start = body[..end].rfind("<a href=\"").unwrap() + "<a href=\"".len();
    body[start..end].replace("&amp;", "&")
}

#[test]
fn the_pages_show_what_the_hub_holds_through_the_local_socket() {
    let fleet = fleet(2);
    let (_console, address) = local_console(&fleet, Limits::default());
    let host = &fleet.hosts[0];
    let host_path = format!("/hosts/{}", encode(host));

    let home = page(address, "/");
    assert_eq!(home.status, 200);
    for (index, id) in fleet.hosts.iter().enumerate() {
        assert!(home.has(&format!("<a href=\"/hosts/{}\">node-{index}</a>", encode(id))), "{id}");
    }
    assert!(home.has("Tenant <code>acme</code>"));
    assert!(home.has("Hosts connected now"));
    assert!(home.has("<th scope=\"col\">Open incidents</th>"));
    assert!(!home.has("globex"));

    let detail = page(address, &host_path);
    assert_eq!(detail.status, 200);
    for expected in [
        "node-0",
        "Series held by the agent",
        "Collectors as the agent reported them",
        "Governor level",
        "Model pack",
        "Model alerts and shadow records",
        "model/model.memory_pressure/",
        "Shadow records, which a model writes without raising anything",
        "memory-0",
        "disk-0",
        "Everything the Hub holds from the last status document",
    ] {
        assert!(detail.has(expected), "{expected}");
    }
    assert!(!detail.has("memory-1"));

    let all = page(address, "/incidents");
    for id in ["memory-0", "memory-1", "disk-0", "disk-1"] {
        assert!(all.has(&format!(">{id}</a>")), "{id}");
    }
    assert!(all.has("<td>resolved</td>") && all.has("<td>open</td>"));
    assert!(all.has("including model findings"));
    let open = page(address, "/incidents?state=open");
    assert!(open.has(">memory-0</a>") && open.has(">memory-1</a>"));
    assert!(!open.has(">disk-0</a>") && !open.has(">disk-1</a>"));
    let one_host = page(address, &format!("/incidents?host={}", encode(host)));
    assert!(one_host.has(">memory-0</a>") && one_host.has(">disk-0</a>"));
    assert!(!one_host.has(">memory-1</a>"));

    let memory = page(address, &format!("/incidents/{}/memory-0", encode(host)));
    assert_eq!(memory.status, 200);
    for expected in [
        "Timeline",
        "Incident opened",
        "Finding raised",
        "Findings in this incident",
        "<td>model</td>",
        "<td>threshold</td>",
        "model.memory_pressure",
        "Case file",
        "memory_cgroup_limit, belief 91%",
        "cpu_throttling is ruled out by: cgroup_memory_near_limit",
        "cgroup.memory",
        "no container runtime was inspected",
        "Model versions",
        "does not record the version of a model",
        "The case file as the Hub stores it",
    ] {
        assert!(memory.has(expected), "{expected}");
    }
    let disk = page(address, &format!("/incidents/{}/disk-0", encode(host)));
    assert_eq!(disk.status, 200);
    assert!(disk.has("Incident resolved"));
    assert!(disk.has("no data: no case file arrived for this incident"));
    assert!(disk.has("The record lists no finding."));

    let missing = page(address, &format!("/incidents/{}/missing", encode(host)));
    assert_eq!(missing.status, 404);
    assert_eq!(page(address, "/hosts/h_missing").status, 404);
    assert!(page(address, "/unsupported").has("Findings on their own"));
}

#[test]
fn a_request_cannot_choose_the_tenant_and_the_page_never_shows_another_one() {
    let fleet = fleet(1);
    let globex = fleet.env.enroll_host("globex", "secret-node");
    let (_console, address) = local_console(&fleet, Limits::default());
    for path in ["/?tenant=globex", "/incidents?tenant=globex", "/?after=x&tenant=globex"] {
        let reply = page(address, path);
        assert!(!reply.has("secret-node") && !reply.has(&globex.1), "{path}");
    }
    assert_eq!(page(address, &format!("/hosts/{}", encode(&globex.1))).status, 404);
    let client = Client::unix(fleet.env.socket(), "globex").unwrap();
    let console = start(&client, Limits::default());
    let theirs = page(console.local_address().unwrap(), "/");
    assert!(theirs.has("secret-node") && theirs.has("Tenant <code>globex</code>"));
    assert!(!theirs.has(">node-0</a>"), "{}", theirs.body);
    let incidents = page(console.local_address().unwrap(), "/incidents");
    assert!(incidents.has("No incident matches."));
}

#[test]
fn an_operator_console_reads_through_mutual_tls_and_is_scoped_by_its_certificate() {
    let fleet = fleet(2);
    let address = fleet.env.operator_address();
    let client = Client::remote_from_file(&address, "localhost", &fleet.operator).unwrap();
    let console = start(&client, Limits::default());
    let console_address = console.local_address().unwrap();
    let home = page(console_address, "/");
    assert!(home.has("Tenant <code>acme</code>") && home.has(">node-1</a>"));
    let host = &fleet.hosts[1];
    let incident = page(console_address, &format!("/incidents/{}/memory-1", encode(host)));
    assert!(incident.has("memory_cgroup_limit, belief 91%"));

    let bob = fleet.env.enroll_operator("globex", "bob");
    let theirs = Client::remote_from_file(&address, "localhost", &bob).unwrap();
    let console = start(&theirs, Limits::default());
    let console_address = console.local_address().unwrap();
    let home = page(console_address, "/");
    assert!(home.has("Tenant <code>globex</code>"));
    assert!(home.has("No host of this tenant has enrolled yet"));
    assert!(!home.has("node-0"));
    assert_eq!(page(console_address, &format!("/hosts/{}", encode(host))).status, 404);
    let foreign = page(console_address, &format!("/incidents/{}/memory-1", encode(host)));
    assert_eq!(foreign.status, 404);
    assert!(!foreign.has("memory_cgroup_limit"));
}

#[test]
fn a_host_that_never_reported_says_no_data_and_never_zero() {
    let fleet = fleet(1);
    let (_, ghost) = fleet.env.enroll_host("acme", "ghost");
    let (_console, address) = local_console(&fleet, Limits::default());
    let home = page(address, "/");
    let row = home.body.split("<tr><td>").find(|row| row.contains(">ghost</a>")).unwrap();
    let cells: Vec<&str> = row.split("</td><td>").collect();
    assert_eq!(cells[1], "no", "{row}");
    assert_eq!(cells[2], "no data", "{row}");
    assert_eq!(cells[3], "no data", "{row}");
    assert_eq!(cells[5], "no data", "{row}");
    assert!(cells[6].starts_with("no data"), "{row}");
    let detail = page(address, &format!("/hosts/{}", encode(&ghost)));
    assert_eq!(detail.status, 200);
    assert!(detail.has("no data: this host never sent a status document."));
    assert!(detail.has("no data: the Hub holds no status document for this host."));
    assert!(detail.has("no data: the status document has no model section."));
    assert!(detail.has("<dt>Clock skew</dt><dd>no data</dd>"));
    assert!(detail.has("<dt>Last seen</dt><dd>no data</dd>"));
    assert!(detail.has("This host has no incident."));
}

#[test]
fn paging_follows_the_cursors_without_repeating_or_skipping() {
    let fleet = fleet(3);
    let limits = Limits { hosts_per_page: 1, incidents_per_page: 2, ..Limits::default() };
    let (_console, address) = local_console(&fleet, limits);
    let mut names = Vec::new();
    let mut path = "/".to_owned();
    loop {
        let reply = page(address, &path);
        assert_eq!(reply.body.matches("<tbody><tr>").count(), 1);
        let name = reply.body.split(">node-").nth(1).unwrap().chars().next().unwrap();
        names.push(name);
        if reply.has("End of the list.") {
            break;
        }
        path = link(&reply.body, "Next hosts");
        assert!(path.starts_with("/?after="), "{path}");
        assert!(names.len() < 10);
    }
    names.sort_unstable();
    assert_eq!(names, ['0', '1', '2']);

    let mut seen = BTreeSet::new();
    let mut pages = 0;
    let mut path = "/incidents".to_owned();
    loop {
        let reply = page(address, &path);
        pages += 1;
        for row in reply.body.split("<tr><td><a href=\"/incidents/").skip(1) {
            let id = row.split("\">").nth(1).unwrap().split("</a>").next().unwrap();
            assert!(seen.insert(id.to_owned()), "{id} repeated");
        }
        if reply.has("End of the list.") {
            break;
        }
        path = link(&reply.body, "Older incidents");
        assert!(path.starts_with("/incidents?before="), "{path}");
        assert!(pages < 10);
    }
    assert_eq!(seen.len(), 6);
    assert_eq!(pages, 3);
}
