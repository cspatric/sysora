use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use sysora_models::{Manifest, ModelPack, sha256_hex};
use sysora_trust::{Keyring, MANIFEST_FILE, PackSignature, SIGNATURE_FILE, check_pack};

use crate::source::Remote;
use crate::{
    Cache, DirFetcher, Fetcher, Limits, MANIFEST_LIMIT, PullError, SIGNATURE_LIMIT, unpack,
};

#[derive(Clone, Debug)]
pub struct PullOptions {
    pub limits: Limits,
    pub keyring: Keyring,
    pub allow_unsigned: Option<String>,
    pub cache: Option<Cache>,
    pub offline: bool,
    pub allowed_hosts: Vec<String>,
    pub timeout: Duration,
}

impl PullOptions {
    pub fn new(limits: Limits, keyring: Keyring) -> Self {
        Self {
            limits,
            keyring,
            allow_unsigned: None,
            cache: None,
            offline: false,
            allowed_hosts: Vec::new(),
            timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Local,
    Network,
    Cache,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pulled {
    pub manifest_sha256: String,
    pub signature: PackSignature,
    pub files: Vec<(String, u64)>,
    pub bytes: u64,
    pub origin: Origin,
}

fn plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn create(path: &Path) -> Result<File, PullError> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| PullError::io("create", path, error))
}

fn fetch_to(
    fetcher: &mut dyn Fetcher,
    name: &str,
    limit: u64,
    staging: &Path,
) -> Result<u64, PullError> {
    let path = staging.join(name);
    let mut file = create(&path)?;
    let outcome = fetcher.fetch(name, limit, &mut file).and_then(|size| {
        file.flush().map_err(|error| PullError::io("write", &path, error))?;
        file.sync_all().map_err(|error| PullError::io("write", &path, error))?;
        Ok(size)
    });
    if outcome.is_err() {
        let _ = fs::remove_file(&path);
    }
    outcome
}

fn policy(staging: &Path, options: &PullOptions) -> Result<(PackSignature, String), PullError> {
    let manifest = fs::read(staging.join(MANIFEST_FILE))
        .map_err(|error| PullError::io("read", staging.join(MANIFEST_FILE), error))?;
    let digest = sha256_hex(&manifest);
    let outcome = check_pack(staging, &options.keyring);
    match &outcome {
        PackSignature::Valid(_) => Ok((outcome, digest)),
        PackSignature::Invalid(reason) => Err(PullError::Signature(reason.to_string())),
        PackSignature::Unreadable(reason) => Err(PullError::Signature(reason.clone())),
        PackSignature::Unsigned | PackSignature::Unchecked => match &options.allow_unsigned {
            Some(expected) if expected.eq_ignore_ascii_case(&digest) => Ok((outcome, digest)),
            Some(expected) => Err(PullError::ManifestDigest { expected: expected.clone(), found: digest }),
            None if outcome == PackSignature::Unchecked => Err(PullError::Signature(
                "the pack is signed and no trusted key was given: add one with --trusted-key or trust.keys".to_owned(),
            )),
            None => Err(PullError::Unsigned),
        },
    }
}

fn verify_hashes(staging: &Path) -> Result<(), PullError> {
    let pack = ModelPack::open(staging).map_err(|error| PullError::Manifest(error.to_string()))?;
    let failures: Vec<String> = pack
        .verify()
        .into_iter()
        .filter_map(|result| result.failure.map(|reason| format!("{}: {reason}", result.id)))
        .collect();
    if failures.is_empty() { Ok(()) } else { Err(PullError::Hashes(failures)) }
}

fn listed_files(staging: &Path) -> Result<Vec<String>, PullError> {
    let text = fs::read_to_string(staging.join(MANIFEST_FILE))
        .map_err(|error| PullError::Manifest(error.to_string()))?;
    let manifest =
        Manifest::parse(&text).map_err(|error| PullError::Manifest(error.to_string()))?;
    let mut names: Vec<String> = Vec::new();
    for entry in &manifest.models {
        if !plain_file_name(&entry.file) {
            return Err(PullError::FileName(entry.file.clone()));
        }
        if !names.contains(&entry.file) {
            names.push(entry.file.clone());
        }
    }
    Ok(names)
}

fn summarize(
    staging: &Path,
    origin: Origin,
    signature: PackSignature,
    digest: String,
) -> Result<Pulled, PullError> {
    let mut files = Vec::new();
    let mut bytes = 0;
    let mut names = vec![MANIFEST_FILE.to_owned()];
    if signature != PackSignature::Unsigned {
        names.push(SIGNATURE_FILE.to_owned());
    }
    names.extend(listed_files(staging)?);
    for name in names {
        let size = fs::metadata(staging.join(&name))
            .map_err(|error| PullError::io("read", staging.join(&name), error))?
            .len();
        bytes += size;
        files.push((name, size));
    }
    Ok(Pulled { manifest_sha256: digest, signature, files, bytes, origin })
}

pub fn stage(
    fetcher: &mut dyn Fetcher,
    options: &PullOptions,
    staging: &Path,
    origin: Origin,
) -> Result<Pulled, PullError> {
    let limits = &options.limits;
    fetch_to(fetcher, MANIFEST_FILE, MANIFEST_LIMIT.min(limits.max_file_bytes), staging)?;
    match fetch_to(fetcher, SIGNATURE_FILE, SIGNATURE_LIMIT, staging) {
        Ok(_) | Err(PullError::NotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    let (signature, digest) = policy(staging, options)?;
    let names = listed_files(staging)?;
    if names.len() > limits.max_files {
        return Err(PullError::Manifest(format!(
            "the manifest lists more than {} files",
            limits.max_files
        )));
    }
    let mut declared = 0_u64;
    for name in &names {
        if let Some(size) = fetcher.size(name)? {
            if size > limits.max_file_bytes {
                return Err(PullError::TooLarge {
                    name: name.clone(),
                    limit: limits.max_file_bytes,
                });
            }
            declared = declared.saturating_add(size);
        }
    }
    if declared > limits.max_total_bytes {
        return Err(PullError::Budget { total: declared, limit: limits.max_total_bytes });
    }
    let mut total = 0_u64;
    for name in &names {
        let room = limits.max_total_bytes.saturating_sub(total).min(limits.max_file_bytes);
        total += fetch_to(fetcher, name, room, staging)?;
    }
    verify_hashes(staging)?;
    summarize(staging, origin, signature, digest)
}

pub fn pull_archive(
    path: &Path,
    options: &PullOptions,
    staging: &Path,
) -> Result<Pulled, PullError> {
    let file = File::open(path).map_err(|error| PullError::io("read", path, error))?;
    unpack(file, staging, &options.limits)?;
    let (signature, digest) = policy(staging, options)?;
    verify_hashes(staging)?;
    summarize(staging, Origin::Local, signature, digest)
}

pub fn pull_remote(
    remote: &Remote,
    revision: &str,
    fetcher: Option<&mut dyn Fetcher>,
    options: &PullOptions,
    staging: &Path,
) -> Result<Pulled, PullError> {
    let entry = options.cache.as_ref().map(|cache| (cache, cache.entry(remote.label(), revision)));
    if let Some((cache, path)) = &entry
        && cache.restore(path, staging)?
    {
        let restored = policy(staging, options).and_then(|(signature, digest)| {
            verify_hashes(staging)?;
            summarize(staging, Origin::Cache, signature, digest)
        });
        if let Ok(pulled) = restored {
            return Ok(pulled);
        }
        cache.discard(path);
        clear(staging)?;
    }
    if options.offline {
        return Err(PullError::NotCached(format!("{} at {revision}", remote.label())));
    }
    let fetcher = fetcher.ok_or_else(|| {
        PullError::Source("this build has no network support: build with the registry-http feature or pull from a directory or an archive".to_owned())
    })?;
    let pulled = stage(fetcher, options, staging, Origin::Network)?;
    if let Some((cache, path)) = &entry {
        cache.store(path, staging)?;
    }
    Ok(pulled)
}

fn clear(staging: &Path) -> Result<(), PullError> {
    for entry in fs::read_dir(staging).map_err(|error| PullError::io("read", staging, error))? {
        let entry = entry.map_err(|error| PullError::io("read", staging, error))?;
        fs::remove_file(entry.path())
            .map_err(|error| PullError::io("remove", entry.path(), error))?;
    }
    Ok(())
}

pub fn pull_directory(
    root: &Path,
    options: &PullOptions,
    staging: &Path,
) -> Result<Pulled, PullError> {
    stage(&mut DirFetcher::new(root), options, staging, Origin::Local)
}
