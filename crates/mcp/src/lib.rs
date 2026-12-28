#![doc = include_str!("../README.md")]

macro_rules! opaque_debug {
    ($($name:ident),+ $(,)?) => {
        $(
            impl std::fmt::Debug for $name {
                fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter.debug_struct(stringify!($name)).finish_non_exhaustive()
                }
            }
        )+
    };
}

mod client;
mod config;
mod error;
mod http;
mod launcher;
mod limits;
mod pins;
mod registry;
mod rpc;
mod secret;
mod server;
mod transport;
mod untrusted;

pub use client::{
    ManagedServer, McpClient, RemoteResource, RemoteTool, ServerInfo, ToolView, connect,
};
pub use config::{
    McpConfig, SandboxMode, ServeSettings, ServerEntry, TokenEntry, TransportConfig,
    is_loopback_host, parse_config, split_http_url,
};
pub use error::McpError;
pub use launcher::{DefaultLauncher, ServerLauncher, StdioSpec};
pub use limits::McpLimits;
pub use pins::{ItemKind, Pin, PinStatus, PinStore, fingerprint, hex, sha256_hex};
pub use registry::{ExternalTool, ExternalToolInvoker, ToolRegistry, register_approved};
pub use rpc::PROTOCOL_VERSION;
pub use secret::{CredentialRef, Secret};
pub use server::{
    Access, AuditEntry, AuditOutcome, AuditSink, Auth, Caller, CaseFile, CodeLog, CodeSearch,
    HttpServer, IncidentSource, IncidentsList, JsonLinesAudit, MemoryAudit, ProbeBudget, ProbeInfo,
    ProbeRunner, ProbesList, ProbesRun, RateLimiter, ReadOnlyTool, ServerBuilder, ServerCore,
    ToolError, bearer_token, constant_time_eq, generate_token, hash_token, serve_stdio,
};
pub use transport::{ChildIo, HttpTransport, StdioTransport, Transport};
pub use untrusted::UntrustedContent;
