use sysora_telemetry::Sample;

use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Copy, Debug)]
pub(crate) struct NotBuilt {
    name: &'static str,
    feature: &'static str,
}

impl NotBuilt {
    pub(crate) const fn new(name: &'static str, feature: &'static str) -> Self {
        Self { name, feature }
    }
}

impl Collector for NotBuilt {
    fn name(&self) -> &'static str {
        self.name
    }

    fn collect(&mut self, _context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        Err(CollectError::Unsupported(format!(
            "this build of the agent does not include the `{}` feature",
            self.feature
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::NotBuilt;
    use crate::testing::FakeHost;
    use crate::{CollectError, Collector};

    #[test]
    fn a_collector_that_is_not_built_says_which_feature_is_missing() {
        let host = FakeHost::new();
        let mut collector = NotBuilt::new("journal", "journal");
        assert_eq!(collector.name(), "journal");
        let error = collector.collect(&host.context(1)).unwrap_err();
        assert!(matches!(error, CollectError::Unsupported(_)));
        assert!(error.is_unavailable());
        assert!(error.to_string().contains("`journal` feature"));
    }
}
