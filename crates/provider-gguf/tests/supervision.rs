#[cfg(test)]
mod supervision {
    use std::ops::ControlFlow;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use sysora_provider::{
        CallOptions, Cancel, DeclaredCapabilities, ErrorKind, FinishReason, Gateway, Provider,
        StreamEvent, Usage,
    };
    use sysora_provider_contract::suite;
    use sysora_provider_gguf::{GgufConfig, GgufProvider, digest_of};
    use sysora_secret::Resolver;

    const ANSWER: &str = "The disk is 91% full.";

    struct Rig {
        directory: tempfile::TempDir,
        binary: PathBuf,
        model: PathBuf,
        runtime: PathBuf,
        digest: String,
    }

    fn example() -> PathBuf {
        let executable = std::env::current_exe().expect("the path of the test binary");
        let profile = executable
            .ancestors()
            .find(|path| path.file_name().is_some_and(|name| name == "debug" || name == "release"))
            .expect("the test binary lives under a debug or release directory");
        let path = profile.join("examples").join("fake_llama_server");
        assert!(path.exists(), "build the example first: cargo test -p sysora-provider-gguf");
        path
    }

    fn model_bytes(version: u32, directives: &str) -> Vec<u8> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(directives.as_bytes());
        bytes
    }

    fn rig(directives: &str) -> Rig {
        let directory = tempfile::tempdir().expect("a temporary directory");
        let binary = directory.path().join("llama-server");
        std::fs::copy(example(), &binary).expect("copy the fake server");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        let model = directory.path().join("model.gguf");
        let bytes = model_bytes(3, directives);
        std::fs::write(&model, &bytes).expect("write the model");
        let runtime = directory.path().join("run");
        std::fs::create_dir(&runtime).expect("create the runtime directory");
        let digest = digest_of(&bytes[..]).expect("hash the model");
        Rig { directory, binary, model, runtime, digest }
    }

    fn config(rig: &Rig) -> GgufConfig {
        let mut config = GgufConfig::new(&rig.binary, &rig.model, &rig.digest, "local");
        config.runtime_dir = Some(rig.runtime.clone());
        config.startup_timeout = Duration::from_secs(20);
        config.stop_grace = Duration::from_millis(500);
        config
    }

    fn provider(config: GgufConfig) -> Arc<GgufProvider> {
        Arc::new(
            GgufProvider::new(config, Resolver::from_process()).expect("a valid configuration"),
        )
    }

    fn gateway(provider: &Arc<GgufProvider>) -> Gateway {
        let declared = DeclaredCapabilities { context_window: Some(8192), ..Default::default() };
        suite::gateway(Arc::clone(provider) as Arc<dyn Provider>, "local", declared)
    }

    fn ask(gateway: &Gateway) -> Result<String, sysora_provider::ProviderError> {
        gateway.complete("r", &suite::ask(), &Cancel::new()).map(|done| done.response.text())
    }

    fn gone(pid: u32) -> bool {
        !Path::new(&format!("/proc/{pid}")).exists()
    }

    fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn field<'a>(text: &'a str, name: &str) -> &'a str {
        text.split(';')
            .find_map(|part| part.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("no {name} in {text}"))
    }

    fn contains_hex_run(text: &str, length: usize) -> bool {
        let mut run = 0;
        for character in text.chars() {
            run = if character.is_ascii_hexdigit() { run + 1 } else { 0 };
            if run >= length {
                return true;
            }
        }
        false
    }

    fn leftovers(rig: &Rig) -> usize {
        std::fs::read_dir(&rig.runtime).map_or(0, Iterator::count)
    }

    #[test]
    fn nothing_runs_until_the_first_call_and_the_child_is_reused_afterwards() {
        let rig = rig("");
        let provider = provider(config(&rig));
        assert_eq!(provider.pid(), None);
        assert_eq!(provider.starts(), 0);
        let gateway = gateway(&provider);
        assert_eq!(ask(&gateway).unwrap(), ANSWER);
        let pid = provider.pid().expect("the child runs now");
        assert_eq!(ask(&gateway).unwrap(), ANSWER);
        assert_eq!(provider.pid(), Some(pid));
        assert_eq!(provider.starts(), 1);
        assert_eq!(provider.kind(), "gguf");
    }

    #[test]
    fn the_child_gets_a_fixed_command_line_no_environment_a_private_key_and_limits() {
        let rig = rig("echo=1");
        let mut settings = config(&rig);
        settings.context_size = Some(2048);
        settings.threads = Some(2);
        settings.max_open_files = 64;
        settings.max_address_space = Some(8 * 1024 * 1024 * 1024);
        let provider = provider(settings);
        let described = ask(&gateway(&provider)).unwrap();
        let arguments: Vec<&str> = field(&described, "args").split(' ').collect();
        let port = arguments[arguments.iter().position(|a| *a == "--port").unwrap() + 1];
        assert!(port.parse::<u16>().is_ok(), "{port}");
        let key_file =
            arguments[arguments.iter().position(|a| *a == "--api-key-file").unwrap() + 1];
        assert!(key_file.starts_with(rig.runtime.to_str().unwrap()), "{key_file}");
        let expected = [
            "--model",
            rig.model.to_str().unwrap(),
            "--host",
            "127.0.0.1",
            "--port",
            port,
            "--api-key-file",
            key_file,
            "--alias",
            "local",
            "--ctx-size",
            "2048",
            "--threads",
            "2",
        ];
        assert_eq!(arguments, expected);
        assert_eq!(field(&described, "env"), "0");
        assert_eq!(field(&described, "core"), "0");
        assert_eq!(field(&described, "nofile"), "64");
        assert_eq!(field(&described, "as"), "8589934592");
        assert_eq!(field(&described, "keymode"), "600");
        assert_eq!(field(&described, "group"), "true");
        let pid = provider.pid().unwrap();
        provider.stop();
        assert!(gone(pid));
    }

    #[test]
    fn the_key_directory_exists_while_the_child_runs_and_is_gone_after_a_stop() {
        let rig = rig("");
        let provider = provider(config(&rig));
        ask(&gateway(&provider)).unwrap();
        assert_eq!(leftovers(&rig), 1);
        let pid = provider.pid().unwrap();
        provider.stop();
        assert_eq!(provider.pid(), None);
        assert!(gone(pid));
        assert_eq!(leftovers(&rig), 0);
        assert_eq!(ask(&gateway(&provider)).unwrap(), ANSWER);
        assert_eq!(provider.starts(), 2);
    }

    #[test]
    fn dropping_the_provider_stops_the_child_and_removes_its_files() {
        let rig = rig("");
        let provider = provider(config(&rig));
        ask(&gateway(&provider)).unwrap();
        let pid = provider.pid().unwrap();
        drop(provider);
        assert!(gone(pid));
        assert_eq!(leftovers(&rig), 0);
    }

    #[test]
    fn a_child_that_ignores_the_polite_signal_is_killed_after_the_grace_period() {
        let rig = rig("ignore_term=1");
        let mut settings = config(&rig);
        settings.stop_grace = Duration::from_millis(400);
        let provider = provider(settings);
        ask(&gateway(&provider)).unwrap();
        let pid = provider.pid().unwrap();
        let started = Instant::now();
        provider.stop();
        let elapsed = started.elapsed();
        assert!(gone(pid));
        assert!(elapsed >= Duration::from_millis(400), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(4), "{elapsed:?}");
    }

    #[test]
    fn a_child_that_dies_is_started_again_by_the_next_call() {
        let rig = rig("crash_after=2");
        let provider = provider(config(&rig));
        let gateway = gateway(&provider);
        assert_eq!(ask(&gateway).unwrap(), ANSWER);
        assert!(wait_until(|| provider.pid().is_none()), "the child should have exited");
        assert_eq!(ask(&gateway).unwrap(), ANSWER);
        assert_eq!(provider.starts(), 2);
        assert!(provider.pid().is_some());
    }

    #[test]
    fn repeated_failures_open_a_cooldown_and_a_new_attempt_follows_it() {
        let rig = rig("exit_immediately=1");
        let mut settings = config(&rig);
        settings.max_failures = 2;
        settings.cooldown = Duration::from_millis(600);
        let provider = provider(settings);
        let gateway = gateway(&provider);
        for _ in 0..2 {
            let error = ask(&gateway).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Unavailable, "{error}");
            assert!(error.message().contains("cannot load the model"), "{error}");
        }
        assert_eq!(provider.starts(), 2);
        let blocked = ask(&gateway).unwrap_err();
        assert_eq!(blocked.kind(), ErrorKind::Unavailable);
        assert!(blocked.message().contains("not started again"), "{blocked}");
        assert_eq!(provider.starts(), 2, "no process while the cooldown lasts");
        std::thread::sleep(Duration::from_millis(700));
        let _ = ask(&gateway);
        assert_eq!(provider.starts(), 3);
        assert_eq!(leftovers(&rig), 0);
    }

    #[test]
    fn a_child_that_never_becomes_ready_is_stopped_at_the_startup_timeout() {
        let rig = rig("slow_start_ms=8000");
        let mut settings = config(&rig);
        settings.startup_timeout = Duration::from_secs(1);
        let provider = provider(settings);
        let started = Instant::now();
        let error = ask(&gateway(&provider)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
        assert!(started.elapsed() < Duration::from_secs(6), "{:?}", started.elapsed());
        assert_eq!(provider.pid(), None);
        assert_eq!(leftovers(&rig), 0);
    }

    #[test]
    fn cancelling_a_call_stops_the_wait_and_the_child() {
        let rig = rig("slow_start_ms=8000");
        let provider = provider(config(&rig));
        let gateway = gateway(&provider);
        let cancel = Cancel::new();
        let trigger = cancel.clone();
        let helper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            trigger.cancel();
        });
        let started = Instant::now();
        let error = gateway.complete("r", &suite::ask(), &cancel).unwrap_err();
        helper.join().unwrap();
        assert_eq!(error.kind(), ErrorKind::Cancelled, "{error}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(provider.pid(), None);
        assert_eq!(leftovers(&rig), 0);
    }

    #[test]
    fn what_the_child_prints_never_leaks_the_key_and_stays_bounded() {
        let leaking = rig("leak_key=1");
        let error = ask(&gateway(&provider(config(&leaking)))).unwrap_err();
        assert!(error.message().contains("the api key is"), "{error}");
        assert!(error.message().contains("[redacted]"), "{error}");
        assert!(!contains_hex_run(&error.to_string(), 32), "{error}");
        let noisy = rig("noise=1");
        let error = ask(&gateway(&provider(config(&noisy)))).unwrap_err();
        assert!(error.message().contains("END-OF-NOISE"), "{error}");
        assert!(error.message().len() < 700, "{}", error.message().len());
    }

    #[test]
    fn a_model_that_is_not_the_pinned_one_never_starts_a_process() {
        let rig = rig("");
        let mut settings = config(&rig);
        settings.model_sha256 = "0".repeat(64);
        let provider = provider(settings);
        let error = ask(&gateway(&provider)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured, "{error}");
        assert!(error.message().contains("pinned SHA-256"), "{error}");
        assert_eq!(provider.starts(), 0);
        assert_eq!(leftovers(&rig), 0);
    }

    #[test]
    fn a_file_that_is_not_gguf_or_is_a_link_is_refused() {
        let rig = rig("");
        let bad = rig.directory.path().join("bad.gguf");
        let bytes = b"not a model".to_vec();
        std::fs::write(&bad, &bytes).unwrap();
        let mut settings = config(&rig);
        settings.model_file = bad;
        settings.model_sha256 = digest_of(&bytes[..]).unwrap();
        let error = ask(&gateway(&provider(settings))).unwrap_err();
        assert!(error.message().contains("magic"), "{error}");
        let link = rig.directory.path().join("link.gguf");
        std::os::unix::fs::symlink(&rig.model, &link).unwrap();
        let mut settings = config(&rig);
        settings.model_file = link;
        let error = ask(&gateway(&provider(settings))).unwrap_err();
        assert!(error.message().contains("symbolic link"), "{error}");
        let old = rig.directory.path().join("v1.gguf");
        std::fs::write(&old, model_bytes(1, "")).unwrap();
        let mut settings = config(&rig);
        settings.model_sha256 = digest_of(&model_bytes(1, "")[..]).unwrap();
        settings.model_file = old;
        let error = ask(&gateway(&provider(settings))).unwrap_err();
        assert!(error.message().contains("version 1"), "{error}");
    }

    #[test]
    fn a_changed_model_is_checked_again_before_the_next_start() {
        let rig = rig("");
        let provider = provider(config(&rig));
        let gateway = gateway(&provider);
        assert_eq!(ask(&gateway).unwrap(), ANSWER);
        provider.stop();
        let mut longer = std::fs::read(&rig.model).unwrap();
        longer.extend_from_slice(b"\nextra=1");
        std::fs::write(&rig.model, longer).unwrap();
        let error = ask(&gateway).unwrap_err();
        assert!(error.message().contains("pinned SHA-256"), "{error}");
        assert_eq!(provider.starts(), 1);
    }

    #[test]
    fn a_port_that_another_process_took_is_replaced_by_a_new_start() {
        let marker = tempfile::tempdir().expect("a temporary directory");
        let rig = rig(&format!("bind_fail_once={}", marker.path().join("seen").display()));
        let provider = provider(config(&rig));
        assert_eq!(ask(&gateway(&provider)).unwrap(), ANSWER);
        assert!(marker.path().join("seen").exists(), "the first start must have failed to bind");
        assert_eq!(provider.starts(), 1);
        assert!(provider.pid().is_some());
    }

    #[test]
    fn a_binary_that_others_can_write_or_that_is_missing_is_refused() {
        let rig = rig("");
        std::fs::set_permissions(&rig.binary, std::fs::Permissions::from_mode(0o770)).unwrap();
        let provider = provider(config(&rig));
        let error = ask(&gateway(&provider)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured, "{error}");
        assert_eq!(provider.starts(), 0);
        let mut settings = config(&rig);
        settings.binary = rig.directory.path().join("absent");
        let error = ask(&gateway(&self::provider(settings))).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Misconfigured, "{error}");
    }

    #[test]
    fn streaming_and_the_probe_go_through_the_same_child() {
        let rig = rig("");
        let provider = provider(config(&rig));
        let gateway = gateway(&provider);
        let mut deltas = Vec::new();
        let done = gateway
            .stream("r", &suite::ask(), &Cancel::new(), &mut |event| {
                if let StreamEvent::Text(text) = event {
                    deltas.push(text.clone());
                }
                ControlFlow::Continue(())
            })
            .unwrap();
        assert!(deltas.len() >= 2, "{deltas:?}");
        assert_eq!(deltas.concat(), ANSWER);
        assert_eq!(done.response.finish, FinishReason::Stop);
        assert_eq!(done.response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        let probe = gateway.probe("p", &Cancel::new()).unwrap();
        assert_eq!(probe.health.unwrap().model_available, Some(true));
        assert_eq!(provider.starts(), 1);
    }

    #[test]
    fn concurrent_first_calls_start_exactly_one_child() {
        let rig = rig("");
        let provider = provider(config(&rig));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let provider = Arc::clone(&provider);
                std::thread::spawn(move || {
                    let options = CallOptions::new(Duration::from_secs(5), 1 << 20);
                    provider.health("local", &options).map(|health| health.model_available)
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap().unwrap(), Some(true));
        }
        assert_eq!(provider.starts(), 1);
    }
}
