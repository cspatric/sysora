use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::Shell;
use sysora_collectors::CollectorKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    #[default]
    Text,
    Json,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum HubRole {
    #[default]
    Host,
    Operator,
}

impl HubRole {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Operator => "operator",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SinkChoice {
    Stdout,
    File,
    Both,
}

fn parse_collector(name: &str) -> Result<CollectorKind, String> {
    CollectorKind::ALL.into_iter().find(|kind| kind.as_str() == name).ok_or_else(|| {
        let known: Vec<&str> = CollectorKind::ALL.iter().map(|kind| kind.as_str()).collect();
        format!("unknown collector `{name}`, expected one of: {}", known.join(", "))
    })
}

#[derive(Debug, Parser)]
#[command(
    name = "sysora",
    version,
    about = "Observe Linux hosts and containers with small local models",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        env = "SYSORA_CONFIG",
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help = "Configuration file (default: the user file, then /etc/sysora/sysora.toml, when one exists)"
    )]
    pub config: Option<PathBuf>,
    #[cfg(feature = "intelligence")]
    #[arg(
        long,
        global = true,
        env = "SYSORA_PROVIDERS",
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help = "Providers file (default: the user file, then /etc/sysora/providers.toml, when one exists)"
    )]
    pub providers: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Create a configuration file with a guided setup")]
    Init(InitArgs),
    #[command(about = "Run the agent until it receives SIGINT or SIGTERM")]
    Run,
    #[command(about = "Start or stop the agent in the background")]
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    #[command(about = "Run the agent as a systemd service of the current user, without root")]
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
    #[command(about = "Ask the agent to stop and wait until it has")]
    Stop(StopArgs),
    #[command(
        about = "Ask the running agent to read its configuration again and report the result"
    )]
    Reload(ReloadArgs),
    #[command(about = "Collect twice and print what the collectors see right now")]
    Snapshot(SnapshotArgs),
    #[command(about = "Print the status file written by a running agent")]
    Status(FormatArgs),
    #[command(about = "List the incidents the agent has opened, or show one in detail")]
    Incidents(IncidentsArgs),
    #[command(about = "Run a short bounded check of this host and report what the observers saw")]
    Diagnose(DiagnoseArgs),
    #[command(about = "Exit 0 when the agent is running and its status is fresh")]
    Health,
    #[command(about = "Check the configuration, the host and the installed models")]
    Doctor,
    #[command(about = "Inspect the configuration")]
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(about = "Inspect the installed model pack, or install one")]
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
    #[command(about = "Run or operate the Hub, or join this host to one")]
    Hub {
        #[command(subcommand)]
        command: HubCommand,
    },
    #[command(about = "Run the analysis again over a recorded trace")]
    Replay(TraceArgs),
    #[command(about = "Summarise a recorded trace")]
    Trace(TraceArgs),
    #[command(
        about = "Forecast when a series reaches its limit, from a recorded trace",
        after_help = "Exit codes: 0 when no series is forecast to reach its limit within the horizon, 3 when at least one is, 1 on an error, 2 on a usage error."
    )]
    Predict(PredictArgs),
    #[command(about = "Mask secrets in text read from standard input")]
    Redact(RedactArgs),
    #[cfg(feature = "code")]
    #[command(about = "Read a repository: search text, symbols, outlines, blame, history")]
    Code {
        #[command(subcommand)]
        command: crate::tooling::CodeCommand,
    },
    #[cfg(feature = "sandbox")]
    #[command(about = "Check the isolation backends or run a command inside one")]
    Sandbox {
        #[command(subcommand)]
        command: crate::tooling::SandboxCommand,
    },
    #[cfg(feature = "mcp")]
    #[command(about = "Use MCP servers with pinned descriptions, or serve a read-only MCP server")]
    Mcp {
        #[command(subcommand)]
        command: crate::tooling::McpCommand,
    },
    #[cfg(feature = "coder")]
    #[command(
        about = "Find a fix for a diagnosed defect in a private copy of a repository, verify it with tests and write a patch"
    )]
    Fix(Box<crate::commands::fix::FixCommand>),
    #[command(about = "Print the completion script of a shell")]
    Completions(CompletionsArgs),
    #[cfg(feature = "intelligence")]
    #[command(about = "Test a configured model provider")]
    Provider {
        #[command(subcommand)]
        command: crate::providers::TestCommand,
    },
    #[command(about = "Print the version")]
    Version,
    #[cfg(feature = "harness")]
    #[command(about = "Create, verify and read the keyed audit log")]
    Audit {
        #[command(subcommand)]
        command: crate::commands::harness::args::AuditCommand,
    },
    #[cfg(feature = "harness")]
    #[command(about = "Check, simulate and show the operator policy file")]
    Policy {
        #[command(subcommand)]
        command: crate::commands::harness::args::PolicyCommand,
    },
    #[cfg(feature = "harness")]
    #[command(about = "List, dry-run, apply and roll back remediation actions")]
    Action {
        #[command(subcommand)]
        command: crate::commands::harness::args::ActionCommand,
    },
    #[cfg(feature = "harness")]
    #[command(about = "List, show, resume and cancel harness sessions")]
    Session {
        #[command(subcommand)]
        command: crate::commands::harness::args::SessionCommand,
    },
    #[cfg(feature = "reasoner")]
    #[command(about = "Diagnose a case file with a language model, check every claim or escalate")]
    Reason(crate::commands::reason::ReasonCommand),
}

const ANSWERS: &str = "Answers (they need --non-interactive)";

#[derive(Debug, Default, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct InitArgs {
    #[arg(long, value_name = "PATH", help = "Where to write the configuration")]
    pub output: Option<PathBuf>,
    #[arg(long, help = "Ask nothing: use the defaults and the options below")]
    pub non_interactive: bool,
    #[arg(long, help = "Print the configuration and write nothing")]
    pub dry_run: bool,
    #[arg(long, help = "Replace an existing file, keeping a backup of it")]
    pub force: bool,
    #[arg(long, help = "Turn the animations off")]
    pub no_animation: bool,
    #[arg(
        long,
        value_parser = sysora_telemetry::duration::parse,
        value_name = "DURATION",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Time between two collection rounds (default: 10s)"
    )]
    pub interval: Option<Duration>,
    #[arg(
        long,
        value_delimiter = ',',
        value_parser = parse_collector,
        value_name = "LIST",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Collectors to enable, separated by commas (default: all of them)"
    )]
    pub collectors: Option<Vec<CollectorKind>>,
    #[arg(
        long,
        value_enum,
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Where the records go (default: stdout)"
    )]
    pub sink: Option<SinkChoice>,
    #[arg(
        long,
        value_name = "PATH",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "File for --sink file and --sink both"
    )]
    pub sink_path: Option<PathBuf>,
    #[arg(
        long,
        value_name = "PATH",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Status file (default depends on who runs it)"
    )]
    pub status_path: Option<PathBuf>,
    #[arg(
        long,
        conflicts_with = "status_path",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Do not write a status file"
    )]
    pub no_status: bool,
    #[arg(
        long,
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Record every round to a trace file"
    )]
    pub record: bool,
    #[arg(
        long,
        value_name = "PATH",
        requires_all = ["record", "non_interactive"],
        help_heading = ANSWERS,
        help = "Trace file for --record"
    )]
    pub record_path: Option<PathBuf>,
    #[arg(
        long,
        value_parser = ["error", "warn", "info", "debug", "trace"],
        value_name = "LEVEL",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Log level (default: info)"
    )]
    pub log_level: Option<String>,
    #[arg(
        long,
        value_parser = ["text", "json"],
        value_name = "FORMAT",
        requires = "non_interactive",
        help_heading = ANSWERS,
        help = "Log format (default: text)"
    )]
    pub log_format: Option<String>,
}

#[derive(Debug, Args)]
pub struct SnapshotArgs {
    #[arg(
        long,
        value_parser = sysora_telemetry::duration::parse,
        default_value = "1s",
        value_name = "DURATION",
        help = "Time between the two collection rounds"
    )]
    pub wait: Duration,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
    #[arg(
        long = "match",
        value_name = "PREFIX",
        help = "Keep only metrics whose name starts with this prefix"
    )]
    pub prefix: Option<String>,
}

#[derive(Debug, Args)]
pub struct TraceArgs {
    #[arg(
        value_name = "TRACE",
        value_hint = ValueHint::FilePath,
        help = "Trace file written by the recorder"
    )]
    pub trace: PathBuf,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Args)]
pub struct FormatArgs {
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Clone, Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct RedactArgs {
    #[arg(long, help = "Also mask IPv4 and IPv6 addresses")]
    pub ips: bool,
    #[arg(long, help = "Also mask e-mail addresses")]
    pub emails: bool,
    #[arg(long, help = "Do not mask long random looking strings")]
    pub no_entropy: bool,
    #[arg(
        long,
        value_name = "BITS",
        value_parser = clap::value_parser!(f64),
        help = "Entropy in bits per character that a string must reach (2.0 to 6.0, default: the configuration)"
    )]
    pub entropy_threshold: Option<f64>,
    #[arg(
        long,
        value_name = "CHARS",
        help = "Shortest string the entropy rule looks at (16 to 256, default: the configuration)"
    )]
    pub entropy_min_length: Option<usize>,
    #[arg(
        long = "secret-key",
        value_name = "NAME",
        help = "Also treat the values of this field name as secret, repeatable"
    )]
    pub secret_keys: Vec<String>,
    #[arg(long, help = "Print nothing but the report and exit 1 when something would be masked")]
    pub check: bool,
    #[arg(long, help = "Do not print the report")]
    pub quiet: bool,
    #[arg(long, help = "Print the most frequent line templates instead of the text")]
    pub fingerprint: bool,
    #[arg(
        long,
        default_value_t = 10,
        value_parser = clap::value_parser!(u64).range(1..=1_000),
        value_name = "COUNT",
        requires = "fingerprint",
        help = "Templates to list with --fingerprint"
    )]
    pub top: u64,
    #[arg(
        long,
        value_parser = clap::value_parser!(u32).range(1..),
        value_name = "LINES",
        help = "Keep at most this many lines per window and drop the rest, counted"
    )]
    pub sample_budget: Option<u32>,
    #[arg(
        long,
        value_parser = sysora_telemetry::duration::parse,
        default_value = "10s",
        value_name = "DURATION",
        requires = "sample_budget",
        help = "Length of the window of --sample-budget"
    )]
    pub sample_window: Duration,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Format of the report, and of the templates with --fingerprint")]
    pub format: Format,
}

#[derive(Debug, Subcommand)]
pub enum HubCommand {
    #[command(about = "Run the Hub server until it receives SIGINT or SIGTERM")]
    Start(HubStartArgs),
    #[command(about = "Show the state of a running Hub")]
    Status(HubClientArgs),
    #[command(about = "List the tenants a running Hub holds")]
    Tenants(HubClientArgs),
    #[command(about = "Create a one-time enrollment token for a host or an operator of a tenant")]
    Enroll(HubEnrollArgs),
    #[command(
        about = "Revoke every credential of a host or an operator so it can no longer connect"
    )]
    Revoke(HubRevokeArgs),
    #[command(about = "List the operator credentials of a tenant")]
    Operators(HubTenantArgs),
    #[command(about = "List the hosts of a tenant")]
    Hosts(HubTenantArgs),
    #[command(about = "List the incidents of a tenant, optionally only the open ones")]
    Incidents(HubIncidentsArgs),
    #[command(about = "Print a case file a host sent")]
    Case(HubCaseArgs),
    #[command(about = "Print the last `sysora status` report a host sent")]
    AgentStatus(HubAgentStatusArgs),
    #[command(
        about = "Serve a read-only web view of one tenant of a Hub, on a loopback address or a Unix socket"
    )]
    Console(HubConsoleArgs),
    #[command(about = "Test or inspect the notification channels of a Hub")]
    Notify(HubNotifyArgs),
    #[command(about = "Test or inspect the OpenTelemetry export of a Hub")]
    Otel(HubOtelArgs),
    #[command(about = "Enroll this host, or an operator, with a Hub using a one-time token")]
    Join(HubJoinArgs),
}

#[derive(Debug, Args)]
pub struct HubNotifyArgs {
    #[command(subcommand)]
    pub command: HubNotifyCommand,
}

#[derive(Debug, Subcommand)]
pub enum HubNotifyCommand {
    #[command(
        about = "Send a test notification through one channel, or only render it with --dry-run"
    )]
    Test(HubNotifyTestArgs),
    #[command(about = "Show the counters and the last error of every notification channel")]
    Status(HubClientArgs),
}

#[derive(Debug, Args)]
pub struct HubNotifyTestArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(value_name = "CHANNEL", help = "The channel name from [[notify.channels]]")]
    pub channel: String,
    #[arg(long, help = "Render the message and show it without sending anything")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct HubOtelArgs {
    #[command(subcommand)]
    pub command: HubOtelCommand,
}

#[derive(Debug, Subcommand)]
pub enum HubOtelCommand {
    #[command(about = "Send a test log record to the collector, or only render it with --dry-run")]
    Test(HubOtelTestArgs),
    #[command(about = "Show the counters and the last error of the OpenTelemetry export")]
    Status(HubClientArgs),
}

#[derive(Debug, Args)]
pub struct HubOtelTestArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, help = "Render the request and show it without sending anything")]
    pub dry_run: bool,
}

const HUB_CONFIG: &str = "/etc/sysora/hub.toml";

#[derive(Debug, Args)]
pub struct HubStartArgs {
    #[arg(long, value_name = "PATH", default_value = HUB_CONFIG, help = "The Hub configuration file")]
    pub hub_config: PathBuf,
}

#[derive(Debug, Args)]
pub struct HubClientArgs {
    #[arg(long, value_name = "PATH", default_value = HUB_CONFIG, help = "The Hub configuration file, read for the API socket")]
    pub hub_config: PathBuf,
    #[arg(
        long,
        value_name = "PATH",
        help = "The API socket, instead of the one in the Hub configuration"
    )]
    pub socket: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
    #[arg(
        long,
        value_name = "HOST:PORT",
        requires = "identity",
        conflicts_with = "socket",
        help = "Read the Hub over the network through its operator listener instead of the local socket"
    )]
    pub remote: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        help = "The operator identity `sysora hub join --role operator` wrote, used with --remote"
    )]
    pub identity: Option<PathBuf>,
    #[arg(
        long,
        value_name = "NAME",
        help = "The TLS name of the Hub with --remote, instead of the host part of its address"
    )]
    pub server_name: Option<String>,
}

#[derive(Debug, Args)]
pub struct HubTenantArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, value_name = "TENANT", help = "The tenant")]
    pub tenant: String,
}

#[derive(Debug, Args)]
pub struct HubEnrollArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, value_name = "TENANT", help = "The tenant the host or operator will belong to")]
    pub tenant: String,
    #[arg(long, value_name = "NAME", default_value = "", help = "A display name")]
    pub name: String,
    #[arg(long, value_enum, default_value_t = HubRole::Host, help = "What the token enrolls: a host that sends records, or an operator that reads the tenant")]
    pub role: HubRole,
}

#[derive(Debug, Args)]
pub struct HubRevokeArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, value_name = "TENANT", help = "The tenant of the host")]
    pub tenant: String,
    #[arg(
        long,
        value_name = "ID",
        help = "The host id `sysora hub hosts` lists, or the operator id `sysora hub operators` lists"
    )]
    pub host: String,
}

#[derive(Debug, Args)]
pub struct HubIncidentsArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, value_name = "TENANT", help = "The tenant")]
    pub tenant: String,
    #[arg(long, help = "Only the incidents that are still open")]
    pub open: bool,
    #[arg(long, value_name = "HOST_ID", help = "Only the incidents of this host")]
    pub host: Option<String>,
    #[arg(
        long,
        value_name = "N",
        default_value_t = 100,
        help = "At most this many (1000 at most)"
    )]
    pub limit: u32,
}

#[derive(Debug, Args)]
pub struct HubCaseArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(value_name = "ID", help = "The case file id")]
    pub id: String,
    #[arg(long, value_name = "TENANT", help = "The tenant")]
    pub tenant: String,
    #[arg(long, value_name = "HOST_ID", help = "The host that sent it")]
    pub host: String,
}

#[derive(Debug, Args)]
pub struct HubAgentStatusArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(long, value_name = "TENANT", help = "The tenant")]
    pub tenant: String,
    #[arg(long, value_name = "HOST_ID", help = "The host that sent it")]
    pub host: String,
}

const CONSOLE_LISTEN: &str = "127.0.0.1:8787";

#[derive(Debug, Args)]
pub struct HubConsoleArgs {
    #[command(flatten)]
    pub client: HubClientArgs,
    #[arg(
        long,
        value_name = "TENANT",
        help = "The tenant to show. Needed with the local socket, which serves every tenant; with --remote it defaults to the tenant of the operator identity"
    )]
    pub tenant: Option<String>,
    #[arg(
        long,
        value_name = "ADDRESS",
        default_value = CONSOLE_LISTEN,
        help = "A loopback address and port, or unix:/absolute/path. Any other address is refused, because the Console has no client authentication"
    )]
    pub listen: String,
    #[arg(long, value_name = "N", help = "Connections served at once (default 32, at most 256)")]
    pub max_connections: Option<usize>,
    #[arg(
        long,
        value_name = "N",
        help = "Connections served at once for one address (default 8, at most 64)"
    )]
    pub max_per_address: Option<usize>,
    #[arg(
        long,
        value_name = "N",
        help = "Requests that wait for the Hub at once (default 2, at most 4)"
    )]
    pub max_upstream: Option<usize>,
    #[arg(
        long,
        value_name = "N",
        help = "Hosts on one page of the fleet (default 200, at most 1000)"
    )]
    pub hosts_per_page: Option<u32>,
    #[arg(long, value_name = "N", help = "Incidents on one page (default 100, at most 500)")]
    pub incidents_per_page: Option<u32>,
    #[arg(
        long,
        value_name = "DURATION",
        value_parser = parse_timeout,
        help = "Time a client has to send its request (default 10s, at most 60s)"
    )]
    pub request_timeout: Option<Duration>,
    #[arg(
        long,
        value_name = "DURATION",
        value_parser = parse_timeout,
        help = "Time the Hub has to answer one request (default 5s, at most 60s)"
    )]
    pub upstream_timeout: Option<Duration>,
}

#[derive(Debug, Args)]
pub struct HubJoinArgs {
    #[arg(long, value_name = "TOKEN", help = "The token `sysora hub enroll` printed on the Hub")]
    pub token: String,
    #[arg(
        long,
        value_name = "HOST:PORT",
        help = "The Hub enrollment address (its `listen` port), instead of [hub] address"
    )]
    pub address: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        help = "The TLS name of the Hub, instead of [hub] server_name"
    )]
    pub server_name: Option<String>,
    #[arg(
        long,
        value_name = "NAME",
        default_value = "",
        help = "A display name for this host or operator"
    )]
    pub name: String,
    #[arg(long, value_enum, default_value_t = HubRole::Host, help = "The role the token was created for")]
    pub role: HubRole,
    #[arg(
        long,
        value_name = "PATH",
        help = "Where to write the operator identity (required with --role operator)"
    )]
    pub identity: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct CompletionsArgs {
    #[arg(value_enum, value_name = "SHELL", help = "Shell to print the completion script for")]
    pub shell: Shell,
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    let timeout = sysora_telemetry::duration::parse(text).map_err(|error| error.to_string())?;
    if timeout < Duration::from_secs(1) {
        return Err("the timeout must be at least 1s".to_owned());
    }
    Ok(timeout)
}

fn parse_interval(text: &str) -> Result<Duration, String> {
    let interval = sysora_telemetry::duration::parse(text).map_err(|error| error.to_string())?;
    if interval < Duration::from_secs(1) {
        return Err("the interval must be at least 1s".to_owned());
    }
    Ok(interval)
}

const MIN_HORIZON: Duration = Duration::from_secs(60);
const MAX_HORIZON: Duration = Duration::from_secs(30 * 24 * 3_600);
const MIN_LOOKBACK: Duration = Duration::from_secs(600);
const MAX_LOOKBACK: Duration = Duration::from_secs(7 * 24 * 3_600);

fn parse_within(
    text: &str,
    minimum: Duration,
    maximum: Duration,
    range: &str,
) -> Result<Duration, String> {
    let value = sysora_telemetry::duration::parse(text).map_err(|error| error.to_string())?;
    if value < minimum || value > maximum {
        return Err(format!("{text} is not in {range}"));
    }
    Ok(value)
}

fn parse_horizon(text: &str) -> Result<Duration, String> {
    parse_within(text, MIN_HORIZON, MAX_HORIZON, "1m..=30d")
}

fn parse_lookback(text: &str) -> Result<Duration, String> {
    parse_within(text, MIN_LOOKBACK, MAX_LOOKBACK, "10m..=7d")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum MethodChoice {
    #[default]
    Auto,
    Robust,
    Damped,
}

impl MethodChoice {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Robust => "robust",
            Self::Damped => "damped",
        }
    }
}

#[derive(Clone, Debug, Args)]
pub struct PredictArgs {
    #[arg(
        long,
        value_name = "PATH",
        value_hint = ValueHint::AnyPath,
        help = "Trace file, or directory with trace.jsonl, written by the recorder (default: the recorder path of the configuration)"
    )]
    pub trace: Option<PathBuf>,
    #[arg(
        long,
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help = "Records file of a file sink, repeatable: also show what the forecast rules of the agent said about each series"
    )]
    pub records: Vec<PathBuf>,
    #[arg(
        long,
        value_name = "PATTERN",
        help = "Metric name, with * as a wildcard, repeatable (default: the series that can run out)"
    )]
    pub series: Vec<String>,
    #[arg(
        long,
        value_name = "MOUNT",
        help = "Keep only the filesystem series of this mount, repeatable"
    )]
    pub mount: Vec<String>,
    #[arg(
        long,
        value_parser = parse_horizon,
        default_value = "24h",
        value_name = "DURATION",
        help = "How far ahead to look, from 1m to 30d"
    )]
    pub horizon: Duration,
    #[arg(
        long,
        value_parser = parse_lookback,
        value_name = "DURATION",
        help = "How much history to fit, from 10m to 7d (default: four times the horizon, between 1h and 7d)"
    )]
    pub lookback: Option<Duration>,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "VALUE",
        help = "Limit to forecast against, with a unit such as 5GiB or 90% (default: the built-in limit of each metric), for one metric"
    )]
    pub limit: Option<String>,
    #[arg(long, value_enum, default_value_t = MethodChoice::Auto, help = "Trend model")]
    pub method: MethodChoice,
    #[arg(long, value_enum, default_value_t = Format::Text, conflicts_with = "json", help = "Output format")]
    pub format: Format,
    #[arg(long, help = "Print JSON, the same as --format json")]
    pub json: bool,
}

#[derive(Clone, Debug, Args)]
pub struct DiagnoseArgs {
    #[arg(
        long,
        default_value_t = 6,
        value_parser = clap::value_parser!(u32).range(2..=3_600),
        value_name = "COUNT",
        help = "Collection rounds to run (at least 2, because rates need two)"
    )]
    pub rounds: u32,
    #[arg(
        long,
        value_parser = parse_interval,
        default_value = "1s",
        value_name = "DURATION",
        help = "Time between two rounds (at least 1s)"
    )]
    pub interval: Duration,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Clone, Debug, Args)]
pub struct IncidentsArgs {
    #[arg(value_name = "ID", help = "Show this incident in detail instead of listing them")]
    pub id: Option<String>,
    #[arg(
        long,
        conflicts_with_all = ["id", "since"],
        help = "Include the incidents that are resolved"
    )]
    pub all: bool,
    #[arg(
        long,
        conflicts_with = "id",
        value_parser = sysora_telemetry::duration::parse,
        value_name = "DURATION",
        help = "Include the incidents that were resolved within this time"
    )]
    pub since: Option<Duration>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Records file of a file sink, repeatable (default: the file sinks of the configuration)"
    )]
    pub records: Vec<PathBuf>,
    #[arg(
        long,
        conflicts_with = "id",
        default_value_t = 50,
        value_parser = clap::value_parser!(u64).range(1..),
        value_name = "COUNT",
        help = "Most incidents to list"
    )]
    pub limit: u64,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    #[command(about = "Start the agent in the background and wait until it reports")]
    Start,
    #[command(about = "Ask the agent to stop and wait until it has")]
    Stop(StopArgs),
}

#[derive(Debug, Subcommand)]
pub enum ServiceCommand {
    #[command(about = "Install the agent as a systemd service of this user and start it")]
    Install(ServiceInstallArgs),
    #[command(about = "Stop the user service and remove its unit")]
    Uninstall(ServiceUninstallArgs),
    #[command(about = "Show whether the user service is installed and running")]
    Status,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct ServiceInstallArgs {
    #[arg(long, help = "Print the unit and the steps and change nothing")]
    pub dry_run: bool,
    #[arg(long, help = "Write and enable the service but do not start it now")]
    pub no_start: bool,
    #[arg(long, help = "Replace a unit that this command did not write, keeping a backup")]
    pub force: bool,
    #[arg(
        long,
        help = "Also run `loginctl enable-linger`, so that the service starts at boot and survives logout"
    )]
    pub enable_linger: bool,
}

#[derive(Debug, Args)]
pub struct ServiceUninstallArgs {
    #[arg(long, help = "Print the steps and change nothing")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    #[arg(
        long,
        value_parser = sysora_telemetry::duration::parse,
        default_value = "10s",
        value_name = "DURATION",
        help = "How long to wait for the agent to exit"
    )]
    pub timeout: Duration,
}

#[derive(Debug, Args)]
pub struct ReloadArgs {
    #[arg(
        long,
        value_parser = sysora_telemetry::duration::parse,
        default_value = "10s",
        value_name = "DURATION",
        help = "How long to wait for the agent to report the result"
    )]
    pub timeout: Duration,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    #[command(about = "Validate the configuration")]
    Check,
    #[command(about = "Print the effective configuration as TOML")]
    Show,
    #[cfg(feature = "intelligence")]
    #[command(about = "Add, list, show, remove or test model providers")]
    Provider {
        #[command(subcommand)]
        command: crate::providers::ProviderCommand,
    },
    #[cfg(feature = "intelligence")]
    #[command(about = "Choose which provider each agent role uses")]
    Agent {
        #[command(subcommand)]
        command: crate::providers::AgentRoleCommand,
    },
    #[command(about = "Print the JSON Schema of the configuration file")]
    Schema,
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    #[command(about = "List the models of the installed pack")]
    List,
    #[command(about = "Verify the digest of every model file")]
    Verify,
    #[command(about = "Verify a pack and put a copy of it in the model directory")]
    Install(InstallArgs),
    #[command(about = "Fetch a pack from a pinned source, verify it and install it")]
    Pull(PullArgs),
    #[cfg(feature = "sign")]
    #[command(about = "Create an Ed25519 signing key for model packs")]
    Keygen(KeygenArgs),
    #[cfg(feature = "sign")]
    #[command(about = "Sign the manifest of a model pack with a signing key")]
    Sign(SignArgs),
}

fn parse_digest(text: &str) -> Result<String, String> {
    if text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(text.to_ascii_lowercase())
    } else {
        Err("a SHA-256 digest is 64 hexadecimal digits".to_owned())
    }
}

#[derive(Debug, Args)]
pub struct PullArgs {
    #[arg(
        value_name = "SOURCE",
        help = "hf:owner/name, an https base URL, a directory or a .tar, .tar.gz or .tgz archive"
    )]
    pub source: String,
    #[arg(
        long,
        value_name = "REVISION",
        help = "Commit id or version to pull, required for hf: and URL sources, never a branch"
    )]
    pub revision: Option<String>,
    #[arg(
        long = "allow-host",
        value_name = "HOST",
        help = "Another host that a redirect may lead to, repeatable"
    )]
    pub allowed_hosts: Vec<String>,
    #[arg(
        long = "trusted-key",
        value_name = "ed25519:HEX",
        help = "Trust this public key for this pull, in addition to trust.keys, repeatable"
    )]
    pub trusted_keys: Vec<String>,
    #[arg(
        long,
        requires = "manifest_sha256",
        help = "Accept a pack without a trusted signature when its manifest has the given digest"
    )]
    pub allow_unsigned: bool,
    #[arg(
        long = "manifest-sha256",
        value_name = "SHA256",
        value_parser = parse_digest,
        requires = "allow_unsigned",
        help = "SHA-256 of the manifest.toml that is expected"
    )]
    pub manifest_sha256: Option<String>,
    #[arg(
        long = "cache-dir",
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "Keep verified downloads here and reuse them"
    )]
    pub cache_dir: Option<PathBuf>,
    #[arg(long, requires = "cache_dir", help = "Use the cache only and never touch the network")]
    pub offline: bool,
    #[arg(long, help = "Replace a model directory that already holds files, keeping a backup")]
    pub force: bool,
}

#[cfg(feature = "sign")]
#[derive(Debug, Args)]
pub struct KeygenArgs {
    #[arg(
        long,
        value_name = "FILE",
        value_hint = ValueHint::FilePath,
        help = "Where to write the new signing key, which must not exist yet"
    )]
    pub out: PathBuf,
}

#[cfg(feature = "sign")]
#[derive(Debug, Args)]
pub struct SignArgs {
    #[arg(
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "Directory of the model pack, with manifest.toml"
    )]
    pub pack: PathBuf,
    #[arg(
        long,
        value_name = "FILE",
        value_hint = ValueHint::FilePath,
        help = "Signing key written by models keygen, readable by its owner only"
    )]
    pub key: PathBuf,
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    #[arg(
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "Directory with manifest.toml and the weight files"
    )]
    pub source: PathBuf,
    #[arg(long, help = "Replace a model directory that already holds files, keeping a backup")]
    pub force: bool,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use clap::{CommandFactory, Parser};

    use sysora_collectors::CollectorKind;

    use super::{Cli, Command, ConfigCommand, Format, ModelsCommand, SinkChoice};

    fn parse(arguments: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied())).unwrap()
    }

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn init_without_options_asks_everything() {
        let Command::Init(args) = parse(&["init"]).command else {
            panic!("not an init");
        };
        assert!(!args.non_interactive && !args.dry_run && !args.force && !args.no_animation);
        assert_eq!(args.output, None);
        assert_eq!(args.interval, None);
        assert_eq!(args.collectors, None);
    }

    #[test]
    fn init_options_are_parsed_and_checked() {
        let Command::Init(args) = parse(&[
            "init",
            "--non-interactive",
            "--interval",
            "30s",
            "--collectors",
            "memory,cpu",
            "--sink",
            "both",
            "--sink-path",
            "/tmp/records.jsonl",
            "--record",
            "--record-path",
            "/tmp/trace.jsonl",
            "--log-level",
            "debug",
            "--log-format",
            "json",
        ])
        .command
        else {
            panic!("not an init");
        };
        assert!(args.non_interactive && args.record);
        assert_eq!(args.interval, Some(Duration::from_secs(30)));
        assert_eq!(args.collectors, Some(vec![CollectorKind::Memory, CollectorKind::Cpu]));
        assert_eq!(args.sink, Some(SinkChoice::Both));
        assert_eq!(args.log_level.as_deref(), Some("debug"));
        assert_eq!(args.log_format.as_deref(), Some("json"));
    }

    #[test]
    fn init_rejects_unknown_values_and_contradictory_options() {
        fn with<'a>(extra: &[&'a str]) -> Vec<&'a str> {
            ["init", "--non-interactive"].iter().chain(extra).copied().collect()
        }
        let fail = |arguments: &[&str]| {
            Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied())).is_err()
        };
        assert!(fail(&with(&["--collectors", "memory,telepathy"])));
        assert!(fail(&with(&["--interval", "soon"])));
        assert!(fail(&with(&["--log-level", "loud"])));
        assert!(fail(&with(&["--sink", "tape"])));
        assert!(fail(&with(&["--no-status", "--status-path", "/tmp/s.json"])));
        assert!(fail(&with(&["--record-path", "/tmp/t.jsonl"])));
        assert!(!fail(&with(&["--record", "--record-path", "/tmp/t.jsonl"])));
    }

    #[test]
    fn init_answer_options_are_refused_without_non_interactive() {
        let parse_error = |arguments: &[&str]| {
            Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied()))
                .unwrap_err()
        };
        let options: [&[&str]; 10] = [
            &["--interval", "30s"],
            &["--collectors", "memory"],
            &["--sink", "file"],
            &["--sink-path", "/tmp/records.jsonl"],
            &["--status-path", "/tmp/status.json"],
            &["--no-status"],
            &["--record"],
            &["--record", "--record-path", "/tmp/trace.jsonl"],
            &["--log-level", "debug"],
            &["--log-format", "json"],
        ];
        for extra in options {
            let arguments: Vec<&str> = ["init"].iter().chain(extra).copied().collect();
            let error = parse_error(&arguments);
            assert_eq!(error.kind(), clap::error::ErrorKind::MissingRequiredArgument, "{extra:?}");
            assert!(error.to_string().contains("--non-interactive"), "{extra:?}: {error}");
        }
        for flag in ["--dry-run", "--force", "--no-animation"] {
            assert!(Cli::try_parse_from(["sysora", "init", flag]).is_ok(), "{flag}");
        }
    }

    #[test]
    fn every_documented_command_parses() {
        assert!(matches!(parse(&["run"]).command, Command::Run));
        assert!(matches!(parse(&["health"]).command, Command::Health));
        assert!(matches!(parse(&["doctor"]).command, Command::Doctor));
        assert!(matches!(parse(&["version"]).command, Command::Version));
        assert!(matches!(
            parse(&["config", "check"]).command,
            Command::Config { command: ConfigCommand::Check }
        ));
        assert!(matches!(
            parse(&["config", "show"]).command,
            Command::Config { command: ConfigCommand::Show }
        ));
        assert!(matches!(
            parse(&["models", "list"]).command,
            Command::Models { command: ModelsCommand::List }
        ));
        assert!(matches!(
            parse(&["models", "verify"]).command,
            Command::Models { command: ModelsCommand::Verify }
        ));
    }

    #[test]
    fn replay_and_trace_take_a_file_and_a_format() {
        let Command::Replay(args) = parse(&["replay", "trace.jsonl", "--format", "json"]).command
        else {
            panic!("not a replay");
        };
        assert_eq!(args.trace, PathBuf::from("trace.jsonl"));
        assert_eq!(args.format, Format::Json);
        let Command::Trace(args) = parse(&["trace", "trace.jsonl"]).command else {
            panic!("not a trace");
        };
        assert_eq!(args.format, Format::Text);
        assert!(Cli::try_parse_from(["sysora", "replay"]).is_err());
    }

    #[cfg(feature = "sign")]
    #[test]
    fn models_keygen_and_sign_take_their_paths() {
        let Command::Models { command: ModelsCommand::Keygen(args) } =
            parse(&["models", "keygen", "--out", "/tmp/pack.key"]).command
        else {
            panic!("expected models keygen");
        };
        assert_eq!(args.out, PathBuf::from("/tmp/pack.key"));
        let Command::Models { command: ModelsCommand::Sign(args) } =
            parse(&["models", "sign", "pack", "--key", "/tmp/pack.key"]).command
        else {
            panic!("expected models sign");
        };
        assert_eq!(args.pack, PathBuf::from("pack"));
        assert_eq!(args.key, PathBuf::from("/tmp/pack.key"));
        assert!(Cli::try_parse_from(["sysora", "models", "keygen"]).is_err());
        assert!(Cli::try_parse_from(["sysora", "models", "sign", "pack"]).is_err());
    }

    #[test]
    fn models_install_takes_a_directory_and_an_optional_force() {
        let Command::Models { command: ModelsCommand::Install(args) } =
            parse(&["models", "install", "/tmp/pack"]).command
        else {
            panic!("not an install");
        };
        assert_eq!(args.source, PathBuf::from("/tmp/pack"));
        assert!(!args.force);
        let Command::Models { command: ModelsCommand::Install(args) } =
            parse(&["models", "install", "--force", "pack"]).command
        else {
            panic!("not an install");
        };
        assert!(args.force);
        assert!(Cli::try_parse_from(["sysora", "models", "install"]).is_err());
    }

    #[test]
    fn snapshot_has_documented_defaults() {
        let Command::Snapshot(args) = parse(&["snapshot"]).command else {
            panic!("not a snapshot");
        };
        assert_eq!(args.wait, Duration::from_secs(1));
        assert_eq!(args.format, Format::Text);
        assert_eq!(args.prefix, None);
    }

    #[test]
    fn snapshot_accepts_wait_format_and_match() {
        let Command::Snapshot(args) =
            parse(&["snapshot", "--wait", "250ms", "--format", "json", "--match", "mem."]).command
        else {
            panic!("not a snapshot");
        };
        assert_eq!(args.wait, Duration::from_millis(250));
        assert_eq!(args.format, Format::Json);
        assert_eq!(args.prefix.as_deref(), Some("mem."));
    }

    #[test]
    fn incidents_lists_by_default_and_takes_filters_or_one_id() {
        let Command::Incidents(args) = parse(&["incidents"]).command else {
            panic!("not incidents");
        };
        assert_eq!(args.id, None);
        assert!(!args.all);
        assert_eq!(args.since, None);
        assert_eq!(args.records, Vec::<PathBuf>::new());
        assert_eq!(args.limit, 50);
        assert_eq!(args.format, Format::Text);

        let Command::Incidents(args) = parse(&[
            "incidents",
            "--since",
            "2h",
            "--records",
            "a.jsonl",
            "--records",
            "b.jsonl",
            "--limit",
            "5",
            "--format",
            "json",
        ])
        .command
        else {
            panic!("not incidents");
        };
        assert_eq!(args.since, Some(Duration::from_secs(7_200)));
        assert_eq!(args.records, [PathBuf::from("a.jsonl"), PathBuf::from("b.jsonl")]);
        assert_eq!((args.limit, args.format), (5, Format::Json));

        let Command::Incidents(args) =
            parse(&["incidents", "memory-1", "--format", "json"]).command
        else {
            panic!("not incidents");
        };
        assert_eq!(args.id.as_deref(), Some("memory-1"));
    }

    #[test]
    fn incidents_rejects_contradictory_or_empty_options() {
        let fail = |arguments: &[&str]| {
            Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied())).is_err()
        };
        assert!(fail(&["incidents", "--all", "--since", "1h"]));
        assert!(fail(&["incidents", "memory-1", "--all"]));
        assert!(fail(&["incidents", "memory-1", "--since", "1h"]));
        assert!(fail(&["incidents", "memory-1", "--limit", "3"]));
        assert!(fail(&["incidents", "--limit", "0"]));
        assert!(fail(&["incidents", "--since", "soon"]));
    }

    #[test]
    fn diagnose_has_a_short_bounded_default_and_checks_its_limits() {
        let Command::Diagnose(args) = parse(&["diagnose"]).command else {
            panic!("not diagnose");
        };
        assert_eq!(args.rounds, 6);
        assert_eq!(args.interval, Duration::from_secs(1));
        assert_eq!(args.format, Format::Text);

        let Command::Diagnose(args) =
            parse(&["diagnose", "--rounds", "30", "--interval", "2s", "--format", "json"]).command
        else {
            panic!("not diagnose");
        };
        assert_eq!(
            (args.rounds, args.interval, args.format),
            (30, Duration::from_secs(2), Format::Json)
        );

        let fail = |arguments: &[&str]| {
            Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied())).is_err()
        };
        assert!(fail(&["diagnose", "--rounds", "1"]));
        assert!(fail(&["diagnose", "--rounds", "4000"]));
        assert!(fail(&["diagnose", "--interval", "500ms"]));
        assert!(fail(&["diagnose", "--interval", "soon"]));
    }

    #[test]
    fn the_config_flag_is_global() {
        let cli = parse(&["status", "--config", "/etc/other.toml"]);
        assert_eq!(cli.config, Some(PathBuf::from("/etc/other.toml")));
        let cli = parse(&["--config", "/etc/other.toml", "health"]);
        assert_eq!(cli.config, Some(PathBuf::from("/etc/other.toml")));
    }

    #[test]
    fn unknown_commands_and_bad_durations_are_usage_errors() {
        assert!(Cli::try_parse_from(["sysora", "explode"]).is_err());
        assert!(Cli::try_parse_from(["sysora", "snapshot", "--wait", "soon"]).is_err());
        assert!(Cli::try_parse_from(["sysora", "status", "--format", "xml"]).is_err());
    }
}
