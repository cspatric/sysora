use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Format {
    #[default]
    Text,
    Json,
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
        help = "Configuration file (default: /etc/sysora/sysora.toml when it exists)"
    )]
    pub config: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Run the agent until it receives SIGINT or SIGTERM")]
    Run,
    #[command(about = "Collect twice and print what the collectors see right now")]
    Snapshot(SnapshotArgs),
    #[command(about = "Print the status file written by a running agent")]
    Status(FormatArgs),
    #[command(about = "Exit 0 when the agent is running and its status is fresh")]
    Health,
    #[command(about = "Check the configuration, the host and the installed models")]
    Doctor,
    #[command(about = "Inspect the configuration")]
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(about = "Inspect the installed model pack")]
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
    #[command(about = "Run the analysis again over a recorded trace")]
    Replay(TraceArgs),
    #[command(about = "Summarise a recorded trace")]
    Trace(TraceArgs),
    #[command(about = "Print the version")]
    Version,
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
    #[arg(value_name = "TRACE", help = "Trace file written by the recorder")]
    pub trace: PathBuf,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Args)]
pub struct FormatArgs {
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    #[command(about = "Validate the configuration")]
    Check,
    #[command(about = "Print the effective configuration as TOML")]
    Show,
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    #[command(about = "List the models of the installed pack")]
    List,
    #[command(about = "Verify the digest of every model file")]
    Verify,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use clap::{CommandFactory, Parser};

    use super::{Cli, Command, ConfigCommand, Format, ModelsCommand};

    fn parse(arguments: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("sysora").chain(arguments.iter().copied())).unwrap()
    }

    #[test]
    fn the_command_line_definition_is_consistent() {
        Cli::command().debug_assert();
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
