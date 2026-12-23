use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use serde::Deserialize;

use crate::error::ReasonerError;

pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SERIES: usize = 8_192;
pub const MAX_POINTS: usize = 4_000_000;
pub const STALE_MILLIS: i64 = 5_000;

#[derive(Debug, Deserialize)]
#[serde(tag = "trace", rename_all = "lowercase")]
enum Line {
    Header {},
    Series {
        id: u32,
        metric: String,
        #[serde(default)]
        labels: BTreeMap<String, String>,
    },
    Tick {
        at: i64,
        values: Vec<(u32, Option<f64>)>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub points: Vec<(i64, f64)>,
}

impl Series {
    fn matches(&self, metric: &str, labels: &[(&str, &str)]) -> bool {
        self.metric == metric
            && labels.iter().all(|(key, value)| self.labels.get(*key).is_some_and(|v| v == value))
    }

    fn at(&self, at: i64) -> Option<f64> {
        let end = self.points.partition_point(|point| point.0 <= at);
        let (time, value) = *self.points.get(end.checked_sub(1)?)?;
        (at - time <= STALE_MILLIS).then_some(value)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recording {
    series: Vec<Series>,
}

fn invalid(line: usize, what: &str) -> ReasonerError {
    ReasonerError::Evaluation(format!("the recording is not valid at line {line}: {what}"))
}

fn next_line(reader: &mut impl BufRead, buffer: &mut String) -> Result<bool, ReasonerError> {
    buffer.clear();
    let limit = u64::try_from(MAX_LINE_BYTES).unwrap_or(u64::MAX).saturating_add(1);
    let read = reader.by_ref().take(limit).read_line(buffer).map_err(|error| {
        ReasonerError::Evaluation(format!("cannot read the recording: {error}"))
    })?;
    if buffer.len() > MAX_LINE_BYTES && !buffer.ends_with('\n') {
        return Err(ReasonerError::Evaluation("a line of the recording is too long".to_owned()));
    }
    Ok(read > 0)
}

impl Recording {
    pub fn read(path: &Path) -> Result<Self, ReasonerError> {
        let file = File::open(path).map_err(|error| {
            ReasonerError::Evaluation(format!("cannot open the recording: {}", error.kind()))
        })?;
        Self::parse(BufReader::new(file.take(MAX_FILE_BYTES)))
    }

    pub fn parse(mut reader: impl BufRead) -> Result<Self, ReasonerError> {
        let mut series: Vec<Series> = Vec::new();
        let mut index: BTreeMap<u32, usize> = BTreeMap::new();
        let mut points = 0_usize;
        let mut buffer = String::new();
        let mut number = 0_usize;
        while next_line(&mut reader, &mut buffer)? {
            number += 1;
            let text = buffer.trim();
            if text.is_empty() {
                continue;
            }
            let line: Line = serde_json::from_str(text).map_err(|_| invalid(number, "not JSON"))?;
            match line {
                Line::Header {} => {}
                Line::Series { id, metric, labels } => {
                    if series.len() >= MAX_SERIES {
                        return Err(invalid(number, "too many series"));
                    }
                    index.insert(id, series.len());
                    series.push(Series { metric, labels, points: Vec::new() });
                }
                Line::Tick { at, values } => {
                    for (id, value) in values {
                        let (Some(slot), Some(value)) = (index.get(&id), value) else { continue };
                        if !value.is_finite() {
                            continue;
                        }
                        points += 1;
                        if points > MAX_POINTS {
                            return Err(invalid(number, "too many samples"));
                        }
                        series[*slot].points.push((at, value));
                    }
                }
            }
        }
        for item in &mut series {
            item.points.sort_by_key(|point| point.0);
        }
        Ok(Self { series })
    }

    pub fn len(&self) -> usize {
        self.series.len()
    }

    pub fn is_empty(&self) -> bool {
        self.series.is_empty()
    }

    pub fn values(&self, metric: &str, labels: &[(&str, &str)], at: i64) -> Vec<f64> {
        self.series
            .iter()
            .filter(|item| item.matches(metric, labels))
            .filter_map(|item| item.at(at))
            .collect()
    }

    pub fn value(&self, metric: &str, labels: &[(&str, &str)], at: i64) -> Option<f64> {
        self.values(metric, labels, at).into_iter().reduce(f64::max)
    }

    pub fn sum(&self, metric: &str, labels: &[(&str, &str)], at: i64) -> Option<f64> {
        let values = self.values(metric, labels, at);
        (!values.is_empty()).then(|| values.iter().sum())
    }

    pub fn has(&self, metric: &str, labels: &[(&str, &str)]) -> bool {
        self.series.iter().any(|item| item.matches(metric, labels))
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_LINE_BYTES, Recording};

    const SAMPLE: &str = concat!(
        "{\"trace\":\"header\",\"schema\":1,\"version\":\"x\"}\n",
        "{\"trace\":\"series\",\"id\":0,\"metric\":\"mem.total_bytes\",\"unit\":\"bytes\",\"kind\":\"gauge\",\"labels\":{}}\n",
        "{\"trace\":\"series\",\"id\":1,\"metric\":\"disk.queue_depth\",\"unit\":\"n\",\"kind\":\"gauge\",\"labels\":{\"device\":\"a\"}}\n",
        "{\"trace\":\"series\",\"id\":2,\"metric\":\"disk.queue_depth\",\"unit\":\"n\",\"kind\":\"gauge\",\"labels\":{\"device\":\"b\"}}\n",
        "{\"trace\":\"tick\",\"at\":1000,\"values\":[[0,100.0],[1,2.0],[2,3.0]]}\n",
        "{\"trace\":\"tick\",\"at\":2000,\"values\":[[0,200.0],[1,5.0],[2,null]]}\n",
    );

    #[test]
    fn a_trace_is_read_into_series_and_looked_up_at_a_time() {
        let recording = Recording::parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(recording.len(), 3);
        assert_eq!(recording.value("mem.total_bytes", &[], 1_500), Some(100.0));
        assert_eq!(recording.value("mem.total_bytes", &[], 2_000), Some(200.0));
        assert_eq!(recording.value("mem.total_bytes", &[], 999), None);
        assert_eq!(recording.sum("disk.queue_depth", &[], 1_000), Some(5.0));
        assert_eq!(recording.value("disk.queue_depth", &[("device", "a")], 2_000), Some(5.0));
        assert!(recording.has("disk.queue_depth", &[("device", "b")]));
        assert!(!recording.has("disk.queue_depth", &[("device", "c")]));
    }

    #[test]
    fn a_stale_sample_is_not_a_value() {
        let recording = Recording::parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(recording.value("mem.total_bytes", &[], 2_000 + 5_000), Some(200.0));
        assert_eq!(recording.value("mem.total_bytes", &[], 2_000 + 5_001), None);
    }

    #[test]
    fn a_line_that_is_not_json_and_an_endless_line_are_refused() {
        assert!(Recording::parse("{\"trace\":\"header\"}\nnot json\n".as_bytes()).is_err());
        let endless = "x".repeat(MAX_LINE_BYTES + 10);
        assert!(Recording::parse(endless.as_bytes()).is_err());
    }
}
