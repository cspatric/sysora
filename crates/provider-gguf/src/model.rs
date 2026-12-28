use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::Path;
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use sysora_provider::{ErrorKind, ProviderError};

use crate::runtime::hex;

const MAGIC: &[u8; 4] = b"GGUF";
const CHUNK: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub length: u64,
    pub modified: Option<SystemTime>,
}

fn refuse(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::Misconfigured, message)
}

pub fn stamp(path: &Path) -> Result<Stamp, ProviderError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| refuse("the model file cannot be read: check the path and the permissions"))?;
    if !metadata.is_file() {
        return Err(refuse("the model file is not a regular file (a symbolic link is refused)"));
    }
    Ok(Stamp { length: metadata.len(), modified: metadata.modified().ok() })
}

pub fn check_header(header: &[u8]) -> Result<u32, ProviderError> {
    if header.len() < 8 || &header[..4] != MAGIC {
        return Err(refuse("the model file does not start with the GGUF magic"));
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if !(2..=3).contains(&version) {
        return Err(refuse(format!("the GGUF version {version} is not supported (2 and 3 are)")));
    }
    Ok(version)
}

pub fn digest_of(mut reader: impl Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok(hex(&digest))
}

pub fn verify(path: &Path, expected: &str) -> Result<Stamp, ProviderError> {
    let before = stamp(path)?;
    let mut file = File::open(path)
        .map_err(|_| refuse("the model file cannot be read: check the path and the permissions"))?;
    let mut header = [0_u8; 8];
    file.read_exact(&mut header)
        .map_err(|_| refuse("the model file is shorter than a GGUF header"))?;
    check_header(&header)?;
    file.rewind().map_err(|_| refuse("the model file could not be read completely"))?;
    let found =
        digest_of(file).map_err(|_| refuse("the model file could not be read completely"))?;
    if !found.eq_ignore_ascii_case(expected) {
        return Err(refuse(
            "the model file does not match the pinned SHA-256: it changed or it is another file",
        ));
    }
    let after = stamp(path)?;
    if after != before {
        return Err(refuse("the model file changed while it was being verified"));
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use sysora_provider::ErrorKind;

    use super::{check_header, digest_of, stamp, verify};

    fn gguf(version: u32, body: &[u8]) -> Vec<u8> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    fn file(bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    #[test]
    fn the_digest_matches_the_known_sha256_values() {
        assert_eq!(
            digest_of(&b""[..]).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            digest_of(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let large = vec![b'a'; 3 * 1024 * 1024 + 17];
        let once = digest_of(&large[..]).unwrap();
        assert_eq!(once.len(), 64);
    }

    #[test]
    fn only_the_magic_and_versions_two_and_three_pass_the_header_check() {
        assert_eq!(check_header(&gguf(3, b"")).unwrap(), 3);
        assert_eq!(check_header(&gguf(2, b"")).unwrap(), 2);
        for header in [
            gguf(1, b""),
            gguf(4, b""),
            gguf(0, b""),
            b"GGML\x03\0\0\0".to_vec(),
            b"GGU".to_vec(),
            Vec::new(),
        ] {
            let error = check_header(&header).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Misconfigured);
        }
    }

    #[test]
    fn a_file_with_the_pinned_digest_is_accepted_and_any_other_is_refused() {
        let bytes = gguf(3, b"weights");
        let model = file(&bytes);
        let expected = digest_of(&bytes[..]).unwrap();
        let stamped = verify(model.path(), &expected).unwrap();
        assert_eq!(stamped.length, bytes.len() as u64);
        assert!(verify(model.path(), &expected.to_ascii_uppercase()).is_ok());
        let wrong = "0".repeat(64);
        let error = verify(model.path(), &wrong).unwrap_err();
        assert!(error.message().contains("pinned SHA-256"), "{error}");
        let other = file(&gguf(3, b"other weights"));
        assert!(verify(other.path(), &expected).is_err());
    }

    #[test]
    fn a_file_that_is_not_gguf_is_refused_even_with_a_matching_digest() {
        let bytes = b"not a model at all".to_vec();
        let model = file(&bytes);
        let expected = digest_of(&bytes[..]).unwrap();
        assert!(verify(model.path(), &expected).unwrap_err().message().contains("magic"));
        let short = file(b"GG");
        assert!(verify(short.path(), &expected).unwrap_err().message().contains("shorter"));
    }

    #[test]
    fn missing_files_directories_and_symbolic_links_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        assert!(stamp(&directory.path().join("absent.gguf")).is_err());
        assert!(stamp(directory.path()).is_err());
        let bytes = gguf(3, b"w");
        let target = directory.path().join("real.gguf");
        std::fs::write(&target, &bytes).unwrap();
        let link = directory.path().join("link.gguf");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(stamp(&target).is_ok());
        let error = stamp(&link).unwrap_err();
        assert!(error.message().contains("symbolic link"), "{error}");
    }
}
