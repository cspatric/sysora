use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Subcommand};
use sysora_code::{
    BlameOptions, DiscoveryOptions, LogOptions, ObjectId, RelativePath, Repository, SearchOptions,
    SymbolSearchOptions, SyntaxLimits, WorkspaceRoot, discover_worktree, outline_path,
    search_worktree, symbols_in_worktree,
};

use super::{ToolingError, print_json};
use crate::args::Format;
use crate::{CliError, Outcome};

const BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug, Args)]
pub struct RepoArgs {
    #[arg(
        long,
        value_name = "DIR",
        default_value = ".",
        help = "The repository or directory to read"
    )]
    pub repo: PathBuf,
    #[arg(long, value_enum, default_value_t = Format::Text, help = "Output format")]
    pub format: Format,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    #[arg(value_name = "PATTERN", help = "A regular expression, or a literal text with --literal")]
    pub pattern: String,
    #[arg(long, help = "Match the text literally")]
    pub literal: bool,
    #[arg(short = 'i', long, help = "Ignore case")]
    pub ignore_case: bool,
    #[arg(long, value_name = "PATH", help = "Search only below this relative path")]
    pub path: Option<String>,
    #[arg(long, default_value_t = 50, help = "Stop after this many matches")]
    pub max_matches: usize,
    #[command(flatten)]
    pub repo: RepoArgs,
}

#[derive(Debug, Args)]
pub struct SymbolsArgs {
    #[arg(value_name = "NAME", help = "Part of the symbol name, every symbol when absent")]
    pub name: Option<String>,
    #[arg(long, help = "Require the whole name to match")]
    pub exact: bool,
    #[arg(long, value_name = "PATH", help = "Search only below this relative path")]
    pub path: Option<String>,
    #[arg(long, default_value_t = 100, help = "Stop after this many symbols")]
    pub max_results: usize,
    #[command(flatten)]
    pub repo: RepoArgs,
}

#[derive(Debug, Args)]
pub struct OutlineArgs {
    #[arg(value_name = "FILE", help = "A file path relative to the repository")]
    pub file: String,
    #[command(flatten)]
    pub repo: RepoArgs,
}

#[derive(Debug, Args)]
pub struct BlameArgs {
    #[arg(value_name = "FILE", help = "A file path relative to the repository")]
    pub file: String,
    #[arg(long, value_name = "REV", default_value = "HEAD", help = "The revision to blame")]
    pub rev: String,
    #[command(flatten)]
    pub repo: RepoArgs,
}

#[derive(Debug, Args)]
pub struct LogArgs {
    #[arg(long, value_name = "PATH", help = "Only commits that touch this relative path")]
    pub path: Option<String>,
    #[arg(long, value_name = "REV", default_value = "HEAD", help = "Where to start")]
    pub rev: String,
    #[arg(short = 'n', long, default_value_t = 20, help = "Show at most this many commits")]
    pub count: usize,
    #[command(flatten)]
    pub repo: RepoArgs,
}

#[derive(Debug, Subcommand)]
pub enum CodeCommand {
    #[command(about = "Search the text of the files below a directory")]
    Search(SearchArgs),
    #[command(about = "Find functions, types and other definitions by name")]
    Symbols(SymbolsArgs),
    #[command(about = "List the definitions of one file")]
    Outline(OutlineArgs),
    #[command(about = "Show which commit last changed each line of a file")]
    Blame(BlameArgs),
    #[command(about = "List the commits that lead to a revision")]
    Log(LogArgs),
    #[command(about = "Find languages, manifests, tests, entry points and build commands")]
    Discover(RepoArgs),
}

fn failed(what: &'static str) -> impl FnOnce(sysora_code::RootError) -> ToolingError {
    move |source| ToolingError::failed(what, source)
}

fn open_root(repo: &RepoArgs) -> Result<WorkspaceRoot, ToolingError> {
    WorkspaceRoot::open(&repo.repo).map_err(failed("cannot open the directory"))
}

fn relative(text: &str) -> Result<RelativePath, ToolingError> {
    RelativePath::parse(text).map_err(|error| ToolingError::failed("invalid path", error))
}

fn optional_relative(text: Option<&str>) -> Result<Option<RelativePath>, ToolingError> {
    text.map(relative).transpose()
}

fn commit_of(repository: &Repository, rev: &str) -> Result<ObjectId, ToolingError> {
    repository
        .resolve_commit(rev)
        .map_err(|error| ToolingError::failed("cannot resolve the revision", error))
}

pub(crate) fn execute(command: CodeCommand, out: &mut dyn Write) -> Result<Outcome, CliError> {
    match command {
        CodeCommand::Search(args) => search(&args, out),
        CodeCommand::Symbols(args) => symbols(&args, out),
        CodeCommand::Outline(args) => outline(&args, out),
        CodeCommand::Blame(args) => blame(&args, out),
        CodeCommand::Log(args) => log(&args, out),
        CodeCommand::Discover(args) => discover(&args, out),
    }
}

fn search(args: &SearchArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let root = open_root(&args.repo)?;
    let options = SearchOptions {
        literal: args.literal,
        case_insensitive: args.ignore_case,
        max_matches: args.max_matches.clamp(1, 1000),
        path_prefix: optional_relative(args.path.as_deref())?,
        time_budget: Some(BUDGET),
        ..SearchOptions::default()
    };
    let outcome = search_worktree(&root, &args.pattern, &options)
        .map_err(|error| ToolingError::failed("search failed", error))?;
    if args.repo.format == Format::Json {
        print_json(out, &outcome)?;
    } else {
        for found in &outcome.matches {
            writeln!(out, "{}:{}:{}: {}", found.path, found.line, found.column, found.text)?;
        }
        writeln!(
            out,
            "{} matches in {} files scanned, {} binary, {} large and {} unreadable files skipped{}",
            outcome.matches.len(),
            outcome.files_scanned,
            outcome.skipped_binary,
            outcome.skipped_large,
            outcome.skipped_unreadable,
            outcome.truncated.map_or(String::new(), |why| format!(", stopped early: {why:?}")),
        )?;
    }
    Ok(Outcome::from_success(!outcome.matches.is_empty()))
}

fn symbols(args: &SymbolsArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let root = open_root(&args.repo)?;
    let options = SymbolSearchOptions {
        name: args.name.clone(),
        exact: args.exact,
        path_prefix: optional_relative(args.path.as_deref())?,
        max_results: args.max_results.clamp(1, 1000),
        ..SymbolSearchOptions::default()
    };
    let outcome = symbols_in_worktree(&root, &options)
        .map_err(|error| ToolingError::failed("symbol search failed", error))?;
    if args.repo.format == Format::Json {
        print_json(out, &outcome)?;
    } else {
        for found in &outcome.symbols {
            writeln!(
                out,
                "{}:{}: {:?} {}",
                found.path, found.symbol.start_line, found.symbol.kind, found.symbol.name
            )?;
        }
        writeln!(
            out,
            "{} symbols in {} parsed files ({} with syntax errors){}",
            outcome.symbols.len(),
            outcome.files_parsed,
            outcome.files_with_errors,
            outcome.truncated.map_or(String::new(), |why| format!(", stopped early: {why:?}")),
        )?;
        if !outcome.skipped_not_compiled.is_empty() {
            writeln!(
                out,
                "no grammar is compiled in for: {}",
                outcome
                    .skipped_not_compiled
                    .iter()
                    .map(|language| language.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
    }
    Ok(Outcome::Success)
}

fn outline(args: &OutlineArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let root = open_root(&args.repo)?;
    let path = relative(&args.file)?;
    let limits = SyntaxLimits::default();
    let source = root
        .read_file(&path, u64::try_from(limits.max_source_bytes).unwrap_or(u64::MAX))
        .map_err(failed("cannot read the file"))?;
    let outline = outline_path(&path, &source, &limits)
        .map_err(|error| ToolingError::failed("cannot outline the file", error))?;
    if args.repo.format == Format::Json {
        print_json(out, &outline)?;
    } else {
        for symbol in &outline.symbols {
            writeln!(
                out,
                "{}{}-{} {:?} {}",
                "  ".repeat(symbol.depth),
                symbol.start_line,
                symbol.end_line,
                symbol.kind,
                symbol.signature
            )?;
        }
        if outline.has_syntax_errors {
            writeln!(out, "note: the file has syntax errors, the outline may be incomplete")?;
        }
        if outline.truncated {
            writeln!(out, "note: the outline was cut at the symbol limit")?;
        }
    }
    Ok(Outcome::Success)
}

fn blame(args: &BlameArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let repository = Repository::open(&args.repo.repo)
        .map_err(|error| ToolingError::failed("cannot open the repository", error))?;
    let commit = commit_of(&repository, &args.rev)?;
    let options = BlameOptions { time_budget: Some(BUDGET), ..BlameOptions::default() };
    let outcome = repository
        .blame(&commit, &relative(&args.file)?, &options)
        .map_err(|error| ToolingError::failed("blame failed", error))?;
    if args.repo.format == Format::Json {
        print_json(out, &outcome)?;
    } else {
        for line in &outcome.lines {
            let (id, who) = line.commit.as_ref().map_or_else(
                || ("unknown".to_owned(), String::new()),
                |id| {
                    (
                        id.short(),
                        outcome
                            .commits
                            .get(id)
                            .map_or(String::new(), |commit| commit.author.name.clone()),
                    )
                },
            );
            writeln!(out, "{id:>8} {who:<20} {:>5} {}", line.line, line.text)?;
        }
        if !outcome.complete {
            writeln!(out, "note: the blame is incomplete, stopped: {:?}", outcome.stopped)?;
        }
    }
    Ok(Outcome::Success)
}

fn log(args: &LogArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let repository = Repository::open(&args.repo.repo)
        .map_err(|error| ToolingError::failed("cannot open the repository", error))?;
    let start = commit_of(&repository, &args.rev)?;
    let options = LogOptions {
        max_count: args.count.clamp(1, 1000),
        path: optional_relative(args.path.as_deref())?,
        time_budget: Some(BUDGET),
        ..LogOptions::default()
    };
    let outcome = repository
        .log(&start, &options)
        .map_err(|error| ToolingError::failed("log failed", error))?;
    if args.repo.format == Format::Json {
        print_json(out, &outcome)?;
    } else {
        for entry in &outcome.entries {
            writeln!(out, "{} {} {}", entry.id.short(), entry.author.name, entry.summary)?;
        }
        if outcome.truncated.is_some() || outcome.shallow_boundary {
            writeln!(
                out,
                "note: the history is cut: {:?}, shallow boundary: {}",
                outcome.truncated, outcome.shallow_boundary
            )?;
        }
    }
    Ok(Outcome::Success)
}

fn discover(args: &RepoArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let root = open_root(args)?;
    let discovery = discover_worktree(&root, &DiscoveryOptions::default())
        .map_err(failed("cannot read the directory"))?;
    if args.format == Format::Json {
        print_json(out, &discovery)?;
        return Ok(Outcome::Success);
    }
    writeln!(out, "files seen: {}", discovery.files_seen)?;
    for share in &discovery.languages {
        writeln!(out, "language {}: {} files", share.language.name(), share.files)?;
    }
    for manifest in &discovery.manifests {
        writeln!(out, "manifest {} ({})", manifest.path, manifest.system)?;
    }
    for entry in &discovery.entry_points {
        writeln!(out, "entry point {} ({})", entry.path, entry.evidence)?;
    }
    for (label, commands) in
        [("build", &discovery.build_commands), ("test", &discovery.test_commands)]
    {
        for command in commands {
            writeln!(
                out,
                "{label} command candidate `{}` from {} ({})",
                command.argv.join(" "),
                command.source,
                command.evidence
            )?;
        }
    }
    if discovery.truncated {
        writeln!(out, "note: the result is cut at its limits")?;
    }
    Ok(Outcome::Success)
}
