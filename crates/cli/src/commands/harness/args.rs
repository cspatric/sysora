use std::path::PathBuf;

use clap::{Args, Subcommand};

#[derive(Debug, Args)]
pub struct DirArgs {
    #[arg(
        long,
        value_name = "DIR",
        help = "The audit directory, the default is next to the state of the agent"
    )]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct VerifyArgs {
    #[command(flatten)]
    pub dir: DirArgs,
    #[arg(
        long,
        value_name = "FILE",
        help = "A file that holds the root key in hex, as `audit init` printed it"
    )]
    pub key_file: PathBuf,
    #[arg(long, help = "Print the report as JSON")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    #[command(flatten)]
    pub dir: DirArgs,
    #[arg(long, default_value_t = 20, help = "How many of the newest entries to show")]
    pub last: usize,
    #[arg(long, value_name = "KIND", help = "Only entries of this kind")]
    pub kind: Option<String>,
    #[arg(long, value_name = "ID", help = "Only entries of this session")]
    pub session: Option<String>,
    #[arg(long, help = "Print the entries as JSON lines")]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum AuditCommand {
    #[command(about = "Create a chain and print its root key once")]
    Init(DirArgs),
    #[command(about = "Verify the whole chain with the root key")]
    Verify(VerifyArgs),
    #[command(about = "Show the newest entries")]
    Show(ShowArgs),
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    #[arg(value_name = "FILE")]
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct SimulateArgs {
    #[arg(value_name = "FILE")]
    pub file: PathBuf,
    #[arg(value_name = "CALLS")]
    pub calls: PathBuf,
    #[arg(long, default_value = "operator", help = "The role for calls that do not name one")]
    pub role: String,
}

#[derive(Debug, Args)]
pub struct ShowPolicyArgs {
    #[arg(
        long,
        help = "Accept a policy file that the current user owns, for a user level installation"
    )]
    pub allow_user_owned: bool,
}

#[derive(Debug, Subcommand)]
pub enum PolicyCommand {
    #[command(about = "Parse a policy file strictly and say what it allows")]
    Check(CheckArgs),
    #[command(about = "Say what a policy would decide for the calls in a JSON file")]
    Simulate(SimulateArgs),
    #[command(about = "Load the policy that is in force, with the full trust checks")]
    Show(ShowPolicyArgs),
}

#[derive(Debug, Args)]
pub struct ActionArgs {
    #[arg(value_name = "ACTION")]
    pub name: String,
    #[arg(long, value_name = "JSON", help = "The parameters of the action as a JSON object")]
    pub params: String,
    #[arg(long, default_value = "operator", help = "The role to act as")]
    pub role: String,
    #[arg(long, help = "Accept a policy file that the current user owns")]
    pub allow_user_owned: bool,
    #[arg(long, value_name = "DIR", help = "The directory of the executor")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    #[command(flatten)]
    pub action: ActionArgs,
    #[arg(
        long,
        value_name = "HASH",
        help = "Approve the action with this hash, as `dry-run` printed it"
    )]
    pub approve: Option<String>,
}

#[derive(Debug, Args)]
pub struct RollbackArgs {
    #[arg(value_name = "RECORD")]
    pub record: String,
    #[arg(long, default_value = "operator")]
    pub role: String,
    #[arg(long)]
    pub allow_user_owned: bool,
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum ActionCommand {
    #[command(about = "List the actions of the catalog")]
    List,
    #[command(about = "Show what an action would change and change nothing")]
    DryRun(ActionArgs),
    #[command(about = "Apply an action if the policy allows it")]
    Apply(ApplyArgs),
    #[command(about = "Restore the previous value recorded by an applied action")]
    Rollback(RollbackArgs),
}

#[derive(Debug, Args)]
pub struct SessionIdArgs {
    #[arg(value_name = "ID")]
    pub id: String,
    #[arg(long, value_name = "DIR", help = "The sessions directory")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ResumeArgs {
    #[command(flatten)]
    pub session: SessionIdArgs,
    #[arg(long, value_name = "APPROVAL", help = "Approve a pending approval by its id")]
    pub approve: Vec<String>,
    #[arg(long, value_name = "APPROVAL", help = "Deny a pending approval by its id")]
    pub deny: Vec<String>,
    #[arg(long, default_value = "operator", help = "The role for the approvals")]
    pub role: String,
    #[arg(long, help = "Accept a policy file that the current user owns")]
    pub allow_user_owned: bool,
    #[arg(long, value_name = "DIR", help = "The audit directory")]
    pub audit_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SessionListArgs {
    #[arg(long, value_name = "DIR", help = "The sessions directory")]
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    #[command(about = "List the sessions on this host")]
    List(SessionListArgs),
    #[command(about = "Show the state of one session")]
    Show(SessionIdArgs),
    #[command(about = "Apply approvals and run the approved calls of a session")]
    Resume(ResumeArgs),
    #[command(about = "Ask a session to stop, from any process")]
    Cancel(SessionIdArgs),
}
