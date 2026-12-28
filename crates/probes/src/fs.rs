use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sysora_graph::Unavailable;
use sysora_host::HostPaths;

pub const ALLOWED_OPERATIONS: [&str; 5] =
    ["read_file", "list_directory", "read_link", "stat", "read_tail"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    ReadFile,
    ListDirectory,
    ReadLink,
    Stat,
    ReadTail,
}

impl Operation {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadFile => "read_file",
            Self::ListDirectory => "list_directory",
            Self::ReadLink => "read_link",
            Self::Stat => "stat",
            Self::ReadTail => "read_tail",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub total_inodes: u64,
    pub available_inodes: u64,
}

pub trait UsageSource: Send {
    fn usage(&self, path: &Path) -> Result<Usage, Unavailable>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RealUsage;

impl UsageSource for RealUsage {
    fn usage(&self, path: &Path) -> Result<Usage, Unavailable> {
        let stat = rustix::fs::statvfs(path).map_err(|error| classify(&io::Error::from(error)))?;
        let block = stat.f_frsize;
        Ok(Usage {
            total_bytes: stat.f_blocks.saturating_mul(block),
            available_bytes: stat.f_bavail.saturating_mul(block),
            total_inodes: stat.f_files,
            available_inodes: stat.f_favail,
        })
    }
}

pub(crate) fn classify(error: &io::Error) -> Unavailable {
    match error.kind() {
        io::ErrorKind::PermissionDenied => Unavailable::Denied,
        io::ErrorKind::NotFound => Unavailable::Absent,
        _ if error.raw_os_error() == Some(3) => Unavailable::Absent,
        _ => Unavailable::Failed,
    }
}

#[derive(Debug)]
pub(crate) struct Text {
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

#[derive(Debug)]
pub(crate) struct Names {
    pub(crate) names: Vec<String>,
    pub(crate) truncated: bool,
}

pub struct HostFs {
    paths: HostPaths,
    usage: Box<dyn UsageSource>,
    operations: RefCell<Vec<Operation>>,
}

impl std::fmt::Debug for HostFs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HostFs").field("paths", &self.paths).finish_non_exhaustive()
    }
}

impl HostFs {
    pub fn new(paths: HostPaths) -> Self {
        Self::with_usage(paths, Box::new(RealUsage))
    }

    pub fn with_usage(paths: HostPaths, usage: Box<dyn UsageSource>) -> Self {
        Self { paths, usage, operations: RefCell::new(Vec::new()) }
    }

    pub const fn paths(&self) -> &HostPaths {
        &self.paths
    }

    pub fn operations(&self) -> Vec<Operation> {
        self.operations.borrow().clone()
    }

    fn record(&self, operation: Operation) {
        let mut log = self.operations.borrow_mut();
        if log.len() < 65_536 {
            log.push(operation);
        }
    }

    pub(crate) fn proc(&self, relative: &str) -> PathBuf {
        self.paths.proc_path(relative)
    }

    pub(crate) fn read_file(&self, path: &Path, max: usize) -> Result<Text, Unavailable> {
        self.record(Operation::ReadFile);
        let file = File::open(path).map_err(|error| classify(&error))?;
        let mut bytes = Vec::new();
        let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
        file.take(limit).read_to_end(&mut bytes).map_err(|error| classify(&error))?;
        let truncated = bytes.len() > max;
        bytes.truncate(max);
        Ok(Text { text: String::from_utf8_lossy(&bytes).into_owned(), truncated })
    }

    pub(crate) fn read_tail(&self, path: &Path, max: usize) -> Result<Text, Unavailable> {
        self.record(Operation::ReadTail);
        let mut file = File::open(path).map_err(|error| classify(&error))?;
        let length = file.metadata().map_err(|error| classify(&error))?.len();
        let wanted = u64::try_from(max).unwrap_or(u64::MAX);
        let truncated = length > wanted;
        file.seek(SeekFrom::Start(length.saturating_sub(wanted)))
            .map_err(|error| classify(&error))?;
        let mut bytes = Vec::new();
        file.take(wanted).read_to_end(&mut bytes).map_err(|error| classify(&error))?;
        Ok(Text { text: String::from_utf8_lossy(&bytes).into_owned(), truncated })
    }

    pub(crate) fn list_directory(&self, path: &Path, max: usize) -> Result<Names, Unavailable> {
        self.record(Operation::ListDirectory);
        let mut names = Vec::new();
        let mut truncated = false;
        for entry in fs::read_dir(path).map_err(|error| classify(&error))? {
            let Ok(entry) = entry else { continue };
            if names.len() >= max {
                truncated = true;
                break;
            }
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(Names { names, truncated })
    }

    pub(crate) fn read_link(&self, path: &Path) -> Result<String, Unavailable> {
        self.record(Operation::ReadLink);
        let target = fs::read_link(path).map_err(|error| classify(&error))?;
        Ok(target.to_string_lossy().into_owned())
    }

    pub(crate) fn stat(&self, path: &Path) -> Result<(), Unavailable> {
        self.record(Operation::Stat);
        fs::metadata(path).map(|_| ()).map_err(|error| classify(&error))
    }

    pub(crate) fn usage(&self, path: &Path) -> Result<Usage, Unavailable> {
        self.record(Operation::Stat);
        self.usage.usage(path)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use sysora_host::HostPaths;

    use super::{ALLOWED_OPERATIONS, HostFs, Operation};

    #[test]
    fn reads_are_bounded_and_tails_keep_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().to_path_buf();
        let file = dir.join("a");
        fs::write(&file, "0123456789").unwrap();
        let host = HostFs::new(HostPaths::under(&dir));
        let head = host.read_file(&file, 4).unwrap();
        assert_eq!((head.text.as_str(), head.truncated), ("0123", true));
        let whole = host.read_file(&file, 10).unwrap();
        assert!(!whole.truncated);
        let tail = host.read_tail(&file, 3).unwrap();
        assert_eq!((tail.text.as_str(), tail.truncated), ("789", true));
    }

    #[test]
    fn listings_are_sorted_and_cut_at_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().to_path_buf();
        for name in ["c", "a", "b"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let host = HostFs::new(HostPaths::under(&dir));
        let all = host.list_directory(&dir, 10).unwrap();
        assert_eq!(all.names, ["a", "b", "c"]);
        assert!(host.list_directory(&dir, 2).unwrap().truncated);
    }

    #[test]
    fn every_operation_is_recorded_and_named_in_the_allowed_list() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().to_path_buf();
        let host = HostFs::new(HostPaths::under(&dir));
        let _ = host.read_file(&dir.join("none"), 1);
        let _ = host.list_directory(&dir, 1);
        let _ = host.read_link(&dir.join("none"));
        let _ = host.stat(&dir);
        let _ = host.read_tail(&dir.join("none"), 1);
        let names: Vec<&str> = host.operations().into_iter().map(Operation::name).collect();
        assert_eq!(names.len(), 5);
        assert!(names.iter().all(|name| ALLOWED_OPERATIONS.contains(name)));
    }

    #[test]
    fn this_crate_has_no_way_to_write() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let forbidden = [
            "fs::write",
            "fs::create",
            "fs::remove",
            "fs::rename",
            "fs::copy",
            "fs::set_permissions",
            "fs::hard_link",
            "symlink(",
            "OpenOptions",
            "File::create",
            "write_all",
            "Command",
            "set_len",
        ];
        for entry in fs::read_dir(&source).unwrap() {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            let production = text.split("#[cfg(test)]").next().unwrap();
            for word in forbidden {
                assert!(!production.contains(word), "{} contains {word}", path.display());
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            if name != "fs.rs" {
                assert!(!production.contains("std::fs"), "{name} reaches the filesystem directly");
                assert!(!production.contains("File::"), "{name} opens files directly");
            }
        }
    }
}
