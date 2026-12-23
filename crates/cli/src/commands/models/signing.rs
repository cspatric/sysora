use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use sysora_trust::{
    Keyring, MANIFEST_FILE, MAX_MANIFEST_BYTES, PackSignature, SIGNATURE_FILE, SigningKey,
    check_pack,
};
use thiserror::Error;

use crate::args::{KeygenArgs, SignArgs};
use crate::{CliError, Outcome};

const SEED_BYTES: usize = 32;
const RANDOM_SOURCE: &str = "/dev/urandom";
const KEY_FILE_MODE: u32 = 0o600;
const SIGNATURE_FILE_MODE: u32 = 0o644;
const GROUP_AND_OTHER: u32 = 0o077;
const KEY_FILE_LIMIT: u64 = 256;
const DIGITS: &[u8; 16] = b"0123456789abcdef";
const TEMPORARY_SUFFIX: &str = ".tmp";

#[derive(Debug, Error)]
pub enum SignError {
    #[error("{} already exists, so no key was written", .0.display())]
    KeyExists(PathBuf),
    #[error("{} is not a regular file", .0.display())]
    KeyNotRegular(PathBuf),
    #[error("{} can be read by other users (mode {mode:03o}), run chmod 600 on it", path.display())]
    KeyTooOpen { path: PathBuf, mode: u32 },
    #[error("{} does not hold a signing key: 64 hexadecimal digits are expected", .0.display())]
    KeyMalformed(PathBuf),
    #[error("{} has no manifest.toml, so it is not a model pack", .0.display())]
    NoManifest(PathBuf),
    #[error("{} is larger than 1 MiB, which is more than a manifest may be", .0.display())]
    ManifestTooLarge(PathBuf),
    #[error("the signature that was written does not verify, so it was removed")]
    SelfCheck,
    #[error("cannot {action} {}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn io_error(action: &'static str, path: &Path, source: io::Error) -> SignError {
    SignError::Io { action, path: path.to_path_buf(), source }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

fn from_hex(text: &str) -> Option<[u8; SEED_BYTES]> {
    if text.len() != SEED_BYTES * 2 || !text.is_ascii() {
        return None;
    }
    let mut seed = [0_u8; SEED_BYTES];
    for (index, slot) in seed.iter_mut().enumerate() {
        let pair = text.get(index * 2..index * 2 + 2)?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(seed)
}

fn random_seed() -> Result<[u8; SEED_BYTES], SignError> {
    let path = Path::new(RANDOM_SOURCE);
    let mut seed = [0_u8; SEED_BYTES];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut seed))
        .map_err(|source| io_error("read", path, source))?;
    Ok(seed)
}

fn write_key_file(path: &Path, seed: &[u8; SEED_BYTES]) -> Result<(), SignError> {
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(KEY_FILE_MODE).open(path).map_err(
            |source| {
                if source.kind() == io::ErrorKind::AlreadyExists {
                    SignError::KeyExists(path.to_path_buf())
                } else {
                    io_error("create", path, source)
                }
            },
        )?;
    file.write_all(to_hex(seed).as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error("write", path, source))
}

fn read_signing_key(path: &Path) -> Result<SigningKey, SignError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error("read", path, source))?;
    if !metadata.file_type().is_file() {
        return Err(SignError::KeyNotRegular(path.to_path_buf()));
    }
    let mode = metadata.mode() & 0o777;
    if mode & GROUP_AND_OTHER != 0 {
        return Err(SignError::KeyTooOpen { path: path.to_path_buf(), mode });
    }
    if metadata.len() > KEY_FILE_LIMIT {
        return Err(SignError::KeyMalformed(path.to_path_buf()));
    }
    let text = fs::read_to_string(path).map_err(|source| io_error("read", path, source))?;
    let seed = from_hex(text.trim()).ok_or_else(|| SignError::KeyMalformed(path.to_path_buf()))?;
    Ok(SigningKey::from_seed(seed))
}

fn read_manifest(path: &Path) -> Result<Vec<u8>, SignError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Err(SignError::NoManifest(path.parent().unwrap_or(path).to_path_buf()));
        }
        Err(source) => return Err(io_error("open", path, source)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_error("read", path, source))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_MANIFEST_BYTES {
        return Err(SignError::ManifestTooLarge(path.to_path_buf()));
    }
    Ok(bytes)
}

fn write_signature(path: &Path, signature: &str) -> Result<(), SignError> {
    let mut staged = path.as_os_str().to_os_string();
    staged.push(TEMPORARY_SUFFIX);
    let staged = PathBuf::from(staged);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(SIGNATURE_FILE_MODE)
        .open(&staged)
        .map_err(|source| io_error("create", &staged, source))?;
    file.write_all(signature.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error("write", &staged, source))?;
    fs::rename(&staged, path).map_err(|source| {
        let _ = fs::remove_file(&staged);
        io_error("replace", path, source)
    })
}

pub(crate) fn keygen(args: &KeygenArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let seed = random_seed()?;
    write_key_file(&args.out, &seed)?;
    let public = SigningKey::from_seed(seed).public();
    writeln!(out, "wrote the signing key to {}", args.out.display())?;
    writeln!(out, "public key  {public}")?;
    writeln!(out, "key id      {}", public.id())?;
    writeln!(
        out,
        "keep the file private and back it up, and publish only the public key, in trust.keys or in PROJECT_KEYS"
    )?;
    Ok(Outcome::Success)
}

pub(crate) fn sign(args: &SignArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let key = read_signing_key(&args.key)?;
    let manifest_path = args.pack.join(MANIFEST_FILE);
    let manifest = read_manifest(&manifest_path)?;
    let signature_path = args.pack.join(SIGNATURE_FILE);
    write_signature(&signature_path, &key.sign(&manifest))?;
    let keyring = Keyring::new(vec![key.public()]);
    if let PackSignature::Valid(id) = check_pack(&args.pack, &keyring) {
        writeln!(out, "signed {} with key {id}", manifest_path.display())?;
        Ok(Outcome::Success)
    } else {
        let _ = fs::remove_file(&signature_path);
        Err(SignError::SelfCheck.into())
    }
}

#[cfg(test)]
mod tests;
