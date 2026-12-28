use std::path::PathBuf;

use clap::{Args, Subcommand, ValueHint};

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct FixCommand {
    #[command(subcommand)]
    pub subcommand: Option<FixSubcommand>,
    #[command(flatten)]
    pub run: FixArgs,
}

#[derive(Debug, Subcommand)]
pub enum FixSubcommand {
    #[command(
        about = "Generate small repositories with a known defect, score the baselines and, with a provider, the model"
    )]
    Eval(EvalArgs),
}

#[derive(Debug, Args)]
pub struct EvalArgs {
    #[arg(
        long,
        value_name = "DIR",
        required = true,
        value_hint = ValueHint::DirPath,
        help = "Where the repositories and the results are written, a directory that does not exist yet or is empty"
    )]
    pub output: PathBuf,
    #[arg(
        long,
        value_name = "NAME",
        help = "Also run the model arm through this provider: the generated incidents and the code of the generated repositories are sent to it"
    )]
    pub provider: Option<String>,
    #[arg(long, help = "Print the result as JSON")]
    pub json: bool,
    #[command(flatten)]
    pub tests: TestArgs,
    #[command(flatten)]
    pub limits: LimitArgs,
    #[command(flatten)]
    pub infra: InfraArgs,
}

#[derive(Debug, Args)]
pub struct TargetArgs {
    #[arg(
        long,
        value_name = "PATH",
        required = true,
        value_hint = ValueHint::DirPath,
        help = "The repository to fix. It is only read: all work happens in a private copy of it"
    )]
    pub repo: Option<PathBuf>,
    #[arg(
        long,
        value_name = "REV",
        help = "A commit, tag or branch of a Git repository to fix, HEAD by default. Only committed files are copied"
    )]
    pub rev: Option<String>,
    #[arg(
        long,
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "Where the private copies are made, a directory that neither holds nor lies inside the repository (default: next to the state of the agent)"
    )]
    pub workspace_root: Option<PathBuf>,
    #[arg(
        long,
        value_name = "DIR",
        value_hint = ValueHint::DirPath,
        help = "Where the patch and the reports are written, outside the repository (default: next to the state of the agent)"
    )]
    pub output: Option<PathBuf>,
    #[arg(long, help = "Keep the private copies after the run and print where they are")]
    pub keep_workspace: bool,
}

#[derive(Debug, Args)]
pub struct TestArgs {
    #[arg(
        long,
        value_name = "ID",
        help = "Run this discovered test command (see the dry run for the ids), the first one by default"
    )]
    pub test_id: Option<String>,
    #[arg(
        long,
        value_name = "N",
        help = "Runs of the tests on the original and on the patched code (default 3)"
    )]
    pub repetitions: Option<u32>,
    #[arg(
        long,
        value_name = "N",
        help = "Seed of the test runs, exported as SYSORA_TEST_SEED (default 1)"
    )]
    pub seed: Option<u64>,
    #[arg(
        long,
        value_name = "SECONDS",
        help = "Most time for the runs on the original code (default 600)"
    )]
    pub measure_seconds: Option<u64>,
    #[arg(long, value_name = "SECONDS", help = "Wall clock limit of one test run (default 300)")]
    pub test_timeout: Option<u64>,
    #[arg(long, value_name = "MIB", help = "Memory limit of one test run (default 2048)")]
    pub test_memory: Option<u64>,
    #[arg(
        long = "read-only",
        value_name = "PATH",
        value_hint = ValueHint::AnyPath,
        help = "An extra path the tests can read, such as a toolchain directory (repeatable)"
    )]
    pub read_only: Vec<PathBuf>,
    #[arg(
        long = "env",
        value_name = "NAME=VALUE",
        help = "An environment variable for the tests, such as PATH or HOME (repeatable)"
    )]
    pub env: Vec<String>,
    #[arg(
        long = "program-alias",
        value_name = "NAME=PROGRAM",
        help = "Run PROGRAM where a test command names NAME, such as python=python3 (repeatable)"
    )]
    pub program_alias: Vec<String>,
    #[arg(
        long,
        value_name = "TIER",
        default_value = "namespace",
        help = "The weakest sandbox tier the tests may run in: process, namespace or microvm. Without it the tests are not run"
    )]
    pub tier: String,
}

#[derive(Debug, Args)]
pub struct LimitArgs {
    #[arg(long, value_name = "N", help = "Most model steps (default 24)")]
    pub max_steps: Option<u32>,
    #[arg(long, value_name = "N", help = "Most tool calls (default 60)")]
    pub max_tool_calls: Option<u32>,
    #[arg(long, value_name = "N", help = "Most tokens in the session (default 200000)")]
    pub max_tokens: Option<u64>,
    #[arg(long, value_name = "SECONDS", help = "Most wall time in the session (default 1200)")]
    pub wall_seconds: Option<u64>,
    #[arg(long, value_name = "N", help = "Most test runs the model may start (default 12)")]
    pub max_test_runs: Option<u32>,
}

#[derive(Debug, Args)]
pub struct PermissionArgs {
    #[arg(
        long = "write-prefix",
        value_name = "PATH",
        help = "Let the model change files under this path of the repository only, such as /src (repeatable, default: any path)"
    )]
    pub write_prefix: Vec<String>,
    #[arg(
        long,
        help = "Let the model change CI, build and dependency files, which are refused by default"
    )]
    pub allow_protected: bool,
    #[arg(long, help = "Let the model change file modes, which is refused by default")]
    pub allow_mode_changes: bool,
}

#[derive(Debug, Args)]
pub struct InfraArgs {
    #[arg(
        long,
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help = "An operator policy file that defines the role coder (default: a built-in policy that allows the tools of the role and nothing else)"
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
}

#[derive(Debug, Args)]
pub struct FixArgs {
    #[arg(
        value_name = "CASE",
        required = true,
        value_hint = ValueHint::FilePath,
        help = "A case file or any JSON document about the incident, `-` for standard input, or a plain description of the defect"
    )]
    pub case: Option<String>,
    #[command(flatten)]
    pub target: TargetArgs,
    #[command(flatten)]
    pub tests: TestArgs,
    #[command(flatten)]
    pub limits: LimitArgs,
    #[command(flatten)]
    pub permissions: PermissionArgs,
    #[command(flatten)]
    pub infra: InfraArgs,
    #[arg(
        long,
        help = "Prepare and show what would be sent and run, send nothing, run nothing and write nothing but a private copy that is removed again"
    )]
    pub dry_run: bool,
    #[arg(long, help = "Print the report as JSON")]
    pub json: bool,
}
