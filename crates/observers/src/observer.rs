use sysora_event_engine::SeriesStore;
use sysora_telemetry::{Sample, Timestamp};

use crate::Finding;

#[derive(Clone, Copy, Debug)]
pub struct Update<'a> {
    pub at: Timestamp,
    pub samples: &'a [Sample],
    pub store: &'a SeriesStore,
}

pub trait Observer: Send {
    fn name(&self) -> &str;

    fn observe(&mut self, update: &Update<'_>, output: &mut Output);
}

#[derive(Debug, Default)]
pub struct Output {
    findings: Vec<Finding>,
    samples: Vec<Sample>,
    faults: Vec<String>,
}

impl Output {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finding(&mut self, finding: Finding) {
        self.findings.push(finding);
    }

    pub fn sample(&mut self, sample: Sample) {
        self.samples.push(sample);
    }

    pub fn fault(&mut self, message: impl Into<String>) {
        self.faults.push(message.into());
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    pub fn faults(&self) -> &[String] {
        &self.faults
    }

    pub fn into_parts(self) -> (Vec<Finding>, Vec<Sample>, Vec<String>) {
        (self.findings, self.samples, self.faults)
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

    use super::Output;

    #[test]
    fn collects_samples_and_faults_in_order() {
        let metric = Metric::gauge("model.score", Unit::Ratio);
        let mut output = Output::new();
        output.sample(Sample::new(&metric, 0.5, Timestamp::EPOCH));
        output.fault("first");
        output.fault(String::from("second"));
        assert_eq!(output.samples().len(), 1);
        assert_eq!(output.faults(), ["first", "second"]);
        assert_eq!(output.findings().len(), 0);
        let (findings, samples, faults) = output.into_parts();
        assert_eq!((findings.len(), samples.len(), faults.len()), (0, 1, 2));
    }
}
