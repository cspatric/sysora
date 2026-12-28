use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sysora_agent::Config;
use sysora_models::{MANIFEST_FILE, MemoryBudget, ModelPack};
use sysora_telemetry::Timestamp;
use sysora_trust::{Keyring, PackSignature, SIGNATURE_FILE, check_pack};
use thiserror::Error;

use super::write_models;
use crate::args::InstallArgs;
use crate::backup::backup_path;
use crate::{CliError, Outcome};

const FILE_MODE: u32 = 0o644;
const DIRECTORY_MODE: u32 = 0o755;

#[derive(Debug, Error)]
pub enum InstallError {
    #[error("{} is the model directory already, so there is nothing to install", .0.display())]
    SameDirectory(PathBuf),
    #[error("{} is not a directory", .0.display())]
    NotADirectory(PathBuf),
    #[error("{} already holds files, pass --force to replace them (a backup is kept)", .0.display())]
    Occupied(PathBuf),
    #[error("the pack does not verify, so nothing was installed: {}", .0.join("; "))]
    Unverified(Vec<String>),
    #[error("the signature of the pack is not acceptable, so nothing was installed: {0}")]
    Signature(String),
    #[error("the copy of the pack does not verify, so nothing was installed: {}", .0.join("; "))]
    CopyDiffers(Vec<String>),
    #[error(
        "cannot write in {}, run the command as a user who can or set models.dir to a directory you own: {source}",
        path.display()
    )]
    NotWritable {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot {action} {}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

struct Staging {
    path: PathBuf,
    armed: bool,
}

impl Staging {
    fn create(target: &Path) -> Result<Self, InstallError> {
        let parent = parent_of(target);
        fs::create_dir_all(parent).map_err(|error| write_error("create", parent, parent, error))?;
        let name = target.file_name().unwrap_or_else(|| OsStr::new("models")).to_string_lossy();
        let path = parent.join(format!(".{name}.installing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).map_err(|error| write_error("create", &path, parent, error))?;
        Ok(Self { path, armed: true })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub(crate) fn install(
    config: &Config,
    args: &InstallArgs,
    now: Timestamp,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let keyring = config.trust.keyring()?;
    install_dir(config, &args.source, args.force, now, out, &keyring)
}

pub(crate) fn install_dir(
    config: &Config,
    from: &Path,
    force: bool,
    now: Timestamp,
    out: &mut dyn Write,
    keyring: &Keyring,
) -> Result<Outcome, CliError> {
    let target = config.models.dir.as_path();
    let source = ModelPack::open(from)?;
    require(failures(&source), InstallError::Unverified)?;
    let signed = check_signature(config, source.root(), keyring)?;
    if same_directory(source.root(), target) {
        return Err(InstallError::SameDirectory(target.to_path_buf()).into());
    }
    let occupied = occupied(target)?;
    if occupied && !force {
        return Err(InstallError::Occupied(target.to_path_buf()).into());
    }
    let mut staging = Staging::create(target)?;
    copy(&source, staging.path(), &signed)?;
    require(failures(&ModelPack::open(staging.path())?), InstallError::CopyDiffers)?;
    let backup = put_in_place(&mut staging, target, occupied, now)?;
    report(config, target, backup.as_deref(), out)?;
    if let PackSignature::Valid(id) = &signed {
        writeln!(out, "The manifest is signed by key {id}")?;
    }
    Ok(Outcome::Success)
}

fn failures(pack: &ModelPack) -> Vec<String> {
    pack.verify()
        .into_iter()
        .filter_map(|result| result.failure.map(|reason| format!("{}: {reason}", result.id)))
        .collect()
}

fn require(
    failures: Vec<String>,
    otherwise: fn(Vec<String>) -> InstallError,
) -> Result<(), InstallError> {
    if failures.is_empty() { Ok(()) } else { Err(otherwise(failures)) }
}

fn same_directory(source: &Path, target: &Path) -> bool {
    match (fs::canonicalize(source), fs::canonicalize(target)) {
        (Ok(source), Ok(target)) => source == target,
        _ => false,
    }
}

fn occupied(target: &Path) -> Result<bool, InstallError> {
    match fs::read_dir(target) {
        Ok(mut entries) => Ok(entries.next().is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
            Err(InstallError::NotADirectory(target.to_path_buf()))
        }
        Err(error) => Err(io_error("read", target, error)),
    }
}

fn check_signature(
    config: &Config,
    source: &Path,
    keyring: &Keyring,
) -> Result<PackSignature, CliError> {
    let outcome = check_pack(source, keyring);
    if outcome.is_acceptable(config.trust.require_signed_models) {
        return Ok(outcome);
    }
    let reason = match &outcome {
        PackSignature::Unsigned => {
            "it has no manifest.toml.sig and trust.require_signed_models is set".to_owned()
        }
        PackSignature::Unchecked => {
            "trust.require_signed_models is set and trust.keys lists no key".to_owned()
        }
        PackSignature::Invalid(reason) => reason.to_string(),
        PackSignature::Unreadable(reason) => reason.clone(),
        PackSignature::Valid(_) => String::new(),
    };
    Err(InstallError::Signature(reason).into())
}

fn copy(source: &ModelPack, staging: &Path, signed: &PackSignature) -> Result<(), InstallError> {
    let signature = (*signed != PackSignature::Unsigned).then_some(SIGNATURE_FILE);
    let names: BTreeSet<&str> = std::iter::once(MANIFEST_FILE)
        .chain(signature)
        .chain(source.manifest().models.iter().map(|entry| entry.file.as_str()))
        .collect();
    for name in names {
        let from = source.root().join(name);
        let to = staging.join(name);
        fs::copy(&from, &to).map_err(|error| io_error("copy", &from, error))?;
        fs::set_permissions(&to, fs::Permissions::from_mode(FILE_MODE))
            .map_err(|error| io_error("set the mode of", &to, error))?;
        File::open(&to)
            .and_then(|file| file.sync_all())
            .map_err(|error| io_error("write", &to, error))?;
    }
    fs::set_permissions(staging, fs::Permissions::from_mode(DIRECTORY_MODE))
        .map_err(|error| io_error("set the mode of", staging, error))
}

fn put_in_place(
    staging: &mut Staging,
    target: &Path,
    occupied: bool,
    now: Timestamp,
) -> Result<Option<PathBuf>, InstallError> {
    let parent = parent_of(target);
    let backup = if occupied {
        let backup = backup_path(target, now);
        fs::rename(target, &backup).map_err(|error| write_error("move", target, parent, error))?;
        Some(backup)
    } else {
        None
    };
    if let Err(error) = fs::rename(staging.path(), target) {
        if let Some(backup) = &backup {
            let _ = fs::rename(backup, target);
        }
        return Err(write_error("move", staging.path(), parent, error));
    }
    staging.disarm();
    Ok(backup)
}

fn parent_of(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn report(
    config: &Config,
    target: &Path,
    backup: Option<&Path>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let installed = ModelPack::open(target)?;
    let manifest = installed.manifest();
    let count = manifest.models.len();
    let noun = if count == 1 { "model" } else { "models" };
    writeln!(
        out,
        "Installed {} {} ({count} {noun}) in {}",
        manifest.name,
        manifest.version,
        target.display()
    )?;
    if let Some(backup) = backup {
        writeln!(out, "Kept the previous pack as {}", backup.display())?;
    }
    if !config.models.enabled {
        writeln!(out, "models.enabled is false, so the agent does not load this pack")?;
    }
    let loaded = installed.load_at(
        MemoryBudget::from_megabytes(config.models.memory_budget_mb),
        config.agent.interval,
    );
    write_models(out, manifest, &loaded.summary())
}

fn io_error(action: &'static str, path: &Path, source: io::Error) -> InstallError {
    InstallError::Io { action, path: path.to_path_buf(), source }
}

fn write_error(
    action: &'static str,
    path: &Path,
    directory: &Path,
    source: io::Error,
) -> InstallError {
    if source.kind() == io::ErrorKind::PermissionDenied {
        InstallError::NotWritable { path: directory.to_path_buf(), source }
    } else {
        io_error(action, path, source)
    }
}

#[cfg(test)]
mod tests;
