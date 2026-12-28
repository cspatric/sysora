use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostPaths {
    root: PathBuf,
    proc: PathBuf,
    sys: PathBuf,
}

impl Default for HostPaths {
    fn default() -> Self {
        Self::system()
    }
}

impl HostPaths {
    pub fn system() -> Self {
        Self::new("/", "/proc", "/sys")
    }

    pub fn under(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self::new(root, root.join("proc"), root.join("sys"))
    }

    pub fn new(
        root: impl Into<PathBuf>,
        proc: impl Into<PathBuf>,
        sys: impl Into<PathBuf>,
    ) -> Self {
        Self { root: root.into(), proc: proc.into(), sys: sys.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn proc(&self) -> &Path {
        &self.proc
    }

    pub fn sys(&self) -> &Path {
        &self.sys
    }

    pub fn proc_path(&self, relative: impl AsRef<Path>) -> PathBuf {
        join_below(&self.proc, relative.as_ref())
    }

    pub fn sys_path(&self, relative: impl AsRef<Path>) -> PathBuf {
        join_below(&self.sys, relative.as_ref())
    }

    pub fn cgroup_root(&self) -> PathBuf {
        self.sys_path("fs/cgroup")
    }

    pub fn host_path(&self, absolute: impl AsRef<Path>) -> PathBuf {
        join_below(&self.root, absolute.as_ref())
    }
}

fn join_below(base: &Path, path: &Path) -> PathBuf {
    base.join(path.strip_prefix("/").unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::HostPaths;

    #[test]
    fn the_system_paths_are_the_real_ones() {
        let paths = HostPaths::system();
        assert_eq!(paths.root(), Path::new("/"));
        assert_eq!(paths.proc(), Path::new("/proc"));
        assert_eq!(paths.sys(), Path::new("/sys"));
        assert_eq!(HostPaths::default(), paths);
    }

    #[test]
    fn under_places_proc_and_sys_below_the_root() {
        let paths = HostPaths::under("/host");
        assert_eq!(paths.proc(), Path::new("/host/proc"));
        assert_eq!(paths.sys(), Path::new("/host/sys"));
        assert_eq!(paths.cgroup_root(), Path::new("/host/sys/fs/cgroup"));
    }

    #[test]
    fn absolute_arguments_stay_below_their_base() {
        let paths = HostPaths::under("/host");
        assert_eq!(paths.host_path("/var/lib/data"), Path::new("/host/var/lib/data"));
        assert_eq!(paths.host_path("var/lib"), Path::new("/host/var/lib"));
        assert_eq!(paths.proc_path("/meminfo"), Path::new("/host/proc/meminfo"));
        assert_eq!(paths.sys_path("class/net"), Path::new("/host/sys/class/net"));
    }

    #[test]
    fn the_root_path_maps_to_the_root_directory() {
        assert_eq!(HostPaths::under("/host").host_path("/"), Path::new("/host"));
        assert_eq!(HostPaths::system().host_path("/data"), Path::new("/data"));
    }

    #[test]
    fn missing_keys_fall_back_to_the_real_paths() {
        let paths: HostPaths = toml::from_str(r#"proc = "/host/proc""#).unwrap();
        assert_eq!(paths.proc(), Path::new("/host/proc"));
        assert_eq!(paths.sys(), Path::new("/sys"));
        assert_eq!(paths.root(), Path::new("/"));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let result: Result<HostPaths, _> = toml::from_str(r#"procfs = "/host/proc""#);
        assert!(result.is_err());
    }
}
