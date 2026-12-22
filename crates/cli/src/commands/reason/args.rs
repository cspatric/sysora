use std::path::PathBuf;

use clap::{Args, ValueEnum, ValueHint};

use crate::args::Format;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SourceChoice {
    Lab,
    Real,
    Synthetic,
}

impl SourceChoice {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lab => "lab",
            Self::Real => "real",
            Self::Synthetic => "synthetic",
        }
    }
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct ReasonArgs {
    #[arg(
        value_name = "CASE",
        value_hint = ValueHint::FilePath,
        help = "A case file, or the id of an incident whose case file the agent wrote"
    )]
    pub case: String,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
    #[arg(
        long,
        help = "Show the redacted context and the budgets, send nothing and write nothing"
    )]
    pub dry_run: bool,
    #[arg(long, value_name = "N", help = "Most model steps (default 10)")]
    pub max_steps: Option<u32>,
    #[arg(long, value_name = "N", help = "Most tool calls (default 24)")]
    pub max_tool_calls: Option<u32>,
    #[arg(long, value_name = "N", help = "Most tokens in the session (default 60000)")]
    pub max_tokens: Option<u64>,
    #[arg(long, value_name = "SECONDS", help = "Most wall time in the session (default 180)")]
    pub wall_seconds: Option<u64>,
    #[arg(
        long,
        value_name = "N",
        help = "Tokens of the context the model starts with (default 6000)"
    )]
    pub context_tokens: Option<u32>,
    #[arg(long, value_name = "N", help = "Most probes the model may run (default 12)")]
    pub max_probes: Option<u32>,
    #[arg(long, value_name = "N", help = "Most total cost of those probes (default 40)")]
    pub max_probe_cost: Option<u32>,
    #[arg(long, help = "Let the model run probes that read data about other processes")]
    pub allow_sensitive_probes: bool,
    #[arg(long, help = "Run no probes: the model reasons over the case file only")]
    pub no_probes: bool,
    #[arg(
        long,
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help = "An operator policy file that defines the roles reasoner and verifier (default: a built-in read-only policy)"
    )]
    pub policy: Option<PathBuf>,
    #[arg(long, help = "Accept a policy file that the current user owns")]
    pub allow_user_owned_policy: bool,
    #[arg(
        long,
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "The audit directory, the default is next to the state of the agent"
    )]
    pub audit_dir: Option<PathBuf>,
    #[arg(
        long,
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "The session directory, the default is next to the state of the agent"
    )]
    pub sessions_dir: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        value_hint = ValueHint::FilePath,
        requires = "trajectory_source",
        help = "Append the redacted session as a trajectory record to this file"
    )]
    pub export_trajectory: Option<PathBuf>,
    #[arg(
        long,
        value_enum,
        value_name = "SOURCE",
        help = "Where the case comes from, recorded in the trajectory: lab, real or synthetic"
    )]
    pub trajectory_source: Option<SourceChoice>,
    #[cfg(feature = "hub")]
    #[arg(
        long,
        value_name = "TENANT",
        requires = "hub_host",
        help = "Fetch the case from the Hub for this tenant"
    )]
    pub hub_tenant: Option<String>,
    #[cfg(feature = "hub")]
    #[arg(
        long,
        value_name = "HOST_ID",
        requires = "hub_tenant",
        help = "The host whose case file to fetch from the Hub"
    )]
    pub hub_host: Option<String>,
    #[cfg(feature = "hub")]
    #[arg(
        long,
        value_name = "PATH",
        default_value = "/etc/sysora/hub.toml",
        help = "The Hub configuration file, read for the API socket"
    )]
    pub hub_config: PathBuf,
    #[cfg(feature = "hub")]
    #[arg(
        long,
        value_name = "PATH",
        help = "The Hub API socket, instead of the one in the Hub configuration"
    )]
    pub hub_socket: Option<PathBuf>,
}
