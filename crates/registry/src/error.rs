use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PullError {
    #[error("{0}")]
    Source(String),
    #[error(
        "{0:?} is not a pinned revision: use a commit id of 40 or 64 hexadecimal digits or a version such as 1.2.3, never a branch name or `latest`"
    )]
    Revision(String),
    #[error("a remote source needs --revision, because a pull is never made from a moving branch")]
    RevisionRequired,
    #[error("{name} was not found at the source")]
    NotFound { name: String },
    #[error("cannot fetch {name}: {message}")]
    Fetch { name: String, message: String },
    #[error("{name} is larger than the {limit} bytes allowed")]
    TooLarge { name: String, limit: u64 },
    #[error("the pack is {total} bytes and the budget is {limit} bytes, so nothing was written")]
    Budget { total: u64, limit: u64 },
    #[error("{name} ended after {got} of {expected} bytes")]
    Truncated { name: String, expected: u64, got: u64 },
    #[error("the manifest names {0:?}, which is not a plain file name")]
    FileName(String),
    #[error("the manifest is not valid: {0}")]
    Manifest(String),
    #[error(
        "the pack has no manifest.toml.sig: pass --allow-unsigned together with --manifest-sha256 <digest> to accept a manifest by its digest"
    )]
    Unsigned,
    #[error("the manifest has digest {found}, not the {expected} that was asked for")]
    ManifestDigest { expected: String, found: String },
    #[error("the signature is not acceptable: {0}")]
    Signature(String),
    #[error("the files do not match the manifest: {}", .0.join("; "))]
    Hashes(Vec<String>),
    #[error("the archive is not acceptable: {0}")]
    Archive(String),
    #[error("{0} is not in the cache and --offline was given")]
    NotCached(String),
    #[error("redirect refused: {0}")]
    Redirect(String),
    #[error("cannot {action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl PullError {
    pub(crate) fn io(action: &'static str, path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io { action, path: path.into(), source }
    }
}
