use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use sysora_host::HostPaths;

#[derive(Clone)]
pub struct Sources {
    paths: HostPaths,
    env: BTreeMap<String, String>,
}

impl Sources {
    pub fn new(paths: HostPaths, env: impl IntoIterator<Item = (String, String)>) -> Self {
        Self { paths, env: env.into_iter().collect() }
    }

    pub fn from_process(paths: HostPaths) -> Self {
        let env = std::env::vars_os().map(|(key, value)| {
            (key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())
        });
        Self::new(paths, env)
    }

    pub fn paths(&self) -> &HostPaths {
        &self.paths
    }

    pub fn env(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str).filter(|value| !value.is_empty())
    }

    pub(crate) fn has_env(&self, key: &str) -> bool {
        self.env(key).is_some()
    }

    pub(crate) fn read_proc(&self, relative: &str) -> Option<String> {
        read_trimmed(&self.paths.proc_path(relative))
    }

    pub(crate) fn read_sys(&self, relative: &str) -> Option<String> {
        read_trimmed(&self.paths.sys_path(relative))
    }

    pub(crate) fn read_host(&self, absolute: &str) -> Option<String> {
        read_trimmed(&self.paths.host_path(absolute))
    }

    pub(crate) fn host_exists(&self, absolute: &str) -> bool {
        self.paths.host_path(absolute).exists()
    }
}

impl fmt::Debug for Sources {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Sources")
            .field("paths", &self.paths)
            .field("variables", &self.env.len())
            .finish()
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use sysora_host::HostPaths;

    use super::Sources;
    use crate::testing::FakeHost;

    fn variables(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn env_returns_values_and_hides_empty_ones() {
        let sources = Sources::new(
            HostPaths::system(),
            variables(&[("NODE_NAME", "node-1"), ("POD_NAME", "")]),
        );
        assert_eq!(sources.env("NODE_NAME"), Some("node-1"));
        assert_eq!(sources.env("POD_NAME"), None);
        assert_eq!(sources.env("MISSING"), None);
        assert!(sources.has_env("NODE_NAME"));
        assert!(!sources.has_env("POD_NAME"));
    }

    #[test]
    fn a_later_duplicate_variable_wins() {
        let sources = Sources::new(HostPaths::system(), variables(&[("A", "1"), ("A", "2")]));
        assert_eq!(sources.env("A"), Some("2"));
    }

    #[test]
    fn reads_are_trimmed_and_skip_empty_or_missing_files() {
        let host = FakeHost::new()
            .proc("sys/kernel/hostname", "web-1\n")
            .sys("class/dmi/id/sys_vendor", "  Google  \n")
            .sys("class/dmi/id/board_asset_tag", "\n")
            .host_file("/var/data/flag", "on");
        let sources = host.sources();
        assert_eq!(sources.read_proc("sys/kernel/hostname").as_deref(), Some("web-1"));
        assert_eq!(sources.read_sys("class/dmi/id/sys_vendor").as_deref(), Some("Google"));
        assert_eq!(sources.read_sys("class/dmi/id/board_asset_tag"), None);
        assert_eq!(sources.read_sys("class/dmi/id/missing"), None);
        assert_eq!(sources.read_host("/var/data/flag").as_deref(), Some("on"));
    }

    #[test]
    fn host_exists_follows_the_host_root() {
        let host = FakeHost::new().host_file("/.dockerenv", "");
        let sources = host.sources();
        assert!(sources.host_exists("/.dockerenv"));
        assert!(!sources.host_exists("/run/.containerenv"));
    }

    #[test]
    fn non_utf8_files_are_read_lossily() {
        let host = FakeHost::new().proc_bytes("sys/kernel/hostname", b"web-\xff1\n");
        let text = host.sources().read_proc("sys/kernel/hostname");
        assert_eq!(text.as_deref(), Some("web-\u{fffd}1"));
    }

    #[test]
    fn debug_output_never_prints_variable_values() {
        let sources = Sources::new(
            HostPaths::system(),
            variables(&[("API_TOKEN", "super-secret-value"), ("NODE_NAME", "node-1")]),
        );
        let printed = format!("{sources:?}");
        assert!(!printed.contains("super-secret-value"));
        assert!(!printed.contains("API_TOKEN"));
        assert!(printed.contains("variables: 2"));
    }

    #[test]
    fn from_process_snapshots_the_real_environment() {
        let sources = Sources::from_process(HostPaths::system());
        let expected = std::env::var("CARGO_PKG_NAME").ok().filter(|value| !value.is_empty());
        assert_eq!(sources.paths(), &HostPaths::system());
        assert_eq!(sources.env("CARGO_PKG_NAME"), expected.as_deref());
    }
}
