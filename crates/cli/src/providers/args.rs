use std::path::PathBuf;

use clap::{Args, Subcommand, ValueHint};

const KINDS: [&str; 5] = ["openai", "ollama", "anthropic", "bedrock", "gguf"];
const CLASSES: [&str; 3] = ["local", "private", "external"];
const CEILINGS: [&str; 3] = ["aggregate", "identifying", "restricted"];

#[derive(Debug, Subcommand)]
pub enum ProviderCommand {
    #[command(about = "Add a provider to the providers file, asking what is missing")]
    Add(Box<ProviderAddArgs>),
    #[command(about = "List the configured providers")]
    List(JsonArgs),
    #[command(about = "Show one provider and the roles that use it")]
    Show(ProviderNameArgs),
    #[command(about = "Remove a provider that no role uses")]
    Remove(ProviderRemoveArgs),
    #[command(about = "Check one provider, or all of them: health, capabilities, a tiny request")]
    Test(ProviderTestArgs),
}

#[derive(Debug, Subcommand)]
pub enum AgentRoleCommand {
    #[command(about = "Bind an agent role to a provider, with budgets and fallbacks")]
    Set(AgentSetArgs),
    #[command(about = "Show the agent roles")]
    Show(JsonArgs),
}

#[derive(Debug, Args)]
pub struct JsonArgs {
    #[arg(long, help = "Print JSON")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ProviderNameArgs {
    #[arg(value_name = "NAME")]
    pub name: String,
    #[arg(long, help = "Print JSON")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ProviderRemoveArgs {
    #[arg(value_name = "NAME")]
    pub name: String,
    #[arg(long, help = "Show the result and write nothing")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct ProviderTestArgs {
    #[arg(value_name = "NAME", help = "The provider to test (default: all of them)")]
    pub name: Option<String>,
    #[arg(long, help = "Do not send the tiny request, only check health and capabilities")]
    pub no_request: bool,
    #[arg(long, help = "Print JSON")]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum TestCommand {
    #[command(about = "Check one provider, or all of them: health, capabilities, a tiny request")]
    Test(ProviderTestArgs),
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct ProviderAddArgs {
    #[arg(value_name = "NAME")]
    pub name: String,
    #[arg(long, value_parser = KINDS, help = "Kind of provider (asked when missing)")]
    pub kind: Option<String>,
    #[arg(long, value_parser = CLASSES, help = "Where the data goes: local, private or external")]
    pub class: Option<String>,
    #[arg(long, help = "Model name, or the alias for a GGUF model")]
    pub model: Option<String>,
    #[arg(long, value_name = "URL", help = "Endpoint URL")]
    pub endpoint: Option<String>,
    #[arg(
        long,
        value_name = "REF",
        help = "Reference to the API key: env:NAME, file:/path or credential:NAME"
    )]
    pub api_key: Option<String>,
    #[arg(long, help = "AWS region (bedrock)")]
    pub region: Option<String>,
    #[arg(long, value_name = "REF", help = "Reference to the access key id (bedrock)")]
    pub access_key_id: Option<String>,
    #[arg(long, value_name = "REF", help = "Reference to the secret access key (bedrock)")]
    pub secret_access_key: Option<String>,
    #[arg(long, value_name = "REF", help = "Reference to the session token (bedrock)")]
    pub session_token: Option<String>,
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help = "llama-server binary (gguf)")]
    pub binary: Option<PathBuf>,
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help = "GGUF model file (gguf)")]
    pub model_file: Option<PathBuf>,
    #[arg(
        long,
        value_name = "HEX",
        help = "SHA-256 of the model file (computed from the file when missing)"
    )]
    pub model_sha256: Option<String>,
    #[arg(long, value_name = "TOKENS", help = "Context window of the model")]
    pub context_window: Option<u32>,
    #[arg(long, value_parser = CEILINGS, help = "Highest sensitivity this provider may receive")]
    pub max_sensitivity: Option<String>,
    #[arg(long, value_name = "SECONDS", help = "Call timeout")]
    pub timeout_seconds: Option<u64>,
    #[arg(long, help = "Replace a provider of the same name")]
    pub replace: bool,
    #[arg(long, help = "Ask nothing: use the options only")]
    pub non_interactive: bool,
    #[arg(long, help = "Show the file that would be written and write nothing")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct AgentSetArgs {
    #[arg(value_name = "ROLE")]
    pub role: String,
    #[arg(long, value_name = "NAME", help = "The provider that serves this role")]
    pub provider: String,
    #[arg(long, help = "A model name that replaces the one of the provider")]
    pub model: Option<String>,
    #[arg(long, value_name = "TOKENS")]
    pub max_input_tokens: Option<u32>,
    #[arg(long, value_name = "TOKENS")]
    pub max_output_tokens: Option<u32>,
    #[arg(long, value_name = "TOKENS", help = "Tokens the role may use in one session")]
    pub session_tokens: Option<u64>,
    #[arg(
        long = "fallback",
        value_name = "NAME",
        help = "A provider to try when this one fails, in order (repeatable)"
    )]
    pub fallbacks: Vec<String>,
    #[arg(long, help = "Show the file that would be written and write nothing")]
    pub dry_run: bool,
}
