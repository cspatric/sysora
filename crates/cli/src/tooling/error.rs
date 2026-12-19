use std::error::Error;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolingError {
    #[error("{what}")]
    Failed {
        what: &'static str,
        #[source]
        source: Box<dyn Error + Send + Sync>,
    },
    #[error("{0}")]
    Usage(String),
}

impl ToolingError {
    #[cfg(any(feature = "code", feature = "sandbox", feature = "mcp"))]
    pub(crate) fn failed(what: &'static str, source: impl Error + Send + Sync + 'static) -> Self {
        Self::Failed { what, source: Box::new(source) }
    }
}
