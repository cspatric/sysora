use sysora_telemetry::{Labels, Metric, Sample, Timestamp, lossy_f64};

#[derive(Debug)]
pub(crate) struct SampleBuffer {
    at: Timestamp,
    samples: Vec<Sample>,
}

impl SampleBuffer {
    pub(crate) fn new(at: Timestamp) -> Self {
        Self { at, samples: Vec::new() }
    }

    pub(crate) fn gauge(&mut self, metric: &Metric, value: f64) {
        self.samples.push(Sample::new(metric, value, self.at));
    }

    pub(crate) fn labeled(&mut self, metric: &Metric, labels: &Labels, value: f64) {
        self.samples.push(Sample::new(metric, value, self.at).labeled(labels.clone()));
    }

    pub(crate) fn count(&mut self, metric: &Metric, value: u64) {
        self.gauge(metric, lossy_f64(value));
    }

    pub(crate) fn labeled_count(&mut self, metric: &Metric, labels: &Labels, value: u64) {
        self.labeled(metric, labels, lossy_f64(value));
    }

    pub(crate) fn finish(self) -> Vec<Sample> {
        self.samples
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{Labels, Metric, Timestamp, Unit};

    use super::SampleBuffer;

    const USED: Metric = Metric::gauge("x.used_bytes", Unit::Bytes);

    #[test]
    fn samples_share_the_round_timestamp() {
        let mut buffer = SampleBuffer::new(Timestamp::from_unix_millis(7));
        buffer.gauge(&USED, 1.0);
        buffer.count(&USED, 2);
        buffer.labeled_count(&USED, &Labels::single("mount", "/"), 3);
        let samples = buffer.finish();
        assert_eq!(samples.len(), 3);
        assert!(samples.iter().all(|sample| sample.at == Timestamp::from_unix_millis(7)));
        assert!((samples[1].value - 2.0).abs() < f64::EPSILON);
        assert_eq!(samples[2].labels.get("mount"), Some("/"));
    }
}
