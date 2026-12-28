#[cfg(feature = "code")]
pub(crate) mod code;
mod error;
#[cfg(feature = "mcp")]
pub(crate) mod mcp;
#[cfg(feature = "sandbox")]
pub(crate) mod sandbox;

#[cfg(feature = "code")]
pub use code::CodeCommand;
pub use error::ToolingError;
#[cfg(feature = "mcp")]
pub use mcp::McpCommand;
#[cfg(feature = "sandbox")]
pub use sandbox::{SandboxCommand, helper_dispatch};

#[cfg(any(feature = "code", feature = "sandbox", feature = "mcp"))]
pub(crate) fn print_json(
    out: &mut dyn std::io::Write,
    value: &impl serde::Serialize,
) -> Result<(), crate::CliError> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)?;
    Ok(())
}
