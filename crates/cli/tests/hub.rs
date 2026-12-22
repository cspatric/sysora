#![allow(clippy::unwrap_used, clippy::panic, clippy::too_many_lines)]

#[cfg(test)]
#[allow(dead_code)]
mod support;

#[cfg(not(feature = "uplink"))]
use support::{Fixture, sysora_with};
use support::{sysora, text};

#[cfg(not(feature = "hub"))]
#[test]
fn hub_commands_say_which_feature_is_missing_in_a_default_build() {
    let output = sysora(&["hub", "status", "--socket", "/nonexistent/api.sock"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--features hub"), "{}", text(&output.stderr));
}

#[cfg(not(feature = "uplink"))]
#[test]
fn an_enabled_hub_section_is_refused_by_a_build_without_the_uplink() {
    let fixture = Fixture::new();
    let config = fixture.config("[hub]\nenabled = true\naddress = \"192.0.2.10:7443\"\n");
    let output = sysora_with(&config, &["run"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("--features uplink"), "{}", text(&output.stderr));
    let join = sysora_with(&config, &["hub", "join", "--token", "x"]);
    assert_eq!(join.status.code(), Some(1));
}

#[test]
fn the_hub_help_lists_every_subcommand() {
    let output = sysora(&["hub", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = text(&output.stdout);
    for name in [
        "start",
        "status",
        "tenants",
        "enroll",
        "revoke",
        "operators",
        "hosts",
        "incidents",
        "case",
        "agent-status",
        "notify",
        "otel",
        "join",
    ] {
        assert!(help.contains(name), "{name} missing from {help}");
    }
}

#[cfg(feature = "hub")]
mod end_to_end {
    use std::fs;
    use std::io::Read;
    use std::net::TcpListener;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use serde_json::Value;

    use crate::support::{
        Fixture, spawn_run, sysora, sysora_with, terminate, text, wait_for_exit, wait_until,
    };

    const FAST_RULE: &str = r#"
[observers.threshold]
defaults = false

[[observers.threshold.rules]]
id = "test.memory"
description = "Memory is high"
metric = "mem.used_percent"
domain = "memory"
comparison = "above"
warning = 90.0
raise_after = 1
"#;

    struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_host_enrolls_through_the_cli_and_the_operator_can_revoke_it() {
        let fixture = Fixture::new();
        let root = fixture.root().to_path_buf();
        let port = free_port();
        let socket = root.join("api.sock");
        let hub_config = root.join("hub.toml");
        fs::write(
            &hub_config,
            format!(
                "data_dir = \"{}\"\nlisten = \"127.0.0.1:{port}\"\nserver_names = [\"localhost\"]\napi_listen = \"unix:{}\"\n",
                root.join("hub").display(),
                socket.display()
            ),
        )
        .unwrap();
        let hub_arg = hub_config.to_str().unwrap();
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_sysora"))
                .args(["hub", "start", "--hub-config", hub_arg])
                .env_remove("SYSORA_CONFIG")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(wait_until(Duration::from_secs(20), || socket.exists()));

        let status = sysora(&["hub", "status", "--hub-config", hub_arg, "--format", "json"]);
        assert_eq!(status.status.code(), Some(0), "{}", text(&status.stderr));
        let status: Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(status["tenants"], 0);

        let enrolled = sysora(&[
            "hub",
            "enroll",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--name",
            "node-1",
            "--format",
            "json",
        ]);
        assert_eq!(enrolled.status.code(), Some(0), "{}", text(&enrolled.stderr));
        let token = serde_json::from_slice::<Value>(&enrolled.stdout).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();

        let identity = root.join("identity.pem");
        let agent = fixture.config(&format!("[hub]\nidentity = \"{}\"\n", identity.display()));
        let address = format!("127.0.0.1:{port}");
        let join = sysora_with(
            &agent,
            &[
                "hub",
                "join",
                "--token",
                &token,
                "--address",
                &address,
                "--server-name",
                "localhost",
                "--name",
                "node-1",
            ],
        );
        assert_eq!(join.status.code(), Some(0), "{}", text(&join.stderr));
        assert!(text(&join.stdout).contains("tenant acme"));
        assert!(identity.exists());

        let again = sysora_with(
            &agent,
            &[
                "hub",
                "join",
                "--token",
                &token,
                "--address",
                &address,
                "--server-name",
                "localhost",
            ],
        );
        assert_eq!(again.status.code(), Some(1), "a token is usable once");

        fixture.set_memory_used(95);
        let running = fixture.config(&format!(
            "[hub]\nenabled = true\naddress = \"{address}\"\nserver_name = \"localhost\"\nidentity = \"{}\"\nspool_dir = \"{}\"\nsend_status = true\nsend_cases = true\nstatus_period = \"10s\"\n\n[graph]\nenabled = true\n\n[collectors.process]\nscan = true\n\n[investigation]\nenabled = true\ncases_dir = \"{}\"\nwall_budget = \"1s\"\n{FAST_RULE}",
            identity.display(),
            root.join("spool").display(),
            root.join("cases").display()
        ));
        let informative =
            fs::read_to_string(&running).unwrap().replace("level = \"warn\"", "level = \"info\"");
        fs::write(&running, informative).unwrap();
        let mut agent_process = spawn_run(&running);
        let hub_json = |arguments: &[&str]| {
            let mut full = vec!["hub"];
            full.extend_from_slice(arguments);
            full.extend_from_slice(&["--hub-config", hub_arg, "--format", "json"]);
            sysora(&full)
        };
        let delivered = wait_until(Duration::from_secs(30), || {
            let incidents = hub_json(&["incidents", "--tenant", "acme"]);
            serde_json::from_slice::<Value>(&incidents.stdout).is_ok_and(|value| {
                value["incidents"].as_array().is_some_and(|list| !list.is_empty())
            })
        });
        let hosts = hub_json(&["hosts", "--tenant", "acme"]);
        let hosts: Value = serde_json::from_slice(&hosts.stdout).unwrap();
        let host_id = hosts["hosts"][0]["host_id"].as_str().unwrap_or_default().to_owned();
        let reported = wait_until(Duration::from_secs(30), || {
            let report = hub_json(&["agent-status", "--tenant", "acme", "--host", &host_id]);
            serde_json::from_slice::<Value>(&report.stdout)
                .is_ok_and(|value| value["status"]["running"] == true)
        });
        let incident_id = hub_json(&["incidents", "--tenant", "acme"]);
        let incident_id: Value = serde_json::from_slice(&incident_id.stdout).unwrap();
        let incident_id = incident_id["incidents"][0]["id"].as_str().unwrap_or_default().to_owned();
        let case_arguments = ["case", incident_id.as_str(), "--tenant", "acme", "--host", &host_id];
        let case_arrived =
            wait_until(Duration::from_secs(30), || hub_json(&case_arguments).status.success());
        terminate(&agent_process);
        let stopped = wait_for_exit(&mut agent_process, Duration::from_secs(20));
        let mut log = String::new();
        agent_process.stderr.take().unwrap().read_to_string(&mut log).unwrap();
        assert!(stopped.is_some_and(|status| status.success()), "{log}");
        assert!(log.contains("connected to the Hub"), "{log}");
        assert!(delivered, "the running agent delivered no incident to the Hub");
        assert!(reported, "the running agent delivered no status to the Hub");
        assert!(case_arrived, "the running agent delivered no case file to the Hub");

        let hosts = hub_json(&["hosts", "--tenant", "acme"]);
        let hosts: Value = serde_json::from_slice(&hosts.stdout).unwrap();
        let host = &hosts["hosts"][0];
        assert_eq!(host["credential"], "active");
        assert_eq!(host["status"]["level"], "normal");
        assert!(host["status"]["version"].is_string());
        let table = sysora(&["hub", "hosts", "--hub-config", hub_arg, "--tenant", "acme"]);
        let table = text(&table.stdout);
        assert!(table.contains("LEVEL") && table.contains("normal"), "{table}");
        let report = sysora(&[
            "hub",
            "agent-status",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--host",
            &host_id,
        ]);
        assert_eq!(report.status.code(), Some(0), "{}", text(&report.stderr));
        let report = text(&report.stdout);
        assert!(report.contains("running          true"), "{report}");
        assert!(report.contains("level            normal"), "{report}");
        let case = hub_json(&case_arguments);
        let case: Value = serde_json::from_slice(&case.stdout).unwrap();
        assert_eq!(case["content"]["id"], incident_id.as_str());
        let missing = sysora(&[
            "hub",
            "agent-status",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--host",
            "nope",
        ]);
        assert_eq!(missing.status.code(), Some(1));
        assert!(text(&missing.stderr).contains("404"), "{}", text(&missing.stderr));

        let other = sysora(&[
            "hub",
            "hosts",
            "--hub-config",
            hub_arg,
            "--tenant",
            "globex",
            "--format",
            "json",
        ]);
        let other: Value = serde_json::from_slice(&other.stdout).unwrap();
        assert_eq!(other["hosts"].as_array().unwrap().len(), 0);

        let revoked = sysora(&[
            "hub",
            "revoke",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--host",
            &host_id,
        ]);
        assert_eq!(revoked.status.code(), Some(0), "{}", text(&revoked.stderr));
        let hosts = sysora(&[
            "hub",
            "hosts",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--format",
            "json",
        ]);
        let hosts: Value = serde_json::from_slice(&hosts.stdout).unwrap();
        assert_eq!(hosts["hosts"][0]["credential"], "revoked");

        let unknown = sysora(&[
            "hub",
            "revoke",
            "--hub-config",
            hub_arg,
            "--tenant",
            "acme",
            "--host",
            "nope",
        ]);
        assert_eq!(unknown.status.code(), Some(1));
        assert!(text(&unknown.stderr).contains("404"), "{}", text(&unknown.stderr));

        let text_hosts = sysora(&["hub", "hosts", "--hub-config", hub_arg, "--tenant", "acme"]);
        assert!(text(&text_hosts.stdout).contains("revoked"));

        terminate(&server.0);
        let exit = wait_for_exit(&mut server.0, Duration::from_secs(10));
        assert!(exit.is_some_and(|status| status.success()));
    }

    #[test]
    fn an_operator_enrolls_through_the_cli_and_reads_the_hub_over_the_network() {
        let fixture = Fixture::new();
        let root = fixture.root().to_path_buf();
        let port = free_port();
        let operator_port = free_port();
        let socket = root.join("api.sock");
        let hub_config = root.join("hub.toml");
        fs::write(
            &hub_config,
            format!(
                "data_dir = \"{}\"\nlisten = \"127.0.0.1:{port}\"\nserver_names = [\"localhost\"]\napi_listen = \"unix:{}\"\noperator_listen = \"127.0.0.1:{operator_port}\"\n",
                root.join("hub").display(),
                socket.display()
            ),
        )
        .unwrap();
        let hub_arg = hub_config.to_str().unwrap();
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_sysora"))
                .args(["hub", "start", "--hub-config", hub_arg])
                .env_remove("SYSORA_CONFIG")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(wait_until(Duration::from_secs(20), || socket.exists()));
        let hub_json = |arguments: &[&str]| {
            let mut full = vec!["hub"];
            full.extend_from_slice(arguments);
            full.extend_from_slice(&["--hub-config", hub_arg, "--format", "json"]);
            sysora(&full)
        };
        let token_of = |output: std::process::Output| {
            assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["token"]
                .as_str()
                .unwrap()
                .to_owned()
        };

        let address = format!("127.0.0.1:{port}");
        let identity = root.join("identity.pem");
        let agent = fixture.config(&format!("[hub]\nidentity = \"{}\"\n", identity.display()));
        let host_token = token_of(hub_json(&["enroll", "--tenant", "acme", "--name", "node-1"]));
        let joined = sysora_with(
            &agent,
            &[
                "hub",
                "join",
                "--token",
                &host_token,
                "--address",
                &address,
                "--server-name",
                "localhost",
                "--name",
                "node-1",
            ],
        );
        assert_eq!(joined.status.code(), Some(0), "{}", text(&joined.stderr));

        let operator_token = token_of(hub_json(&[
            "enroll", "--tenant", "acme", "--name", "alice", "--role", "operator",
        ]));
        let operator_identity = root.join("operators").join("alice.pem");
        let operator_path = operator_identity.to_str().unwrap();
        let without_path = sysora(&[
            "hub",
            "join",
            "--role",
            "operator",
            "--token",
            &operator_token,
            "--address",
            &address,
        ]);
        assert_eq!(without_path.status.code(), Some(1));
        assert!(
            text(&without_path.stderr).contains("--identity"),
            "{}",
            text(&without_path.stderr)
        );
        let enrolled = sysora(&[
            "hub",
            "join",
            "--role",
            "operator",
            "--token",
            &operator_token,
            "--address",
            &address,
            "--server-name",
            "localhost",
            "--name",
            "alice",
            "--identity",
            operator_path,
        ]);
        assert_eq!(enrolled.status.code(), Some(0), "{}", text(&enrolled.stderr));
        assert!(text(&enrolled.stdout).contains("Enrolled as operator op_alice_"));
        assert!(operator_identity.exists());

        let remote = format!("127.0.0.1:{operator_port}");
        let read = |tenant: &str, extra: &[&str]| {
            let mut arguments = vec![
                "hub",
                "hosts",
                "--remote",
                remote.as_str(),
                "--identity",
                operator_path,
                "--server-name",
                "localhost",
                "--tenant",
                tenant,
                "--format",
                "json",
            ];
            arguments.extend_from_slice(extra);
            sysora(&arguments)
        };
        let hosts = read("acme", &[]);
        assert_eq!(hosts.status.code(), Some(0), "{}", text(&hosts.stderr));
        let hosts: Value = serde_json::from_slice(&hosts.stdout).unwrap();
        assert_eq!(hosts["hosts"].as_array().unwrap().len(), 1);
        assert_eq!(hosts["hosts"][0]["credential"], "active");

        let foreign = read("globex", &[]);
        assert_eq!(foreign.status.code(), Some(1));
        assert!(text(&foreign.stderr).contains("403"), "{}", text(&foreign.stderr));

        let write = sysora(&[
            "hub",
            "enroll",
            "--remote",
            remote.as_str(),
            "--identity",
            operator_path,
            "--tenant",
            "acme",
        ]);
        assert_eq!(write.status.code(), Some(1));
        assert!(text(&write.stderr).contains("local API socket"), "{}", text(&write.stderr));
        let lonely = sysora(&["hub", "hosts", "--remote", remote.as_str(), "--tenant", "acme"]);
        assert_eq!(lonely.status.code(), Some(2), "{}", text(&lonely.stderr));

        let operators = hub_json(&["operators", "--tenant", "acme"]);
        let operators: Value = serde_json::from_slice(&operators.stdout).unwrap();
        let operator_id = operators["operators"][0]["operator_id"].as_str().unwrap().to_owned();
        assert_eq!(operators["operators"][0]["credential"], "active");
        let listing = sysora(&["hub", "operators", "--hub-config", hub_arg, "--tenant", "acme"]);
        assert!(text(&listing.stdout).contains(&operator_id), "{}", text(&listing.stdout));

        let revoked = hub_json(&["revoke", "--tenant", "acme", "--host", &operator_id]);
        assert_eq!(revoked.status.code(), Some(0), "{}", text(&revoked.stderr));
        let after = read("acme", &[]);
        assert_eq!(after.status.code(), Some(1));
        let operators = hub_json(&["operators", "--tenant", "acme"]);
        let operators: Value = serde_json::from_slice(&operators.stdout).unwrap();
        assert_eq!(operators["operators"][0]["credential"], "revoked");

        terminate(&server.0);
        let exit = wait_for_exit(&mut server.0, Duration::from_secs(10));
        assert!(exit.is_some_and(|status| status.success()));
    }

    #[cfg(any(feature = "notify", feature = "otel"))]
    fn webhook_sink() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        use std::io::{Read, Write};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&bodies);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut data = Vec::new();
                let mut chunk = [0_u8; 4096];
                let (head_end, length) = loop {
                    let Ok(read) = stream.read(&mut chunk) else { break (0, 0) };
                    if read == 0 {
                        break (0, 0);
                    }
                    data.extend_from_slice(&chunk[..read]);
                    if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..at]).to_ascii_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (at + 4, length);
                    }
                };
                while head_end > 0 && data.len() < head_end + length {
                    match stream.read(&mut chunk) {
                        Ok(read) if read > 0 => data.extend_from_slice(&chunk[..read]),
                        _ => break,
                    }
                }
                if head_end > 0
                    && let Ok(value) = serde_json::from_slice(&data[head_end..])
                {
                    seen.lock().unwrap().push(value);
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });
        (port, bodies)
    }

    #[cfg(feature = "notify")]
    #[test]
    fn notification_channels_are_listed_and_tested_through_the_cli() {
        let (hook_port, bodies) = webhook_sink();
        let fixture = Fixture::new();
        let root = fixture.root().to_path_buf();
        let socket = root.join("api.sock");
        let hub_config = root.join("hub.toml");
        fs::write(
            &hub_config,
            format!(
                "data_dir = \"{}\"\nlisten = \"127.0.0.1:{}\"\nserver_names = [\"localhost\"]\napi_listen = \"unix:{}\"\n\n[notify]\n\n[[notify.channels]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"http://127.0.0.1:{hook_port}/hook\"\nallow = [\"hooks.example.com\"]\nretry_backoff = \"10ms\"\n",
                root.join("hub").display(),
                free_port(),
                socket.display()
            ),
        )
        .unwrap();
        let hub_arg = hub_config.to_str().unwrap();
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_sysora"))
                .args(["hub", "start", "--hub-config", hub_arg])
                .env_remove("SYSORA_CONFIG")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(wait_until(Duration::from_secs(20), || socket.exists()));

        let listing = sysora(&["hub", "notify", "status", "--hub-config", hub_arg]);
        assert_eq!(listing.status.code(), Some(0), "{}", text(&listing.stderr));
        let listing = text(&listing.stdout);
        assert!(
            listing.contains("hook") && listing.contains("webhook") && listing.contains("live"),
            "{listing}"
        );

        let sent = sysora(&["hub", "notify", "test", "hook", "--hub-config", hub_arg]);
        assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
        let sent = text(&sent.stdout);
        assert!(sent.contains("delivered") && sent.contains("HTTP 200"), "{sent}");
        assert_eq!(bodies.lock().unwrap().len(), 1);
        assert_eq!(bodies.lock().unwrap()[0]["event"], "test");

        let dry = sysora(&["hub", "notify", "test", "hook", "--dry-run", "--hub-config", hub_arg]);
        assert_eq!(dry.status.code(), Some(0), "{}", text(&dry.stderr));
        assert!(text(&dry.stdout).contains("dry run, nothing was sent"), "{}", text(&dry.stdout));
        assert_eq!(bodies.lock().unwrap().len(), 1);

        let json =
            sysora(&["hub", "notify", "test", "hook", "--hub-config", hub_arg, "--format", "json"]);
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!((json["delivered"].as_bool(), json["status"].as_u64()), (Some(true), Some(200)));

        let unknown = sysora(&["hub", "notify", "test", "nope", "--hub-config", hub_arg]);
        assert_eq!(unknown.status.code(), Some(1));
        assert!(text(&unknown.stderr).contains("nope"), "{}", text(&unknown.stderr));

        let remote = sysora(&[
            "hub",
            "notify",
            "status",
            "--remote",
            "127.0.0.1:1",
            "--identity",
            "/nonexistent/operator.pem",
        ]);
        assert_eq!(remote.status.code(), Some(1));
        assert!(text(&remote.stderr).contains("local API socket"), "{}", text(&remote.stderr));

        let after =
            sysora(&["hub", "notify", "status", "--hub-config", hub_arg, "--format", "json"]);
        let after: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(after["channels"][0]["sent"], 0);

        terminate(&server.0);
        let exit = wait_for_exit(&mut server.0, Duration::from_secs(10));
        assert!(exit.is_some_and(|status| status.success()));
    }

    #[cfg(feature = "otel")]
    #[test]
    fn the_opentelemetry_export_is_inspected_and_tested_through_the_cli() {
        let (collector_port, bodies) = webhook_sink();
        let fixture = Fixture::new();
        let root = fixture.root().to_path_buf();
        let socket = root.join("api.sock");
        let hub_config = root.join("hub.toml");
        fs::write(
            &hub_config,
            format!(
                "data_dir = \"{}\"\nlisten = \"127.0.0.1:{}\"\nserver_names = [\"localhost\"]\napi_listen = \"unix:{}\"\n\n[otel]\nendpoint = \"http://127.0.0.1:{collector_port}\"\nallow = [\"collector.example.com\"]\nretry_backoff = \"10ms\"\n",
                root.join("hub").display(),
                free_port(),
                socket.display()
            ),
        )
        .unwrap();
        let hub_arg = hub_config.to_str().unwrap();
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_sysora"))
                .args(["hub", "start", "--hub-config", hub_arg])
                .env_remove("SYSORA_CONFIG")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(wait_until(Duration::from_secs(20), || socket.exists()));

        let listing = sysora(&["hub", "otel", "status", "--hub-config", hub_arg]);
        assert_eq!(listing.status.code(), Some(0), "{}", text(&listing.stderr));
        let listing = text(&listing.stdout);
        assert!(
            listing.contains(&format!("127.0.0.1:{collector_port}")) && listing.contains("live"),
            "{listing}"
        );

        let sent = sysora(&["hub", "otel", "test", "--hub-config", hub_arg]);
        assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
        let sent = text(&sent.stdout);
        assert!(sent.contains("delivered") && sent.contains("HTTP 200"), "{sent}");
        assert_eq!(bodies.lock().unwrap().len(), 1);
        assert!(bodies.lock().unwrap()[0]["resourceLogs"].is_array());

        let dry = sysora(&["hub", "otel", "test", "--dry-run", "--hub-config", hub_arg]);
        assert_eq!(dry.status.code(), Some(0), "{}", text(&dry.stderr));
        assert!(text(&dry.stdout).contains("dry run, nothing was sent"), "{}", text(&dry.stdout));
        assert_eq!(bodies.lock().unwrap().len(), 1);

        let json = sysora(&["hub", "otel", "test", "--hub-config", hub_arg, "--format", "json"]);
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!((json["delivered"].as_bool(), json["status"].as_u64()), (Some(true), Some(200)));

        let remote = sysora(&[
            "hub",
            "otel",
            "status",
            "--remote",
            "127.0.0.1:1",
            "--identity",
            "/nonexistent/operator.pem",
        ]);
        assert_eq!(remote.status.code(), Some(1));
        assert!(text(&remote.stderr).contains("local API socket"), "{}", text(&remote.stderr));

        let after = sysora(&["hub", "otel", "status", "--hub-config", hub_arg, "--format", "json"]);
        let after: Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(after["export"]["queued"], 0);

        terminate(&server.0);
        let exit = wait_for_exit(&mut server.0, Duration::from_secs(10));
        assert!(exit.is_some_and(|status| status.success()));
    }
}
