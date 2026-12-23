use std::path::Path;

use crate::settings::Settings;

pub(crate) const NETWORK_NONE: &str = "none";

pub fn podman_argv(
    image: &str,
    workspace: &Path,
    settings: &Settings,
    argv: &[String],
) -> Vec<String> {
    let limits = &settings.limits;
    let mut line: Vec<String> = [
        "run",
        "--rm",
        "--network",
        NETWORK_NONE,
        "--read-only",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--pull",
        "never",
        "--user",
        "65534:65534",
        "--hostname",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    line.push(settings.hostname.clone());
    line.extend(["--pids-limit".to_owned(), limits.max_processes.to_string()]);
    line.extend(["--memory".to_owned(), limits.memory_bytes.to_string()]);
    line.extend(["--ulimit".to_owned(), format!("nofile={}", limits.max_open_files)]);
    line.extend(["--ulimit".to_owned(), format!("cpu={}", limits.cpu_time_secs)]);
    line.extend(["--tmpfs".to_owned(), format!("/tmp:rw,nosuid,size={}", limits.tmp_bytes)]);
    line.extend(["--volume".to_owned(), format!("{}:/work:rw", workspace.display())]);
    line.extend(["--workdir".to_owned(), "/work".to_owned()]);
    for (name, value) in &settings.env {
        line.extend(["--env".to_owned(), format!("{name}={value}")]);
    }
    line.push("--".to_owned());
    line.push(image.to_owned());
    line.extend(argv.iter().cloned());
    line
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::podman_argv;
    use crate::settings::Settings;

    #[test]
    fn the_command_line_denies_network_privileges_and_writes_outside_the_workspace() {
        let argv = podman_argv(
            "example.com/test:1",
            Path::new("/srv/work"),
            &Settings::default(),
            &["cargo".to_owned(), "test".to_owned()],
        );
        let joined = argv.join(" ");
        for expected in [
            "--network none",
            "--read-only",
            "--cap-drop ALL",
            "no-new-privileges",
            "--pull never",
            "--pids-limit 128",
            "/srv/work:/work:rw",
        ] {
            assert!(joined.contains(expected), "{expected} in {joined}");
        }
        let separator = argv.iter().position(|part| part == "--").unwrap();
        assert_eq!(&argv[separator + 1..], ["example.com/test:1", "cargo", "test"]);
        assert!(!joined.contains("--privileged"));
    }
}
