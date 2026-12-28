use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use sysora_host::HostPaths;
use tempfile::TempDir;

#[derive(Debug)]
pub struct FakeHost {
    dir: TempDir,
    files: HashMap<PathBuf, String>,
    links: HashMap<PathBuf, String>,
}

impl FakeHost {
    pub fn new() -> io::Result<Self> {
        Ok(Self { dir: TempDir::new()?, files: HashMap::new(), links: HashMap::new() })
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn paths(&self) -> HostPaths {
        HostPaths::under(self.dir.path())
    }

    pub fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub fn write(
        &mut self,
        relative: impl AsRef<Path>,
        content: impl AsRef<str>,
    ) -> io::Result<()> {
        let relative = relative.as_ref();
        let content = content.as_ref();
        if self.files.get(relative).is_some_and(|known| known == content) {
            return Ok(());
        }
        let target = self.dir.path().join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        remove_any(&target)?;
        fs::write(&target, content)?;
        self.links.remove(relative);
        self.files.insert(relative.to_path_buf(), content.to_owned());
        Ok(())
    }

    pub fn link(&mut self, relative: impl AsRef<Path>, destination: &str) -> io::Result<()> {
        let relative = relative.as_ref();
        if self.links.get(relative).is_some_and(|known| known == destination) {
            return Ok(());
        }
        let target = self.dir.path().join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        remove_any(&target)?;
        symlink(destination, &target)?;
        self.files.remove(relative);
        self.links.insert(relative.to_path_buf(), destination.to_owned());
        Ok(())
    }

    pub fn create_dir(&mut self, relative: impl AsRef<Path>) -> io::Result<()> {
        fs::create_dir_all(self.dir.path().join(relative))
    }

    pub fn remove(&mut self, relative: impl AsRef<Path>) -> io::Result<()> {
        let relative = relative.as_ref();
        let target = self.dir.path().join(relative);
        if target.symlink_metadata().is_ok() {
            self.set_mode_tree(relative, 0o755)?;
        }
        remove_any(&target)?;
        self.files.retain(|path, _| !path.starts_with(relative));
        self.links.retain(|path, _| !path.starts_with(relative));
        Ok(())
    }

    pub fn exists(&self, relative: impl AsRef<Path>) -> bool {
        self.dir.path().join(relative).symlink_metadata().is_ok()
    }

    pub fn read(&self, relative: impl AsRef<Path>) -> io::Result<String> {
        fs::read_to_string(self.dir.path().join(relative))
    }

    pub fn set_mode(&self, relative: impl AsRef<Path>, mode: u32) -> io::Result<()> {
        fs::set_permissions(self.dir.path().join(relative), fs::Permissions::from_mode(mode))
    }

    pub fn deny(&self, relative: impl AsRef<Path>) -> io::Result<()> {
        self.set_mode(relative, 0o000)
    }

    pub fn allow(&self, relative: impl AsRef<Path>) -> io::Result<()> {
        let path = self.dir.path().join(relative);
        let mode = if path.is_dir() { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }

    pub fn denial_is_effective(&self) -> bool {
        let probe = self.dir.path().join(".denial-probe");
        let effective = fs::write(&probe, "x")
            .and_then(|()| fs::set_permissions(&probe, fs::Permissions::from_mode(0o000)))
            .is_ok()
            && fs::read(&probe).is_err();
        let _ = fs::set_permissions(&probe, fs::Permissions::from_mode(0o644));
        let _ = fs::remove_file(&probe);
        effective
    }

    fn set_mode_tree(&self, relative: &Path, mode: u32) -> io::Result<()> {
        let target = self.dir.path().join(relative);
        let metadata = target.symlink_metadata()?;
        if metadata.is_dir() {
            fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
            for entry in fs::read_dir(&target)? {
                self.set_mode_tree(&relative.join(entry?.file_name()), mode)?;
            }
        }
        Ok(())
    }
}

fn remove_any(target: &Path) -> io::Result<()> {
    match target.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(target),
        Ok(_) => fs::remove_file(target),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::FakeHost;

    #[test]
    fn written_files_are_readable_through_host_paths() {
        let mut host = FakeHost::new().unwrap();
        host.write("proc/meminfo", "MemTotal: 1 kB\n").unwrap();
        let paths = host.paths();
        assert_eq!(
            std::fs::read_to_string(paths.proc_path("meminfo")).unwrap(),
            "MemTotal: 1 kB\n"
        );
    }

    #[test]
    fn rewriting_the_same_content_does_not_touch_the_file() {
        let mut host = FakeHost::new().unwrap();
        host.write("a/b", "one").unwrap();
        let first = std::fs::metadata(host.path("a/b")).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
        host.write("a/b", "one").unwrap();
        let second = std::fs::metadata(host.path("a/b")).unwrap().modified().unwrap();
        assert_eq!(first, second);
        host.write("a/b", "two").unwrap();
        assert_eq!(host.read("a/b").unwrap(), "two");
    }

    #[test]
    fn links_can_dangle_and_be_replaced() {
        let mut host = FakeHost::new().unwrap();
        host.link("proc/1/fd/3", "socket:[123]").unwrap();
        let target = std::fs::read_link(host.path("proc/1/fd/3")).unwrap();
        assert_eq!(target.to_str(), Some("socket:[123]"));
        host.link("proc/1/fd/3", "/var/log/x").unwrap();
        let target = std::fs::read_link(host.path("proc/1/fd/3")).unwrap();
        assert_eq!(target.to_str(), Some("/var/log/x"));
    }

    #[test]
    fn a_file_can_replace_a_link_and_the_reverse() {
        let mut host = FakeHost::new().unwrap();
        host.link("x", "target").unwrap();
        host.write("x", "plain").unwrap();
        assert_eq!(host.read("x").unwrap(), "plain");
        host.link("x", "target").unwrap();
        assert!(std::fs::symlink_metadata(host.path("x")).unwrap().file_type().is_symlink());
    }

    #[test]
    fn removing_a_tree_forgets_its_cached_content() {
        let mut host = FakeHost::new().unwrap();
        host.write("proc/5/stat", "x").unwrap();
        host.remove("proc/5").unwrap();
        assert!(!host.exists("proc/5"));
        host.write("proc/5/stat", "x").unwrap();
        assert!(host.exists("proc/5/stat"));
    }

    #[test]
    fn denied_paths_cannot_be_read_when_the_user_is_not_privileged() {
        let mut host = FakeHost::new().unwrap();
        host.write("proc/9/io", "rchar: 1\n").unwrap();
        host.deny("proc/9/io").unwrap();
        if host.denial_is_effective() {
            assert!(std::fs::read(host.path("proc/9/io")).is_err());
        }
        host.allow("proc/9/io").unwrap();
        assert!(std::fs::read(host.path("proc/9/io")).is_ok());
    }

    #[test]
    fn removing_a_denied_tree_still_works() {
        let mut host = FakeHost::new().unwrap();
        host.write("proc/9/fd/0", "x").unwrap();
        host.deny("proc/9/fd").unwrap();
        host.remove("proc/9").unwrap();
        assert!(!host.exists("proc/9"));
    }
}
