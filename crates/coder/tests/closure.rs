use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

type Check = Result<(), Box<dyn Error>>;

const HOST_AGENT: &str = "sysora-agent";
const CODER: &str = "sysora-coder";
const COMMAND_LINE: &str = "sysora-cli";

const NOT_IN_THE_HOST_AGENT: [&str; 10] = [
    "sysora-coder",
    "sysora-harness",
    "sysora-sandbox",
    "sysora-code",
    "sysora-provider",
    "sysora-provider-http",
    "sysora-secret",
    "sysora-tool",
    "sysora-policy",
    "sysora-audit",
];

const NOT_IN_THE_CODER: [&str; 17] = [
    "reqwest",
    "hyper",
    "ureq",
    "tokio",
    "rustls",
    "openssl",
    "native-tls",
    "h2",
    "async-std",
    "sysora-provider-http",
    "sysora-agent",
    "sysora-executor",
    "sysora-hub",
    "sysora-uplink",
    "sysora-transport",
    "sysora-cloud",
    "sysora-models",
];

fn metadata() -> Result<Value, Box<dyn Error>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--offline", "--locked", "--manifest-path"])
        .arg(manifest)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, Box<dyn Error>> {
    value[key].as_array().ok_or_else(|| format!("the metadata has no list named {key}").into())
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, Box<dyn Error>> {
    value[key].as_str().ok_or_else(|| format!("the metadata has no text named {key}").into())
}

fn package<'a>(metadata: &'a Value, name: &str) -> Result<&'a Value, Box<dyn Error>> {
    list(metadata, "packages")?
        .iter()
        .find(|package| package["name"] == name)
        .ok_or_else(|| format!("{name} is not in the workspace").into())
}

fn closure(metadata: &Value, root: &str) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let mut names = BTreeMap::new();
    for entry in list(metadata, "packages")? {
        names.insert(text(entry, "id")?, text(entry, "name")?);
    }
    let mut nodes = BTreeMap::new();
    for node in list(&metadata["resolve"], "nodes")? {
        nodes.insert(text(node, "id")?, node);
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![text(package(metadata, root)?, "id")?];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let node = nodes.get(id).ok_or("a package has no resolve node")?;
        for dependency in list(node, "deps")? {
            let normal = list(dependency, "dep_kinds")?.iter().any(|kind| kind["kind"].is_null());
            if normal {
                stack.push(text(dependency, "pkg")?);
            }
        }
    }
    Ok(seen.into_iter().filter_map(|id| names.get(id).map(|name| (*name).to_owned())).collect())
}

fn reachable(features: &Value, start: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![start.to_owned()];
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(items) = features[name.as_str()].as_array() {
            stack.extend(items.iter().filter_map(Value::as_str).map(ToOwned::to_owned));
        }
    }
    seen
}

#[test]
fn the_host_agent_links_neither_the_coder_nor_what_only_the_coder_needs() -> Check {
    let metadata = metadata()?;
    let found = closure(&metadata, HOST_AGENT)?;
    assert!(found.contains(HOST_AGENT));
    for name in NOT_IN_THE_HOST_AGENT {
        assert!(!found.contains(name), "the host agent links {name}");
    }
    Ok(())
}

#[test]
fn the_coder_links_no_network_client_and_nothing_that_acts_on_the_host() -> Check {
    let metadata = metadata()?;
    let found = closure(&metadata, CODER)?;
    assert!(found.contains("sysora-sandbox") && found.contains("sysora-harness"));
    for name in NOT_IN_THE_CODER {
        assert!(!found.contains(name), "the coder links {name}");
    }
    Ok(())
}

#[test]
fn only_the_command_line_depends_on_the_coder_and_only_behind_a_feature() -> Check {
    let metadata = metadata()?;
    let mut dependents = BTreeSet::new();
    for entry in list(&metadata, "packages")? {
        for dependency in list(entry, "dependencies")? {
            if dependency["name"] == CODER && dependency["kind"].is_null() {
                dependents.insert(text(entry, "name")?.to_owned());
                assert_eq!(
                    dependency["optional"], true,
                    "{} links the coder always",
                    entry["name"]
                );
            }
        }
    }
    assert_eq!(dependents, BTreeSet::from([COMMAND_LINE.to_owned()]));
    let cli = package(&metadata, COMMAND_LINE)?;
    let features = &cli["features"];
    let default = reachable(features, "default");
    assert!(!default.contains("coder"), "the default features enable the coder");
    assert!(!default.contains("dep:sysora-coder"));
    assert!(reachable(features, "coder").contains("dep:sysora-coder"));
    Ok(())
}
