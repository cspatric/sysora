use std::io::{BufRead, BufReader, Write};

use sysora_sandbox::{Backend, Choice, HelperCommand, Request, Sandbox, Settings, Tier};

#[test]
fn an_interactive_command_keeps_its_stdio_and_is_killed_on_drop() {
    let sandbox = Sandbox::detect(HelperCommand::new(env!("CARGO_BIN_EXE_sysora-sandbox-helper")));
    let workspace = tempfile::tempdir().unwrap();
    let request = Request {
        argv: vec!["/bin/cat".to_owned()],
        workspace: workspace.path().to_path_buf(),
        settings: Settings::default(),
    };
    for backend in [Backend::NativeNamespaces, Backend::NativeProcess] {
        if !sandbox.report().is_available(backend) {
            let _ = writeln!(
                std::io::stderr(),
                "skipped: {} is unavailable on this host",
                backend.label()
            );
            continue;
        }
        let choice =
            Choice { required_tier: Tier::Process, backend: Some(backend), use_cgroup: false };
        let mut running = sandbox.spawn_interactive(&request, &choice).unwrap();
        let mut input = running.child.stdin.take().unwrap();
        let mut output = BufReader::new(running.child.stdout.take().unwrap());
        input.write_all(b"ping\n").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "ping\n", "{}", backend.label());
        drop(input);
        running.kill();
    }
}
