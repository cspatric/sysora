use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::protocol::HelperRequest;

const SYSTEM_DIRECTORIES: &[&str] =
    &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32"];
const HOST_ETC_FILES: &[&str] = &["/etc/ld.so.cache", "/etc/ld.so.conf", "/etc/alternatives"];

pub(crate) fn find() -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|directory| directory.join("bwrap"))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn version(program: &Path) -> Result<String, String> {
    let output = Command::new(program)
        .arg("--version")
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() && !text.is_empty() {
        Ok(text)
    } else {
        Err("no version output".to_owned())
    }
}

pub(crate) fn argv(request: &HelperRequest) -> Vec<String> {
    let mut args: Vec<String> = [
        "--unshare-user",
        "--unshare-pid",
        "--unshare-net",
        "--unshare-ipc",
        "--unshare-uts",
        "--unshare-cgroup-try",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--hostname",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(request.settings.hostname.clone());
    for directory in SYSTEM_DIRECTORIES {
        match std::fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                if let Ok(target) = std::fs::read_link(directory) {
                    args.extend(["--symlink".to_owned(), target.to_string_lossy().into_owned()]);
                    args.push((*directory).to_owned());
                }
            }
            Ok(_) => {
                args.extend([
                    "--ro-bind".to_owned(),
                    (*directory).to_owned(),
                    (*directory).to_owned(),
                ]);
            }
            Err(_) => {}
        }
    }
    for file in HOST_ETC_FILES {
        args.extend(["--ro-bind-try".to_owned(), (*file).to_owned(), (*file).to_owned()]);
    }
    for path in &request.settings.extra_read_only {
        let text = path.to_string_lossy().into_owned();
        args.extend(["--ro-bind".to_owned(), text.clone(), text]);
    }
    args.extend(["--proc", "/proc", "--dev", "/dev", "--size"].map(str::to_owned));
    args.extend([
        request.settings.limits.tmp_bytes.to_string(),
        "--tmpfs".to_owned(),
        "/tmp".to_owned(),
    ]);
    args.extend([
        "--bind".to_owned(),
        request.workspace.to_string_lossy().into_owned(),
        "/work".to_owned(),
    ]);
    args.extend(["--remount-ro", "/", "--chdir", "/work"].map(str::to_owned));
    for (name, value) in &request.settings.env {
        args.extend(["--setenv".to_owned(), name.clone(), value.clone()]);
    }
    args.extend(["--seccomp", "0", "--"].map(str::to_owned));
    args.extend(request.argv.iter().cloned());
    args
}

#[cfg(test)]
mod tests {
    use super::argv;
    use crate::protocol::{HelperRequest, Mode};
    use crate::settings::Settings;

    #[test]
    fn the_argument_vector_comes_from_typed_settings_only() {
        let mut settings = Settings::default();
        settings.extra_read_only.push("/opt/toolchain".into());
        settings.env.insert("MARKER".to_owned(), "a b; rm -rf /".to_owned());
        let request = HelperRequest {
            mode: Mode::Bubblewrap,
            argv: vec!["/bin/sh".to_owned(), "-c".to_owned(), "echo $1; $(evil)".to_owned()],
            workspace: "/srv/work".into(),
            new_root: None,
            private_tmp: None,
            settings,
            process_baseline: 0,
            wait_for_go: false,
            bwrap: None,
            interactive: false,
        };
        let args = argv(&request);
        for flag in [
            "--unshare-net",
            "--unshare-pid",
            "--unshare-user",
            "--die-with-parent",
            "--clearenv",
            "--new-session",
        ] {
            assert!(args.iter().any(|arg| arg == flag), "{flag}");
        }
        let position = args.iter().position(|arg| arg == "--cap-drop").unwrap();
        assert_eq!(args[position + 1], "ALL");
        let separator = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(&args[separator + 1..], request.argv.as_slice());
        let setenv = args.iter().position(|arg| arg == "MARKER").unwrap();
        assert_eq!(args[setenv - 1], "--setenv");
        assert_eq!(args[setenv + 1], "a b; rm -rf /");
        assert!(args.windows(3).any(|w| w == ["--bind", "/srv/work", "/work"]));
        assert!(args.windows(3).any(|w| w == ["--ro-bind", "/opt/toolchain", "/opt/toolchain"]));
        assert!(!args.iter().any(|arg| arg == "--share-net" || arg == "--dev-bind"));
    }
}
