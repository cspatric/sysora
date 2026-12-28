#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use support::fleet;
use sysora_sdk::{Client, IncidentQuery};

const SCRIPT: &str = r"
import fs from 'node:fs';

const [, , sdkUrl, socket, address, identityPath, host, tamperedPath] = process.argv;
const { Client, caseDocument } = await import(sdkUrl);

async function summary(client) {
  const hosts = (await client.hosts()).items.map((item) => item.host_id).sort();
  const incidents = (await client.incidents()).items.map((item) => `${item.host_id}/${item.id}`).sort();
  const open = (await client.incidents({ openOnly: true })).items.length;
  const status = await client.hostStatus(host);
  const document = caseDocument(await client.caseFile(host, 'memory-0'));
  const feed = await client.follow({}, 'beginning').poll();
  return {
    hosts,
    incidents,
    open,
    running: status.status.running,
    leading: document.leading,
    feed: feed.length,
    missing: (await client.host('h-missing')) === null,
  };
}

const local = Client.unix(socket, 'acme');
const remote = await Client.remoteFromFile(address, 'localhost', identityPath);

const text = fs.readFileSync(identityPath, 'utf8');
const block = /(BEGIN SYSORA IDENTITY-----\r?\n)([\s\S]*?)(\r?\n-----END)/;
const found = block.exec(text);
const fields = JSON.parse(Buffer.from(found[2].replace(/\s+/g, ''), 'base64').toString('utf8'));
fields.hub_pin = (fields.hub_pin[0] === '0' ? '1' : '0') + fields.hub_pin.slice(1);
const encoded = Buffer.from(JSON.stringify(fields)).toString('base64');
fs.writeFileSync(tamperedPath, text.replace(block, `$1${encoded}$3`), { mode: 0o600 });
const wrong = await Client.remoteFromFile(address, 'localhost', tamperedPath);
let wrongCode = null;
try {
  await wrong.status();
} catch (error) {
  wrongCode = error.code;
}

console.log(
  JSON.stringify({
    local: await summary(local),
    remote: await summary(remote),
    tenants: await remote.tenants(),
    credentialTenant: remote.credentialTenant,
    wrongCode,
  }),
);
";

fn rust_summary(client: &Client, host: &str) -> Value {
    let mut hosts: Vec<String> =
        client.hosts().unwrap().items.into_iter().map(|item| item.host_id).collect();
    hosts.sort();
    let mut incidents: Vec<String> = client
        .incidents(&IncidentQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|item| format!("{}/{}", item.host_id, item.id))
        .collect();
    incidents.sort();
    let open =
        client.incidents(&IncidentQuery { open_only: true, host: None }).unwrap().items.len();
    let status = client.host_status(host).unwrap().unwrap();
    let case = client.case_file(host, "memory-0").unwrap().unwrap();
    json!({
        "hosts": hosts,
        "incidents": incidents,
        "open": open,
        "running": status.status["running"],
        "leading": case.document().unwrap().leading,
        "feed": incidents.len(),
        "missing": client.host("h-missing").unwrap().is_none(),
    })
}

#[test]
#[ignore = "needs Node.js 20 or later; set SYSORA_NODE to its path, or have node on PATH"]
fn the_node_client_reads_a_real_hub_like_the_rust_client() {
    let fleet = fleet(3);
    let dir = tempfile::TempDir::new().unwrap();
    let script = dir.path().join("cross.mjs");
    fs::write(&script, SCRIPT).unwrap();
    let sdk = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/sdk/src/index.js")
        .canonicalize()
        .unwrap();
    let node = std::env::var("SYSORA_NODE").unwrap_or_else(|_| "node".to_owned());
    let tampered = dir.path().join("tampered.pem");
    let output = Command::new(node)
        .arg(&script)
        .arg(format!("file://{}", sdk.display()))
        .arg(fleet.env.socket())
        .arg(fleet.env.operator_address())
        .arg(&fleet.operator)
        .arg(&fleet.hosts[0])
        .arg(&tampered)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).chars().take(2000).collect::<String>()
    );
    let seen: Value = serde_json::from_slice(&output.stdout).unwrap();

    let local = Client::unix(fleet.env.socket(), "acme").unwrap();
    let remote =
        Client::remote_from_file(&fleet.env.operator_address(), "localhost", &fleet.operator)
            .unwrap();
    let host = &fleet.hosts[0];
    let expected_local = rust_summary(&local, host);
    let expected_remote = rust_summary(&remote, host);
    assert_eq!(seen["local"], expected_local);
    assert_eq!(seen["remote"], expected_remote);
    assert_eq!(seen["local"], seen["remote"]);
    assert_eq!(seen["tenants"], json!(["acme"]));
    assert_eq!(seen["credentialTenant"], "acme");
    assert_eq!(seen["wrongCode"], "transport");
}
