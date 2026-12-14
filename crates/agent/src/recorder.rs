use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sysora_collectors::Discontinuity;
use sysora_telemetry::{Sample, Timestamp};
use tracing::{info, warn};

use crate::{RecorderConfig, TraceError, TraceHeader, TraceWriter};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderStatus {
    pub path: PathBuf,
    pub rounds: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub errors: u64,
    pub failing: bool,
}

#[derive(Debug)]
pub(crate) struct Recorder {
    writer: TraceWriter,
    path: PathBuf,
    errors: u64,
    failing: bool,
}

impl Recorder {
    pub(crate) fn open(config: &RecorderConfig, header: TraceHeader) -> Result<Self, TraceError> {
        let writer = TraceWriter::create(&config.path, config.max_bytes, config.keep, header)?;
        Ok(Self { writer, path: config.path.clone(), errors: 0, failing: false })
    }

    pub(crate) fn record(
        &mut self,
        at: Timestamp,
        samples: &[Sample],
        discontinuities: &[Discontinuity],
    ) {
        match self.writer.append(at, samples, discontinuities) {
            Ok(()) if self.failing => {
                info!(path = %self.path.display(), "the trace is writable again");
                self.failing = false;
            }
            Err(error) => {
                self.errors += 1;
                if !self.failing {
                    warn!(%error, path = %self.path.display(), "a round could not be recorded");
                    self.failing = true;
                }
            }
            Ok(()) => {}
        }
    }

    pub(crate) fn status(&self) -> RecorderStatus {
        let stats = self.writer.stats();
        RecorderStatus {
            path: self.path.clone(),
            rounds: stats.rounds,
            bytes: stats.bytes,
            skipped: stats.skipped,
            errors: self.errors,
            failing: self.failing,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

    use super::Recorder;
    use crate::{RecorderConfig, TraceHeader};

    const LOAD: Metric = Metric::gauge("load.1m", Unit::Count);

    fn header() -> TraceHeader {
        TraceHeader::new(
            "0.1.0-dev",
            "boot",
            Timestamp::from_unix_millis(0),
            Duration::from_secs(10),
            [].into(),
        )
    }

    fn config(path: std::path::PathBuf) -> RecorderConfig {
        RecorderConfig { enabled: true, path, max_bytes: 1 << 20, keep: 1 }
    }

    #[test]
    fn rounds_are_counted_and_the_status_names_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("trace.jsonl");
        let mut recorder = Recorder::open(&config(path.clone()), header()).unwrap();
        let at = Timestamp::from_unix_millis(10_000);
        recorder.record(at, &[Sample::new(&LOAD, 1.0, at)], &[]);
        recorder.record(at, &[Sample::new(&LOAD, 2.0, at)], &[]);
        let status = recorder.status();
        assert_eq!(status.path, path);
        assert_eq!(status.rounds, 2);
        assert_eq!(status.errors, 0);
        assert!(!status.failing);
        assert_ne!(status.bytes, 0);
    }

    #[test]
    fn a_failing_write_is_counted_and_does_not_stop_the_caller() {
        let mut recorder =
            Recorder::open(&config(std::path::PathBuf::from("/dev/full")), header()).unwrap();
        let at = Timestamp::from_unix_millis(10_000);
        for _ in 0..3 {
            recorder.record(at, &[Sample::new(&LOAD, 1.0, at)], &[]);
        }
        let status = recorder.status();
        assert_eq!(status.errors, 3);
        assert_eq!(status.rounds, 0);
        assert!(status.failing);
    }

    #[test]
    fn opening_an_unwritable_path_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let blocker = directory.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let result = Recorder::open(&config(blocker.join("trace.jsonl")), header());
        assert!(result.is_err());
    }
}
