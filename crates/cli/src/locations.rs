use std::path::PathBuf;

use rustix::process::geteuid;

use crate::context::DEFAULT_CONFIG_PATH;

const SYSTEM_STATE_DIR: &str = "/var/lib/sysora";
const SYSTEM_STATUS_PATH: &str = "/run/sysora/status.json";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Locations {
    root: bool,
    home: Option<PathBuf>,
    config_home: Option<PathBuf>,
    state_home: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
}

impl Locations {
    pub fn from_process() -> Self {
        Self::from_lookup(|name| std::env::var_os(name).map(PathBuf::from), geteuid().is_root())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<PathBuf>, root: bool) -> Self {
        let absolute = |name: &str| lookup(name).filter(|path| path.is_absolute());
        Self {
            root,
            home: absolute("HOME"),
            config_home: absolute("XDG_CONFIG_HOME"),
            state_home: absolute("XDG_STATE_HOME"),
            runtime_dir: absolute("XDG_RUNTIME_DIR"),
        }
    }

    pub fn is_root(&self) -> bool {
        self.root
    }

    pub fn system_config() -> PathBuf {
        PathBuf::from(DEFAULT_CONFIG_PATH)
    }

    pub fn user_config(&self) -> Option<PathBuf> {
        if self.root {
            return None;
        }
        let base = self
            .config_home
            .clone()
            .or_else(|| self.home.as_ref().map(|home| home.join(".config")))?;
        Some(base.join("sysora").join("sysora.toml"))
    }

    pub fn user_units(&self) -> Option<PathBuf> {
        let base = self
            .config_home
            .clone()
            .or_else(|| self.home.as_ref().map(|home| home.join(".config")))?;
        Some(base.join("systemd").join("user"))
    }

    pub fn config_candidates(&self) -> Vec<PathBuf> {
        self.user_config().into_iter().chain([Self::system_config()]).collect()
    }

    pub fn config_target(&self) -> PathBuf {
        self.user_config().unwrap_or_else(Self::system_config)
    }

    pub fn state_dir(&self) -> PathBuf {
        if self.root {
            return PathBuf::from(SYSTEM_STATE_DIR);
        }
        self.state_home
            .clone()
            .or_else(|| self.home.as_ref().map(|home| home.join(".local").join("state")))
            .map_or_else(|| PathBuf::from(SYSTEM_STATE_DIR), |base| base.join("sysora"))
    }

    pub fn status_file(&self) -> PathBuf {
        if self.root {
            return PathBuf::from(SYSTEM_STATUS_PATH);
        }
        match &self.runtime_dir {
            Some(directory) => directory.join("sysora").join("status.json"),
            None => self.state_dir().join("status.json"),
        }
    }

    pub fn records_file(&self) -> PathBuf {
        self.state_dir().join("records.jsonl")
    }

    pub fn trace_file(&self) -> PathBuf {
        self.state_dir().join("trace.jsonl")
    }

    pub fn agent_log(&self) -> PathBuf {
        self.state_dir().join("agent.log")
    }

    pub fn expand(&self, text: &str) -> PathBuf {
        match (text.strip_prefix("~/"), &self.home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::Locations;

    fn locations(root: bool, variables: &[(&str, &str)]) -> Locations {
        let table: HashMap<String, PathBuf> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), PathBuf::from(value)))
            .collect();
        Locations::from_lookup(|name| table.get(name).cloned(), root)
    }

    #[test]
    fn user_units_live_under_the_config_home_of_the_user() {
        let home = locations(false, &[("HOME", "/home/ana")]);
        assert_eq!(home.user_units(), Some(PathBuf::from("/home/ana/.config/systemd/user")));
        let xdg = locations(false, &[("HOME", "/home/ana"), ("XDG_CONFIG_HOME", "/srv/ana/cfg")]);
        assert_eq!(xdg.user_units(), Some(PathBuf::from("/srv/ana/cfg/systemd/user")));
        assert_eq!(locations(false, &[]).user_units(), None);
    }

    #[test]
    fn a_regular_user_keeps_everything_under_the_home_directory() {
        let user = locations(false, &[("HOME", "/home/ana")]);
        assert_eq!(user.user_config(), Some(PathBuf::from("/home/ana/.config/sysora/sysora.toml")));
        assert_eq!(user.state_dir(), PathBuf::from("/home/ana/.local/state/sysora"));
        assert_eq!(user.status_file(), PathBuf::from("/home/ana/.local/state/sysora/status.json"));
        assert_eq!(
            user.records_file(),
            PathBuf::from("/home/ana/.local/state/sysora/records.jsonl")
        );
        assert_eq!(user.trace_file(), PathBuf::from("/home/ana/.local/state/sysora/trace.jsonl"));
        assert_eq!(user.agent_log(), PathBuf::from("/home/ana/.local/state/sysora/agent.log"));
    }

    #[test]
    fn the_xdg_directories_win_when_they_are_absolute() {
        let user = locations(
            false,
            &[
                ("HOME", "/home/ana"),
                ("XDG_CONFIG_HOME", "/cfg"),
                ("XDG_STATE_HOME", "/state"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ],
        );
        assert_eq!(user.user_config(), Some(PathBuf::from("/cfg/sysora/sysora.toml")));
        assert_eq!(user.state_dir(), PathBuf::from("/state/sysora"));
        assert_eq!(user.status_file(), PathBuf::from("/run/user/1000/sysora/status.json"));
    }

    #[test]
    fn relative_xdg_values_are_ignored() {
        let user = locations(
            false,
            &[("HOME", "/home/ana"), ("XDG_CONFIG_HOME", "cfg"), ("XDG_RUNTIME_DIR", "run")],
        );
        assert_eq!(user.user_config(), Some(PathBuf::from("/home/ana/.config/sysora/sysora.toml")));
        assert_eq!(user.status_file(), PathBuf::from("/home/ana/.local/state/sysora/status.json"));
    }

    #[test]
    fn root_uses_the_system_locations_and_never_a_user_file() {
        let root = locations(true, &[("HOME", "/root"), ("XDG_CONFIG_HOME", "/cfg")]);
        assert_eq!(root.user_config(), None);
        assert_eq!(root.config_candidates(), [Locations::system_config()]);
        assert_eq!(root.config_target(), PathBuf::from("/etc/sysora/sysora.toml"));
        assert_eq!(root.status_file(), PathBuf::from("/run/sysora/status.json"));
        assert_eq!(root.state_dir(), PathBuf::from("/var/lib/sysora"));
        assert_eq!(root.agent_log(), PathBuf::from("/var/lib/sysora/agent.log"));
    }

    #[test]
    fn the_user_file_is_searched_before_the_system_file() {
        let user = locations(false, &[("HOME", "/home/ana")]);
        assert_eq!(
            user.config_candidates(),
            [PathBuf::from("/home/ana/.config/sysora/sysora.toml"), Locations::system_config()]
        );
        assert_eq!(user.config_target(), PathBuf::from("/home/ana/.config/sysora/sysora.toml"));
    }

    #[test]
    fn without_a_home_directory_a_user_falls_back_to_the_system_locations() {
        let user = locations(false, &[]);
        assert_eq!(user.user_config(), None);
        assert_eq!(user.config_target(), Locations::system_config());
        assert_eq!(user.state_dir(), PathBuf::from("/var/lib/sysora"));
    }

    #[test]
    fn a_leading_tilde_expands_to_the_home_directory() {
        let user = locations(false, &[("HOME", "/home/ana")]);
        assert_eq!(user.expand("~/logs/a.jsonl"), PathBuf::from("/home/ana/logs/a.jsonl"));
        assert_eq!(user.expand("/var/log/a.jsonl"), PathBuf::from("/var/log/a.jsonl"));
        assert_eq!(user.expand("~other/a"), PathBuf::from("~other/a"));
        assert_eq!(locations(false, &[]).expand("~/a"), PathBuf::from("~/a"));
    }
}
