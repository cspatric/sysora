use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CollectError {
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("unexpected content in {}: {reason}", .path.display())]
    Parse { path: PathBuf, reason: String },
    #[error("{0}")]
    Unsupported(String),
}

impl CollectError {
    pub fn is_unavailable(&self) -> bool {
        match self {
            Self::Read { source, .. } => is_absent_kind(source.kind()),
            Self::Unsupported(_) => true,
            Self::Parse { .. } => false,
        }
    }

    pub(crate) fn read(path: &Path, source: io::Error) -> Self {
        Self::Read { path: path.to_owned(), source }
    }

    pub(crate) fn parse(path: &Path, reason: impl Into<String>) -> Self {
        Self::Parse { path: path.to_owned(), reason: reason.into() }
    }
}

pub(crate) fn is_absent_kind(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
    )
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::Path;

    use super::CollectError;

    fn read_error(kind: io::ErrorKind) -> CollectError {
        CollectError::read(Path::new("/proc/x"), io::Error::from(kind))
    }

    #[test]
    fn missing_and_forbidden_files_are_unavailable() {
        assert!(read_error(io::ErrorKind::NotFound).is_unavailable());
        assert!(read_error(io::ErrorKind::PermissionDenied).is_unavailable());
        assert!(read_error(io::ErrorKind::Unsupported).is_unavailable());
    }

    #[test]
    fn other_failures_are_not_unavailable() {
        assert!(!read_error(io::ErrorKind::InvalidData).is_unavailable());
        assert!(!CollectError::parse(Path::new("/proc/x"), "bad").is_unavailable());
    }

    #[test]
    fn unsupported_is_unavailable() {
        assert!(CollectError::Unsupported("cgroup v1".to_owned()).is_unavailable());
    }

    #[test]
    fn messages_name_the_file_and_the_reason() {
        let parse = CollectError::parse(Path::new("/proc/meminfo"), "missing MemTotal");
        assert_eq!(parse.to_string(), "unexpected content in /proc/meminfo: missing MemTotal");
        assert!(
            read_error(io::ErrorKind::NotFound).to_string().starts_with("cannot read /proc/x: ")
        );
    }
}
