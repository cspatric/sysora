use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::ActionError;

pub const MAX_FILE_BYTES: u64 = 4096;
pub const MAX_CGROUP_BYTES: usize = 256;
pub const MAX_CGROUP_DEPTH: usize = 12;
pub const MAX_COMPONENT_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roots {
    pub cgroup: PathBuf,
    pub proc: PathBuf,
}

impl Default for Roots {
    fn default() -> Self {
        Self { cgroup: PathBuf::from("/sys/fs/cgroup"), proc: PathBuf::from("/proc") }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CgroupPath(String);

impl CgroupPath {
    pub fn parse(text: &str) -> Result<Self, ActionError> {
        let invalid = |reason: &str| ActionError::Parameters(format!("the cgroup path {reason}"));
        if text.is_empty() || text.len() > MAX_CGROUP_BYTES {
            return Err(invalid("must be 1 to 256 bytes"));
        }
        let components: Vec<&str> = text.split('/').collect();
        if components.len() > MAX_CGROUP_DEPTH {
            return Err(invalid("is nested too deeply"));
        }
        for component in components {
            let allowed = |byte: u8| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'@' | b':' | b'-')
            };
            if component.is_empty()
                || component.len() > MAX_COMPONENT_BYTES
                || component.starts_with('.')
                || !component.bytes().all(allowed)
            {
                return Err(invalid("has a component that is not a plain cgroup name"));
            }
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn directory(&self, roots: &Roots) -> Result<PathBuf, ActionError> {
        let mut path = roots.cgroup.clone();
        for component in self.0.split('/') {
            path.push(component);
            let metadata = fs::symlink_metadata(&path).map_err(|_| {
                ActionError::Unsupported(format!("the cgroup `{}` does not exist", self.0))
            })?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(ActionError::Identity(format!(
                    "`{}` is not a plain cgroup directory",
                    self.0
                )));
            }
        }
        Ok(path)
    }
}

pub fn read_file(path: &Path) -> Result<String, ActionError> {
    let file = fs::File::open(path).map_err(|error| {
        ActionError::Unsupported(format!("cannot read {}: {}", display(path), error.kind()))
    })?;
    let mut text = String::new();
    file.take(MAX_FILE_BYTES).read_to_string(&mut text).map_err(|error| {
        ActionError::Host(format!("cannot read {}: {}", display(path), error.kind()))
    })?;
    Ok(text.trim().to_owned())
}

pub fn write_file(path: &Path, value: &str) -> Result<(), ActionError> {
    use std::io::Write;
    let mut file =
        fs::OpenOptions::new().write(true).truncate(true).open(path).map_err(|error| {
            ActionError::Host(format!(
                "cannot open {} for writing: {}",
                display(path),
                error.kind()
            ))
        })?;
    file.write_all(format!("{value}\n").as_bytes()).map_err(|error| {
        ActionError::Host(format!("cannot write {}: {}", display(path), error.kind()))
    })
}

fn display(path: &Path) -> String {
    path.file_name().map_or_else(|| "a file".to_owned(), |name| name.to_string_lossy().into_owned())
}
