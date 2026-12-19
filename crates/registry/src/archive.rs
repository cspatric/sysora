use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use flate2::read::GzDecoder;

use crate::{Limits, PullError};

const BLOCK: usize = 512;
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
const HEADER_ALLOWANCE: u64 = 1 << 20;

fn archive_error(message: impl Into<String>) -> PullError {
    PullError::Archive(message.into())
}

fn read_block(reader: &mut dyn Read, block: &mut [u8; BLOCK]) -> Result<bool, PullError> {
    let mut filled = 0;
    while filled < BLOCK {
        let read =
            reader.read(&mut block[filled..]).map_err(|error| archive_error(error.to_string()))?;
        if read == 0 {
            return if filled == 0 {
                Ok(false)
            } else {
                Err(archive_error("the archive ends inside a header"))
            };
        }
        filled += read;
    }
    Ok(true)
}

fn field(block: &[u8; BLOCK], start: usize, length: usize) -> &[u8] {
    let bytes = &block[start..start + length];
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(length);
    &bytes[..end]
}

fn octal(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?.trim_matches([' ', '\0']);
    if text.is_empty() {
        return Some(0);
    }
    if !text.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
        return None;
    }
    u64::from_str_radix(text, 8).ok()
}

fn checksum_ok(block: &[u8; BLOCK]) -> bool {
    let stored = octal(&block[148..156]);
    let sum: u64 = block
        .iter()
        .enumerate()
        .map(
            |(index, byte)| {
                if (148..156).contains(&index) { u64::from(b' ') } else { u64::from(*byte) }
            },
        )
        .sum();
    stored == Some(sum)
}

fn plain_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 255
        && text != "."
        && text != ".."
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn entry_name(block: &[u8; BLOCK], top: &mut Option<String>) -> Result<Option<String>, PullError> {
    let name = std::str::from_utf8(field(block, 0, 100))
        .map_err(|_| archive_error("a name is not UTF-8"))?;
    let prefix = if &block[257..262] == b"ustar" {
        std::str::from_utf8(field(block, 345, 155))
            .map_err(|_| archive_error("a name is not UTF-8"))?
    } else {
        ""
    };
    let full = if prefix.is_empty() { name.to_owned() } else { format!("{prefix}/{name}") };
    if full.contains('\\') || full.starts_with('/') {
        return Err(archive_error(format!("{full:?} is an absolute or backslash path")));
    }
    let trimmed = full.strip_prefix("./").unwrap_or(&full).trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() > 2 || parts.iter().any(|part| !plain_name(part)) {
        return Err(archive_error(format!(
            "{full:?} is not a plain file name or one directory and a file"
        )));
    }
    if parts.len() == 2 {
        match top {
            Some(existing) if existing != parts[0] => {
                return Err(archive_error("the archive has more than one top directory"));
            }
            Some(_) => {}
            None => *top = Some(parts[0].to_owned()),
        }
    }
    Ok(Some(parts[parts.len() - 1].to_owned()))
}

fn skip(reader: &mut dyn Read, mut count: u64) -> Result<(), PullError> {
    let mut buffer = [0_u8; BLOCK];
    while count > 0 {
        let step = usize::try_from(count.min(BLOCK as u64)).unwrap_or(BLOCK);
        reader
            .read_exact(&mut buffer[..step])
            .map_err(|_| archive_error("the archive ends inside an entry"))?;
        count -= step as u64;
    }
    Ok(())
}

fn write_file(reader: &mut dyn Read, path: &Path, size: u64) -> Result<(), PullError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| PullError::io("create", path, error))?;
    let mut remaining = size;
    let mut buffer = [0_u8; 16 * 1024];
    while remaining > 0 {
        let step = usize::try_from(remaining.min(buffer.len() as u64)).unwrap_or(buffer.len());
        reader
            .read_exact(&mut buffer[..step])
            .map_err(|_| archive_error("the archive ends inside a file"))?;
        file.write_all(&buffer[..step]).map_err(|error| PullError::io("write", path, error))?;
        remaining -= step as u64;
    }
    Ok(())
}

fn read_tar(reader: &mut dyn Read, dest: &Path, limits: &Limits) -> Result<(), PullError> {
    let mut seen = BTreeSet::new();
    let mut top = None;
    let mut total = 0_u64;
    let mut block = [0_u8; BLOCK];
    loop {
        if !read_block(reader, &mut block)? {
            return Err(archive_error("the archive has no end marker"));
        }
        if block.iter().all(|byte| *byte == 0) {
            return Ok(());
        }
        if !checksum_ok(&block) {
            return Err(archive_error("a header checksum is wrong"));
        }
        let size = octal(&block[124..136])
            .ok_or_else(|| archive_error("a size is not an octal number"))?;
        let kind = block[156];
        let name = entry_name(&block, &mut top)?;
        let padded = size.div_ceil(BLOCK as u64) * BLOCK as u64;
        match kind {
            b'5' => {
                if size != 0 {
                    return Err(archive_error("a directory has a size"));
                }
            }
            b'0' | 0 => {
                let name = name.ok_or_else(|| archive_error("a file has no name"))?;
                if size > limits.max_file_bytes {
                    return Err(PullError::TooLarge { name, limit: limits.max_file_bytes });
                }
                total = total.saturating_add(size);
                if total > limits.max_total_bytes {
                    return Err(PullError::Budget { total, limit: limits.max_total_bytes });
                }
                if !seen.insert(name.clone()) {
                    return Err(archive_error(format!("{name} appears twice")));
                }
                if seen.len() > limits.max_files {
                    return Err(archive_error(format!("more than {} files", limits.max_files)));
                }
                write_file(reader, &dest.join(&name), size)?;
                skip(reader, padded - size)?;
            }
            other => {
                return Err(archive_error(format!(
                    "an entry of type {:?} is not a regular file or a directory: links, devices and extended headers are refused",
                    char::from(other)
                )));
            }
        }
    }
}

pub fn unpack(reader: impl Read, dest: &Path, limits: &Limits) -> Result<(), PullError> {
    let mut buffered = BufReader::new(reader);
    let compressed = {
        let peek = io::BufRead::fill_buf(&mut buffered)
            .map_err(|error| archive_error(error.to_string()))?;
        peek.starts_with(&GZIP_MAGIC)
    };
    let cap = limits.max_total_bytes.saturating_add(HEADER_ALLOWANCE);
    if compressed {
        let mut decoder = GzDecoder::new(buffered).take(cap);
        read_tar(&mut decoder, dest, limits)
    } else {
        let mut plain = buffered.take(cap);
        read_tar(&mut plain, dest, limits)
    }
}
