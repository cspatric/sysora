#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;

const WORKSPACE_ALLOWED: [&str; 13] = [
    "sysora-audit",
    "sysora-cognition",
    "sysora-graph",
    "sysora-harness",
    "sysora-host",
    "sysora-policy",
    "sysora-probes",
    "sysora-provider",
    "sysora-reasoner",
    "sysora-redact",
    "sysora-secret",
    "sysora-telemetry",
    "sysora-tool",
];

const REASONER_FORBIDDEN: [&str; 24] = [
    "reqwest",
    "hyper",
    "ureq",
    "tokio",
    "rustls",
    "openssl",
    "native-tls",
    "h2",
    "async-std",
    "sysora-agent",
    "sysora-cli",
    "sysora-code",
    "sysora-executor",
    "sysora-hub",
    "sysora-intelligence",
    "sysora-mcp",
    "sysora-sandbox",
    "sysora-provider-http",
    "sysora-provider-openai",
    "sysora-provider-ollama",
    "sysora-provider-anthropic",
    "sysora-provider-bedrock",
    "sysora-provider-gguf",
    "sysora-uplink",
];

const HOST_FORBIDDEN: [&str; 4] =
    ["sysora-reasoner", "sysora-harness", "sysora-provider", "sysora-intelligence"];

fn metadata() -> &'static Value {
    static METADATA: OnceLock<Value> = OnceLock::new();
    METADATA.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
        let output = Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--offline", "--locked", "--manifest-path"])
            .arg(manifest)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    })
}

fn package_id(metadata: &Value, name: &str) -> String {
    metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == name)
        .unwrap_or_else(|| panic!("{name} is not in the workspace"))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn closure(metadata: &Value, root: &str) -> BTreeSet<String> {
    let nodes: BTreeMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| (node["id"].as_str().unwrap(), node))
        .collect();
    let names: BTreeMap<&str, &str> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| (package["id"].as_str().unwrap(), package["name"].as_str().unwrap()))
        .collect();
    let root = package_id(metadata, root);
    let mut seen = BTreeSet::new();
    let mut stack = vec![root.as_str()];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dependency in nodes[id]["deps"].as_array().unwrap() {
            let normal = dependency["dep_kinds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|kind| kind["kind"].is_null());
            if normal {
                stack.push(dependency["pkg"].as_str().unwrap());
            }
        }
    }
    seen.into_iter().map(|id| names[id].to_owned()).collect()
}

#[test]
fn the_workspace_crates_in_the_reasoner_closure_are_the_allowed_ones() {
    let found: Vec<String> = closure(metadata(), "sysora-reasoner")
        .into_iter()
        .filter(|name| name.starts_with("sysora-"))
        .collect();
    assert_eq!(found, WORKSPACE_ALLOWED);
}

#[test]
fn the_reasoner_links_no_network_stack_and_no_vendor_adapter() {
    let found = closure(metadata(), "sysora-reasoner");
    for name in REASONER_FORBIDDEN {
        assert!(!found.contains(name), "{name} is in the reasoner closure");
    }
}

fn tree(package: &str, extra: &[&str]) -> BTreeSet<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let output = Command::new(cargo)
        .args(["tree", "--offline", "--locked", "-e", "normal", "--prefix", "none"])
        .args(["--format", "{p}", "--manifest-path"])
        .arg(manifest)
        .args(["-p", package])
        .args(extra)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_host_agent_and_the_default_cli_do_not_link_the_reasoner() {
    for root in ["sysora-agent", "sysora-collectors", "sysora-cognition", "sysora-cli"] {
        let found = tree(root, &[]);
        for name in HOST_FORBIDDEN {
            assert!(!found.contains(name), "{name} is in the closure of {root}");
        }
    }
}

#[test]
fn the_reasoner_feature_of_the_cli_is_what_links_it() {
    let found = tree("sysora-cli", &["--features", "reasoner"]);
    assert!(found.contains("sysora-reasoner"));
    assert!(found.contains("sysora-harness"));
}

#[test]
fn only_the_cli_depends_on_the_reasoner_and_only_as_an_optional_dependency() {
    let mut dependents = Vec::new();
    for package in metadata()["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        for dependency in package["dependencies"].as_array().unwrap() {
            if dependency["name"] == "sysora-reasoner" && dependency["kind"].is_null() {
                dependents.push((name.to_owned(), dependency["optional"].as_bool().unwrap()));
            }
        }
    }
    assert_eq!(dependents, vec![("sysora-cli".to_owned(), true)]);
}
