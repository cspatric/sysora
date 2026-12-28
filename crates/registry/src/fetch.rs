use std::fs::File;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use crate::PullError;

pub trait Fetcher {
    fn size(&mut self, name: &str) -> Result<Option<u64>, PullError>;

    fn fetch(&mut self, name: &str, limit: u64, out: &mut dyn Write) -> Result<u64, PullError>;
}

pub fn copy_capped(
    name: &str,
    reader: &mut dyn Read,
    out: &mut dyn Write,
    limit: u64,
    declared: Option<u64>,
) -> Result<u64, PullError> {
    if declared.is_some_and(|length| length > limit) {
        return Err(PullError::TooLarge { name: name.to_owned(), limit });
    }
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0_u64;
    loop {
        let read = reader.read(&mut buffer).map_err(|error| PullError::Fetch {
            name: name.to_owned(),
            message: error.to_string(),
        })?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > limit {
            return Err(PullError::TooLarge { name: name.to_owned(), limit });
        }
        out.write_all(&buffer[..read]).map_err(|error| PullError::Fetch {
            name: name.to_owned(),
            message: error.to_string(),
        })?;
    }
    if let Some(expected) = declared
        && total != expected
    {
        return Err(PullError::Truncated { name: name.to_owned(), expected, got: total });
    }
    Ok(total)
}

#[derive(Clone, Debug)]
pub struct DirFetcher {
    root: PathBuf,
}

impl DirFetcher {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn open(&self, name: &str) -> Result<File, PullError> {
        let path = self.root.join(name);
        match File::open(&path) {
            Ok(file) => Ok(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(PullError::NotFound { name: name.to_owned() })
            }
            Err(error) => Err(PullError::io("read", path, error)),
        }
    }
}

impl Fetcher for DirFetcher {
    fn size(&mut self, name: &str) -> Result<Option<u64>, PullError> {
        let file = self.open(name)?;
        let metadata =
            file.metadata().map_err(|error| PullError::io("read", self.root.join(name), error))?;
        if !metadata.is_file() {
            return Err(PullError::NotFound { name: name.to_owned() });
        }
        Ok(Some(metadata.len()))
    }

    fn fetch(&mut self, name: &str, limit: u64, out: &mut dyn Write) -> Result<u64, PullError> {
        let file = self.open(name)?;
        let metadata =
            file.metadata().map_err(|error| PullError::io("read", self.root.join(name), error))?;
        if !metadata.is_file() {
            return Err(PullError::NotFound { name: name.to_owned() });
        }
        copy_capped(name, &mut &file, out, limit, Some(metadata.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::copy_capped;
    use crate::PullError;

    #[test]
    fn a_copy_stops_at_the_limit_and_checks_the_declared_length() {
        let mut out = Vec::new();
        assert_eq!(copy_capped("f", &mut &b"abcd"[..], &mut out, 4, Some(4)).unwrap(), 4);
        assert!(matches!(
            copy_capped("f", &mut &b"abcde"[..], &mut Vec::new(), 4, None),
            Err(PullError::TooLarge { .. })
        ));
        assert!(matches!(
            copy_capped("f", &mut &b"abc"[..], &mut Vec::new(), 40, Some(10)),
            Err(PullError::Truncated { expected: 10, got: 3, .. })
        ));
        assert!(matches!(
            copy_capped("f", &mut &b""[..], &mut Vec::new(), 4, Some(99)),
            Err(PullError::TooLarge { .. })
        ));
    }
}
