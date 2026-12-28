#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

const WORKSPACE_ALLOWED: [&str; 5] =
    ["sysora-audit", "sysora-executor", "sysora-policy", "sysora-telemetry", "sysora-tool"];

const FORBIDDEN: [&str; 14] = [
    "reqwest",
    "hyper",
    "ureq",
    "tokio",
    "rustls",
    "openssl",
    "native-tls",
    "h2",
    "async-std",
    "sysora-harness",
    "sysora-providers",
    "sysora-models",
    "sysora-agent",
    "sysora-hub",
];

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--offline", "--locked", "--manifest-path"])
        .arg(manifest)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn closure(metadata: &Value) -> BTreeSet<String> {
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
    let root = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "sysora-executor")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let mut seen = BTreeSet::new();
    let mut stack = vec![root];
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
fn the_workspace_crates_in_the_closure_are_the_allowed_ones() {
    let found: Vec<String> =
        closure(&metadata()).into_iter().filter(|name| name.starts_with("sysora-")).collect();
    assert_eq!(found, WORKSPACE_ALLOWED);
}

#[test]
fn no_network_model_or_async_crate_is_in_the_closure() {
    let found = closure(&metadata());
    for name in FORBIDDEN {
        assert!(!found.contains(name), "{name} is in the dependency closure");
    }
}

#[test]
fn the_whole_closure_is_the_recorded_allowlist() {
    let found = closure(&metadata());
    let allowed: BTreeSet<String> = ALLOWED.iter().map(|name| (*name).to_owned()).collect();
    let extra: Vec<&String> = found.difference(&allowed).collect();
    assert!(extra.is_empty(), "new crates in the executor closure: {extra:?}");
}

const ALLOWED: [&str; 48] = [
    "bitflags",
    "block-buffer",
    "cfg-if",
    "cmov",
    "const-oid",
    "cpufeatures",
    "crypto-common",
    "ctutils",
    "digest",
    "equivalent",
    "errno",
    "foldhash",
    "hashbrown",
    "hmac",
    "hybrid-array",
    "indexmap",
    "itoa",
    "libc",
    "linux-raw-sys",
    "memchr",
    "proc-macro2",
    "quote",
    "rustix",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "serde_spanned",
    "sha2",
    "syn",
    "sysora-audit",
    "sysora-executor",
    "sysora-policy",
    "sysora-telemetry",
    "sysora-tool",
    "thiserror",
    "thiserror-impl",
    "toml",
    "toml_datetime",
    "toml_parser",
    "toml_writer",
    "typenum",
    "unicode-ident",
    "windows-link",
    "windows-sys",
    "winnow",
    "zeroize",
    "zmij",
];
