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
    for name in
        ["start", "status", "tenants", "enroll", "revoke", "hosts", "incidents", "case", "join"]
    {
        assert!(help.contains(name), "{name} missing from {help}");
    }
}

#[cfg(feature = "hub")]
mod end_to_end {
    use std::fs;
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
            "[hub]\nenabled = true\naddress = \"{address}\"\nserver_name = \"localhost\"\nidentity = \"{}\"\nspool_dir = \"{}\"\n{FAST_RULE}",
            identity.display(),
            root.join("spool").display()
        ));
        let mut agent_process = spawn_run(&running);
        let delivered = wait_until(Duration::from_secs(30), || {
            let incidents = sysora(&[
                "hub",
                "incidents",
                "--hub-config",
                hub_arg,
                "--tenant",
                "acme",
                "--format",
                "json",
            ]);
            serde_json::from_slice::<Value>(&incidents.stdout).is_ok_and(|value| {
                value["incidents"].as_array().is_some_and(|list| !list.is_empty())
            })
        });
        terminate(&agent_process);
        let stopped = wait_for_exit(&mut agent_process, Duration::from_secs(20));
        assert!(stopped.is_some_and(|status| status.success()));
        assert!(delivered, "the running agent delivered no incident to the Hub");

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
        let host = &hosts["hosts"][0];
        assert_eq!(host["credential"], "active");
        let host_id = host["host_id"].as_str().unwrap().to_owned();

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
}
