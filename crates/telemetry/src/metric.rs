use std::borrow::Cow;

use serde::Serialize;

use crate::Unit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricKind {
    Gauge,
    Counter,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Metric {
    name: Cow<'static, str>,
    unit: Unit,
    kind: MetricKind,
}

impl Metric {
    pub const fn gauge(name: &'static str, unit: Unit) -> Self {
        Self { name: Cow::Borrowed(name), unit, kind: MetricKind::Gauge }
    }

    pub const fn counter(name: &'static str, unit: Unit) -> Self {
        Self { name: Cow::Borrowed(name), unit, kind: MetricKind::Counter }
    }

    pub fn owned_gauge(name: impl Into<String>, unit: Unit) -> Self {
        Self { name: Cow::Owned(name.into()), unit, kind: MetricKind::Gauge }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn shared_name(&self) -> Cow<'static, str> {
        self.name.clone()
    }

    pub const fn unit(&self) -> Unit {
        self.unit
    }

    pub const fn kind(&self) -> MetricKind {
        self.kind
    }
}

#[cfg(test)]
mod tests {
    use super::{Metric, MetricKind};
    use crate::Unit;

    const SWAP_USED: Metric = Metric::gauge("swap.used_bytes", Unit::Bytes);
    const OOM_KILLS: Metric = Metric::counter("vm.oom_kills_total", Unit::Count);

    #[test]
    fn constants_expose_their_definition() {
        assert_eq!(SWAP_USED.name(), "swap.used_bytes");
        assert_eq!(SWAP_USED.unit(), Unit::Bytes);
        assert_eq!(SWAP_USED.kind(), MetricKind::Gauge);
        assert_eq!(OOM_KILLS.kind(), MetricKind::Counter);
    }

    #[test]
    fn owned_gauges_keep_runtime_names() {
        let metric = Metric::owned_gauge(format!("model.{}.risk", "memory"), Unit::Percent);
        assert_eq!(metric.name(), "model.memory.risk");
        assert_eq!(metric.kind(), MetricKind::Gauge);
    }

    #[test]
    fn metrics_with_equal_definitions_compare_equal() {
        assert_eq!(SWAP_USED, Metric::owned_gauge("swap.used_bytes", Unit::Bytes));
    }
}
