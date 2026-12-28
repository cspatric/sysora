use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::error::AuditError;
use crate::lines::{Line, LineReader};

#[derive(Debug)]
pub(crate) struct Located {
    pub number: u64,
    pub offset: u64,
    pub line: Line,
}

pub(crate) struct SegmentReader<'a> {
    path: &'a Path,
    reader: LineReader<BufReader<File>>,
    count: u64,
}

impl<'a> SegmentReader<'a> {
    pub fn open(path: &'a Path) -> Result<Self, AuditError> {
        let file = File::open(path).map_err(|source| AuditError::read(path, source))?;
        Ok(Self { path, reader: LineReader::new(BufReader::new(file)), count: 0 })
    }

    pub fn next_line(&mut self) -> Result<Option<Located>, AuditError> {
        let read = self.reader.next_line().map_err(|source| AuditError::read(self.path, source))?;
        Ok(read.map(|read| {
            self.count += 1;
            Located { number: self.count, offset: read.start, line: read.line }
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::SegmentReader;
    use crate::lines::Line;

    #[test]
    fn lines_are_numbered_from_one_with_their_offsets() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("segment");
        fs::write(&path, "ab\ncd\nef").unwrap();
        let mut reader = SegmentReader::open(&path).unwrap();
        let first = reader.next_line().unwrap().unwrap();
        assert_eq!((first.number, first.offset), (1, 0));
        let second = reader.next_line().unwrap().unwrap();
        assert_eq!((second.number, second.offset), (2, 3));
        let third = reader.next_line().unwrap().unwrap();
        assert_eq!((third.number, third.offset, third.line), (3, 6, Line::Torn(2)));
        assert!(reader.next_line().unwrap().is_none());
    }

    #[test]
    fn a_missing_file_is_an_error_naming_the_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("absent");
        let error = SegmentReader::open(&path).err().unwrap();
        assert!(error.to_string().contains("absent"));
    }
}
