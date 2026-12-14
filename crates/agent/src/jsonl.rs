use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::{Record, Sink, SinkError};

#[derive(Debug)]
pub struct RotatingFile {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
    keep: u32,
}

impl RotatingFile {
    pub fn open(path: impl Into<PathBuf>, max_bytes: u64, keep: u32) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(Self { path, file, written, max_bytes, keep })
    }

    pub fn is_empty(&self) -> bool {
        self.written == 0
    }

    pub fn would_rotate(&self, incoming: usize) -> bool {
        let incoming = u64::try_from(incoming).unwrap_or(u64::MAX);
        self.written > 0 && self.written.saturating_add(incoming) > self.max_bytes
    }

    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file.write_all(bytes)?;
        self.written = self.written.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        Ok(())
    }

    pub fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        if self.keep == 0 {
            fs::remove_file(&self.path)?;
        } else {
            let oldest = numbered(&self.path, self.keep);
            if oldest.exists() {
                fs::remove_file(&oldest)?;
            }
            for index in (1..self.keep).rev() {
                let from = numbered(&self.path, index);
                if from.exists() {
                    fs::rename(&from, numbered(&self.path, index + 1))?;
                }
            }
            fs::rename(&self.path, numbered(&self.path, 1))?;
        }
        self.file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.would_rotate(buffer.len()) {
            self.rotate()?;
        }
        let count = self.file.write(buffer)?;
        self.written = self.written.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn numbered(path: &Path, index: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

#[derive(Debug)]
pub struct JsonLinesSink<W: Write + Send> {
    name: String,
    writer: W,
}

impl<W: Write + Send> JsonLinesSink<W> {
    pub fn new(name: impl Into<String>, writer: W) -> Self {
        Self { name: name.into(), writer }
    }

    fn failure(&self, source: io::Error) -> SinkError {
        SinkError::Write { target: self.name.clone(), source }
    }
}

impl JsonLinesSink<io::Stdout> {
    pub fn stdout() -> Self {
        Self::new("stdout", io::stdout())
    }
}

impl JsonLinesSink<RotatingFile> {
    pub fn file(path: impl Into<PathBuf>, max_bytes: u64, keep: u32) -> Result<Self, SinkError> {
        let path = path.into();
        let name = path.display().to_string();
        let writer = RotatingFile::open(path, max_bytes, keep)
            .map_err(|source| SinkError::Write { target: name.clone(), source })?;
        Ok(Self::new(name, writer))
    }
}

impl<W: Write + Send> Sink for JsonLinesSink<W> {
    fn name(&self) -> &str {
        &self.name
    }

    fn publish(&mut self, records: &[Record]) -> Result<(), SinkError> {
        for record in records {
            let mut line = serde_json::to_vec(record)?;
            line.push(b'\n');
            self.writer.write_all(&line).map_err(|source| self.failure(source))?;
        }
        self.writer.flush().map_err(|source| self.failure(source))
    }

    fn flush(&mut self) -> Result<(), SinkError> {
        self.writer.flush().map_err(|source| self.failure(source))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
    use sysora_telemetry::Timestamp;

    use super::{JsonLinesSink, RotatingFile};
    use crate::{Record, Sink};

    fn record(rule: &str) -> Record {
        Record::Finding {
            header: crate::sink::Header::new("boot", 1),
            resource: BTreeMap::new(),
            finding: Finding {
                at: Timestamp::from_unix_millis(1),
                observer: "threshold".to_owned(),
                rule: rule.to_owned(),
                domain: Domain::Cpu,
                severity: Severity::Warning,
                phase: Phase::Raised,
                subject: Subject {
                    metric: "cpu.usage_percent".to_owned(),
                    labels: BTreeMap::new(),
                },
                summary: "CPU is busy".to_owned(),
                evidence: BTreeMap::new(),
                windows: Vec::new(),
            },
        }
    }

    #[test]
    fn writes_one_json_object_per_line() {
        let mut sink = JsonLinesSink::new("buffer", Vec::new());
        sink.publish(&[record("a"), record("b")]).unwrap();
        let text = String::from_utf8(sink.writer.clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        for (line, rule) in lines.iter().zip(["a", "b"]) {
            let json: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(json["record"], "finding");
            assert_eq!(json["rule"], rule);
        }
    }

    #[test]
    fn a_failing_writer_reports_the_target() {
        struct Broken;

        impl std::io::Write for Broken {
            fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk full"))
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut sink = JsonLinesSink::new("broken", Broken);
        let error = sink.publish(&[record("a")]).unwrap_err();
        assert!(error.to_string().contains("cannot write to broken"));
        assert!(error.to_string().contains("disk full"));
    }

    #[test]
    fn the_file_sink_appends_and_creates_parent_directories() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/records.jsonl");
        {
            let mut sink = JsonLinesSink::file(&path, 1 << 20, 2).unwrap();
            sink.publish(&[record("first")]).unwrap();
        }
        {
            let mut sink = JsonLinesSink::file(&path, 1 << 20, 2).unwrap();
            sink.publish(&[record("second")]).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
    }

    #[test]
    fn the_file_rotates_when_it_would_exceed_the_limit_and_keeps_a_fixed_history() {
        use std::io::Write;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log");
        let mut file = RotatingFile::open(&path, 10, 2).unwrap();
        for chunk in ["aaaaaaaa\n", "bbbbbbbb\n", "cccccccc\n", "dddddddd\n"] {
            file.write_all(chunk.as_bytes()).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "dddddddd\n");
        assert_eq!(fs::read_to_string(directory.path().join("log.1")).unwrap(), "cccccccc\n");
        assert_eq!(fs::read_to_string(directory.path().join("log.2")).unwrap(), "bbbbbbbb\n");
        assert!(!directory.path().join("log.3").exists());
    }

    #[test]
    fn appending_never_rotates_by_itself() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log");
        let mut file = RotatingFile::open(&path, 4, 1).unwrap();
        file.append(b"aaaa\n").unwrap();
        assert!(file.would_rotate(1));
        file.append(b"bbbb\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "aaaa\nbbbb\n");
        assert!(!directory.path().join("log.1").exists());
        assert!(!file.is_empty());
        file.rotate().unwrap();
        assert!(file.is_empty());
        assert_eq!(fs::read_to_string(directory.path().join("log.1")).unwrap(), "aaaa\nbbbb\n");
    }

    #[test]
    fn keeping_no_history_just_starts_a_fresh_file() {
        use std::io::Write;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log");
        let mut file = RotatingFile::open(&path, 5, 0).unwrap();
        file.write_all(b"aaaa\n").unwrap();
        file.write_all(b"bbbb\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "bbbb\n");
        assert!(!directory.path().join("log.1").exists());
    }

    #[test]
    fn opening_an_existing_file_continues_its_size_accounting() {
        use std::io::Write;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("log");
        fs::write(&path, "xxxxxxxx\n").unwrap();
        let mut file = RotatingFile::open(&path, 12, 1).unwrap();
        file.write_all(b"yyyyyyyy\n").unwrap();
        assert_eq!(fs::read_to_string(directory.path().join("log.1")).unwrap(), "xxxxxxxx\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "yyyyyyyy\n");
    }
}
