use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use signal_hook::consts::{SIGINT, SIGTERM};
use sysora_mcp::{
    CaseFile, CodeLog, CodeSearch, DefaultLauncher, HttpServer, IncidentSource, IncidentsList,
    ItemKind, JsonLinesAudit, McpConfig, PinStore, ServerBuilder, TransportConfig, connect,
    generate_token, parse_config, serve_stdio,
};
use sysora_sandbox::Tier;

use super::{ToolingError, print_json, sandbox};
use crate::args::Format;
use crate::history;
use crate::{CliError, Context, Locations, Outcome};

const TOOLING_FILE: &str = "tooling.toml";
const PINS_FILE: &str = "mcp-pins.json";
const AUDIT_FILE: &str = "mcp-audit.jsonl";

#[derive(Debug, Args)]
pub struct ToolingArgs {
    #[arg(
        long,
        value_name = "PATH",
        help = "The tooling file with the MCP servers and the server settings, tooling.toml next to the configuration by default"
    )]
    pub tooling: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub tooling: ToolingArgs,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Args)]
pub struct ToolsArgs {
    #[arg(value_name = "SERVER", help = "One configured server, every server when absent")]
    pub server: Option<String>,
    #[command(flatten)]
    pub list: ListArgs,
}

#[derive(Debug, Args)]
pub struct ApproveArgs {
    #[arg(value_name = "SERVER", help = "A configured server")]
    pub server: String,
    #[arg(value_name = "NAME", help = "The tool name, or the resource URI with --resource")]
    pub name: String,
    #[arg(
        long,
        value_name = "SHA256",
        help = "The fingerprint that `mcp tools` showed and that you reviewed"
    )]
    pub fingerprint: String,
    #[arg(long, help = "Approve a resource instead of a tool")]
    pub resource: bool,
    #[command(flatten)]
    pub tooling: ToolingArgs,
}

#[derive(Debug, Args)]
pub struct ServeArgs {
    #[arg(long, help = "Serve over HTTP on serve.bind instead of stdin and stdout")]
    pub http: bool,
    #[arg(
        long,
        value_name = "DIR",
        help = "The repository that the code tools read, serve.repository or . by default"
    )]
    pub repo: Option<PathBuf>,
    #[command(flatten)]
    pub tooling: ToolingArgs,
}

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    #[command(about = "List the configured MCP servers without connecting to them")]
    Servers(ListArgs),
    #[command(about = "Connect to the configured MCP servers and list their tools and approvals")]
    Tools(ToolsArgs),
    #[command(about = "Approve the reviewed description of one tool or resource of a server")]
    Approve(ApproveArgs),
    #[command(about = "Serve the read-only MCP server over stdio or loopback HTTP")]
    Serve(ServeArgs),
    #[command(
        about = "Generate a bearer token for the server and print its hash for the tooling file"
    )]
    Token,
}

fn tooling_path(explicit: &ToolingArgs) -> Option<PathBuf> {
    if let Some(path) = &explicit.tooling {
        return Some(path.clone());
    }
    Locations::from_process()
        .config_candidates()
        .into_iter()
        .filter_map(|candidate| candidate.parent().map(|parent| parent.join(TOOLING_FILE)))
        .find(|candidate| candidate.is_file())
}

fn load(explicit: &ToolingArgs) -> Result<McpConfig, ToolingError> {
    let Some(path) = tooling_path(explicit) else {
        if explicit.tooling.is_some() {
            return Err(ToolingError::Usage("the tooling file does not exist".to_owned()));
        }
        return Ok(McpConfig::default());
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|error| ToolingError::failed("cannot read the tooling file", error))?;
    parse_config(&text).map_err(|error| ToolingError::failed("the tooling file is invalid", error))
}

fn pins_path() -> PathBuf {
    Locations::from_process().state_dir().join(PINS_FILE)
}

fn open_pins() -> Result<PinStore, ToolingError> {
    PinStore::open(&pins_path())
        .map_err(|error| ToolingError::failed("cannot open the pins", error))
}

pub(crate) fn execute(
    command: McpCommand,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        McpCommand::Servers(args) => servers(&args, out),
        McpCommand::Tools(args) => tools(&args, out),
        McpCommand::Approve(args) => approve(&args, out),
        McpCommand::Serve(args) => serve(&args, config, out),
        McpCommand::Token => token(out),
    }
}

fn servers(args: &ListArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let config = load(&args.tooling)?;
    let rows: Vec<Value> = config
        .servers
        .iter()
        .map(|entry| match &entry.transport {
            TransportConfig::Stdio { command, sandbox, .. } => {
                json!({"name": entry.name, "transport": "stdio", "target": command, "sandbox": format!("{sandbox:?}")})
            }
            TransportConfig::Http { url, .. } => {
                json!({"name": entry.name, "transport": "http", "target": url})
            }
        })
        .collect();
    if args.format == Format::Json {
        print_json(out, &rows)?;
    } else if rows.is_empty() {
        writeln!(out, "no MCP server is configured")?;
    } else {
        for row in &rows {
            writeln!(out, "{} ({}) {}", row["name"], row["transport"], row["target"])?;
        }
    }
    Ok(Outcome::Success)
}

fn tools(args: &ToolsArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let config = load(&args.list.tooling)?;
    let selected: Vec<_> = config
        .servers
        .iter()
        .filter(|entry| args.server.as_deref().is_none_or(|name| name == entry.name))
        .collect();
    if selected.is_empty() {
        return Err(ToolingError::Usage("no configured server matches".to_owned()).into());
    }
    let needs_sandbox = selected.iter().any(|entry| {
        matches!(
            &entry.transport,
            TransportConfig::Stdio { sandbox: sysora_mcp::SandboxMode::Required, .. }
        )
    });
    let sandbox = if needs_sandbox { Some(Arc::new(sandbox::detect()?)) } else { None };
    let launcher = DefaultLauncher {
        sandbox,
        required_tier: Tier::Namespace,
        workspace: std::env::temp_dir(),
    };
    let pins = Arc::new(Mutex::new(open_pins()?));
    let mut report = Vec::new();
    let mut failures = 0_usize;
    for entry in selected {
        let outcome = connect(entry, &config, &launcher, Arc::clone(&pins))
            .and_then(|mut server| server.tools().map(|tools| (server.info().clone(), tools)));
        match outcome {
            Ok((info, tools)) => report.push(json!({
                "server": entry.name,
                "reported_name": info.name,
                "reported_version": info.version,
                "tools": tools,
            })),
            Err(error) => {
                failures += 1;
                report.push(json!({"server": entry.name, "error": error.to_string()}));
            }
        }
    }
    if args.list.format == Format::Json {
        print_json(out, &report)?;
    } else {
        for item in &report {
            if let Some(error) = item.get("error") {
                writeln!(out, "{}: cannot list tools: {error}", item["server"])?;
                continue;
            }
            writeln!(out, "{}:", item["server"])?;
            for tool in item["tools"].as_array().into_iter().flatten() {
                writeln!(
                    out,
                    "  {} [{}] sha256 {}",
                    tool["name"], tool["status"], tool["fingerprint"]
                )?;
            }
        }
    }
    Ok(Outcome::from_success(failures == 0))
}

fn approve(args: &ApproveArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let config = load(&args.tooling)?;
    if !config.servers.iter().any(|entry| entry.name == args.server) {
        return Err(
            ToolingError::Usage(format!("{} is not a configured server", args.server)).into()
        );
    }
    let kind = if args.resource { ItemKind::Resource } else { ItemKind::Tool };
    let mut pins = open_pins()?;
    let approved = pins
        .approve(&args.server, kind, &args.name, Some(&args.fingerprint))
        .map_err(|error| ToolingError::failed("cannot approve", error))?;
    writeln!(out, "approved {} of {} at {approved}", args.name, args.server)?;
    Ok(Outcome::Success)
}

fn token(out: &mut dyn Write) -> Result<Outcome, CliError> {
    let (token, hash) = generate_token()
        .map_err(|error| ToolingError::failed("cannot read random bytes", error))?;
    writeln!(out, "token (shown once, give it to the client): {token}")?;
    writeln!(out, "sha256 (put it in the tooling file):       {hash}")?;
    Ok(Outcome::Success)
}

struct RecordedIncidents {
    files: Vec<PathBuf>,
}

impl IncidentSource for RecordedIncidents {
    fn list(&self, limit: usize) -> Result<Value, String> {
        let folded = history::fold(&self.files, None).map_err(|error| error.to_string())?;
        let incidents: Vec<Value> = folded
            .incidents
            .values()
            .take(limit)
            .filter_map(|story| serde_json::to_value(&story.incident).ok())
            .collect();
        Ok(json!({"incidents": incidents, "skipped_lines": folded.skipped}))
    }

    fn case_file(&self, id: &str) -> Result<Value, String> {
        let folded = history::fold(&self.files, Some(id)).map_err(|error| error.to_string())?;
        let story = folded.incidents.get(id).ok_or_else(|| "no incident has that id".to_owned())?;
        let ids: BTreeSet<String> =
            story.incident.members.iter().map(|member| member.finding.clone()).collect();
        let collected = history::findings_of(
            &self.files,
            &ids,
            story.incident.opened_at,
            story.incident.resolved_at,
        )
        .map_err(|error| error.to_string())?;
        Ok(json!({
            "incident": story.incident,
            "timeline": story.steps,
            "timeline_dropped": story.steps_dropped,
            "findings": collected.findings,
            "findings_dropped": collected.dropped,
        }))
    }
}

fn record_files(config: Option<&Path>) -> Vec<PathBuf> {
    let Ok(context) = Context::load(config) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for sink in &context.config.sinks {
        if let sysora_agent::SinkConfig::File { path, .. } = sink {
            for file in history::record_files(path) {
                if !files.contains(&file) {
                    files.push(file);
                }
            }
        }
    }
    files
}

fn serve(
    args: &ServeArgs,
    config_path: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let config = load(&args.tooling)?;
    let repository = args
        .repo
        .clone()
        .or_else(|| config.serve.repository.clone())
        .unwrap_or_else(|| PathBuf::from("."));
    let audit_path = config
        .serve
        .audit_log
        .clone()
        .unwrap_or_else(|| Locations::from_process().state_dir().join(AUDIT_FILE));
    let audit = JsonLinesAudit::open(&audit_path)
        .map_err(|error| ToolingError::failed("cannot open the audit log", error))?;
    let incidents = Arc::new(RecordedIncidents { files: record_files(config_path) });
    let built = ServerBuilder::new(Arc::new(audit))
        .add_tool(Box::new(IncidentsList(incidents.clone())))
        .and_then(|builder| builder.add_tool(Box::new(CaseFile(incidents))))
        .and_then(|builder| builder.add_tool(Box::new(CodeSearch(repository.clone()))))
        .and_then(|builder| builder.add_tool(Box::new(CodeLog(repository))))
        .map_err(|error| ToolingError::failed("cannot build the server", error))?;
    let core = Arc::new(built.build());
    if !args.http {
        serve_stdio(&core, std::io::stdin().lock(), std::io::stdout().lock())?;
        return Ok(Outcome::Success);
    }
    let server = HttpServer::bind(&config.serve, core)
        .map_err(|error| ToolingError::failed("cannot start the server", error))?;
    let address = server
        .local_addr()
        .map_err(|error| ToolingError::failed("cannot read the address", error))?;
    writeln!(
        out,
        "serving read-only MCP on http://{address}/mcp, audit log at {}",
        audit_path.display()
    )?;
    out.flush()?;
    for signal in [SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, server.stop_flag())?;
    }
    server.serve();
    let _ = server.stop_flag().load(Ordering::Relaxed);
    Ok(Outcome::Interrupted)
}
