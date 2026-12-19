use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use sysora_agent::Config;
use sysora_models::MemoryBudget;
use sysora_registry::{
    Cache, Fetcher, Limits, Origin, PullError, PullOptions, Pulled, Remote, Source, pull_archive,
    pull_directory, pull_remote,
};
use sysora_telemetry::{Timestamp, count_as_f64};
use sysora_trust::PackSignature;

use super::install::install_dir;
use crate::args::PullArgs;
use crate::render;
use crate::{CliError, Outcome};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn create(target: &Path) -> Result<Self, CliError> {
        let parent = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let write = |path: &Path, source| CliError::Write { path: path.to_path_buf(), source };
        fs::create_dir_all(parent).map_err(|error| write(parent, error))?;
        let name = target.file_name().unwrap_or_else(|| OsStr::new("models")).to_string_lossy();
        let path = parent.join(format!(".{name}.pulling-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).map_err(|error| write(&path, error))?;
        Ok(Self { path })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn limits(config: &Config) -> Limits {
    let budget = MemoryBudget::from_megabytes(config.models.memory_budget_mb).bytes();
    Limits::for_budget(u64::try_from(budget).unwrap_or(u64::MAX))
}

#[cfg(feature = "registry-http")]
#[allow(clippy::unnecessary_wraps)]
fn network(remote: &Remote, options: &PullOptions) -> Option<Box<dyn Fetcher>> {
    Some(Box::new(sysora_registry::HttpFetcher::new(
        remote.clone(),
        options.allowed_hosts.clone(),
        options.timeout,
    )))
}

#[cfg(not(feature = "registry-http"))]
fn network(_: &Remote, _: &PullOptions) -> Option<Box<dyn Fetcher>> {
    None
}

fn fetch(
    source: &Source,
    revision: Option<&str>,
    options: &PullOptions,
    scratch: &Path,
) -> Result<Pulled, PullError> {
    match source {
        Source::Directory(path) => pull_directory(path, options, scratch),
        Source::Archive(path) => pull_archive(path, options, scratch),
        Source::Remote(remote) => {
            let revision = revision.ok_or(PullError::RevisionRequired)?;
            let mut fetcher = network(remote, options);
            let choice: Option<&mut dyn Fetcher> = match fetcher.as_mut() {
                Some(boxed) => Some(&mut **boxed),
                None => None,
            };
            pull_remote(remote, revision, choice, options, scratch)
        }
    }
}

fn origin(origin: Origin) -> &'static str {
    match origin {
        Origin::Local => "local",
        Origin::Network => "network",
        Origin::Cache => "cache",
    }
}

fn write_report(out: &mut dyn Write, args: &PullArgs, pulled: &Pulled) -> Result<(), CliError> {
    let revision = args.revision.as_deref().map_or_else(String::new, |rev| format!(" at {rev}"));
    writeln!(
        out,
        "Pulled {}{revision}: {} files, {} from {}",
        args.source,
        pulled.files.len(),
        render::bytes(count_as_f64(usize::try_from(pulled.bytes).unwrap_or(usize::MAX))),
        origin(pulled.origin)
    )?;
    writeln!(out, "manifest sha256  {}", pulled.manifest_sha256)?;
    match &pulled.signature {
        PackSignature::Valid(id) => writeln!(out, "signature        valid, key {id}")?,
        _ => writeln!(out, "signature        none, accepted by the digest of the manifest")?,
    }
    Ok(())
}

pub(crate) fn pull(
    config: &Config,
    args: &PullArgs,
    now: Timestamp,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if args.allow_unsigned && config.trust.require_signed_models {
        return Err(PullError::Signature(
            "--allow-unsigned cannot be used while trust.require_signed_models is set".to_owned(),
        )
        .into());
    }
    let mut trust = config.trust.clone();
    trust.keys.extend(args.trusted_keys.iter().cloned());
    let keyring = trust.keyring()?;
    let source = Source::parse(&args.source, args.revision.as_deref())?;
    let mut options = PullOptions::new(limits(config), keyring.clone());
    options.allow_unsigned.clone_from(&args.manifest_sha256);
    options.cache = args.cache_dir.as_ref().map(Cache::new);
    options.offline = args.offline;
    options.allowed_hosts.clone_from(&args.allowed_hosts);
    let scratch = Scratch::create(&config.models.dir)?;
    let pulled = fetch(&source, args.revision.as_deref(), &options, &scratch.path)?;
    write_report(out, args, &pulled)?;
    install_dir(config, &scratch.path, args.force, now, out, &keyring)
}
