use serde::Serialize;

use crate::{Labels, Metric, SeriesKey, Timestamp};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    pub metric: Metric,
    pub labels: Labels,
    pub value: f64,
    pub at: Timestamp,
}

impl Sample {
    pub fn new(metric: &Metric, value: f64, at: Timestamp) -> Self {
        Self { metric: metric.clone(), labels: Labels::new(), value, at }
    }

    #[must_use]
    pub fn labeled(mut self, labels: Labels) -> Self {
        self.labels = labels;
        self
    }

    pub fn key(&self) -> SeriesKey {
        SeriesKey::new(self.metric.shared_name(), self.labels.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::Sample;
    use crate::{Labels, Metric, Timestamp, Unit};

    const LOAD: Metric = Metric::gauge("load.1m", Unit::Count);

    #[test]
    fn new_samples_have_no_labels() {
        let sample = Sample::new(&LOAD, 0.5, Timestamp::from_unix_millis(10));
        assert!(sample.labels.is_empty());
        assert_eq!(sample.key().to_string(), "load.1m");
    }

    #[test]
    fn labeled_samples_build_a_labeled_key() {
        let sample = Sample::new(&LOAD, 0.5, Timestamp::from_unix_millis(10))
            .labeled(Labels::single("host", "a"));
        assert_eq!(sample.key().to_string(), r#"load.1m{host="a"}"#);
    }

    #[test]
    fn serializes_with_nested_metric_and_labels() {
        let sample = Sample::new(&LOAD, 1.5, Timestamp::from_unix_millis(42))
            .labeled(Labels::single("host", "a"));
        let json: serde_json::Value = serde_json::to_value(&sample).unwrap();
        assert_eq!(json["metric"]["name"], "load.1m");
        assert_eq!(json["metric"]["unit"], "count");
        assert_eq!(json["metric"]["kind"], "gauge");
        assert_eq!(json["labels"]["host"], "a");
        assert_eq!(json["value"], 1.5);
        assert_eq!(json["at"], 42);
    }
}
