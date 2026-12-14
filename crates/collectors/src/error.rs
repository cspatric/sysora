use std::io;
use std::path::{Path, PathBuf};

use sysora_telemetry::{CapabilityState, ReasonCode};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CollectError {
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("unexpected content in {}: {reason}", .path.display())]
    Parse { path: PathBuf, reason: String },
    #[error("{} is larger than {limit} bytes", .path.display())]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("{0}")]
    Unsupported(String),
}

impl CollectError {
    pub fn capability(&self) -> (CapabilityState, ReasonCode) {
        match self {
            Self::Read { source, .. } => match source.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::Unsupported => {
                    (CapabilityState::Unsupported, ReasonCode::NotPresent)
                }
                io::ErrorKind::PermissionDenied => {
                    (CapabilityState::Denied, ReasonCode::PermissionDenied)
                }
                io::ErrorKind::TimedOut => (CapabilityState::Stuck, ReasonCode::DeadlineExceeded),
                _ => (CapabilityState::Degraded, ReasonCode::Faulted),
            },
            Self::Parse { .. } => (CapabilityState::Degraded, ReasonCode::Malformed),
            Self::TooLarge { .. } => (CapabilityState::Degraded, ReasonCode::Limited),
            Self::Unsupported(_) => (CapabilityState::Unsupported, ReasonCode::NotPresent),
        }
    }

    pub fn is_unavailable(&self) -> bool {
        matches!(self.capability().0, CapabilityState::Unsupported | CapabilityState::Denied)
    }

    pub(crate) fn read(path: &Path, source: io::Error) -> Self {
        Self::Read { path: path.to_owned(), source }
    }

    pub(crate) fn parse(path: &Path, reason: impl Into<String>) -> Self {
        Self::Parse { path: path.to_owned(), reason: reason.into() }
    }

    pub(crate) fn too_large(path: &Path, limit: u64) -> Self {
        Self::TooLarge { path: path.to_owned(), limit }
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

    use sysora_telemetry::{CapabilityState, ReasonCode};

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
    fn failures_map_to_the_capability_state_that_explains_them() {
        let state = |error: CollectError| error.capability();
        assert_eq!(
            state(read_error(io::ErrorKind::NotFound)),
            (CapabilityState::Unsupported, ReasonCode::NotPresent)
        );
        assert_eq!(
            state(read_error(io::ErrorKind::Unsupported)),
            (CapabilityState::Unsupported, ReasonCode::NotPresent)
        );
        assert_eq!(
            state(read_error(io::ErrorKind::PermissionDenied)),
            (CapabilityState::Denied, ReasonCode::PermissionDenied)
        );
        assert_eq!(
            state(read_error(io::ErrorKind::TimedOut)),
            (CapabilityState::Stuck, ReasonCode::DeadlineExceeded)
        );
        assert_eq!(
            state(read_error(io::ErrorKind::InvalidData)),
            (CapabilityState::Degraded, ReasonCode::Faulted)
        );
        assert_eq!(
            state(CollectError::parse(Path::new("/proc/x"), "bad")),
            (CapabilityState::Degraded, ReasonCode::Malformed)
        );
        assert_eq!(
            state(CollectError::Unsupported("cgroup v1".to_owned())),
            (CapabilityState::Unsupported, ReasonCode::NotPresent)
        );
        assert_eq!(
            state(CollectError::too_large(Path::new("/proc/x"), 10)),
            (CapabilityState::Degraded, ReasonCode::Limited)
        );
    }

    #[test]
    fn an_oversized_file_is_degraded_and_not_unavailable() {
        assert!(!CollectError::too_large(Path::new("/proc/x"), 10).is_unavailable());
    }

    #[test]
    fn a_timeout_is_stuck_and_not_unavailable() {
        assert!(!read_error(io::ErrorKind::TimedOut).is_unavailable());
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
