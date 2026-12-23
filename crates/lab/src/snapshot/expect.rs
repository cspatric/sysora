use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_collectors::{CollectorHealth, CollectorsSettings};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

use super::capture::scan;
use super::identity::Identity;
use crate::LabError;

const ROUNDS: u64 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub schema: u32,
    pub metrics: Vec<String>,
    pub not_healthy: Vec<String>,
}

pub fn expectations(tree: &Path) -> Result<Expected, LabError> {
    let paths = HostPaths::under(tree);
    let mut collectors = CollectorsSettings::default().build();
    let mut emitted = BTreeSet::new();
    for round in 0..ROUNDS {
        let report = collectors.collect_with_elapsed(
            &paths,
            Timestamp::from_unix_millis(round * 10_000),
            Duration::from_secs(round * 10),
        );
        if report.samples.iter().any(|sample| !sample.value.is_finite()) {
            return Err(LabError::invalid("a collector produced a value that is not finite"));
        }
        emitted.extend(report.samples.iter().map(|sample| sample.metric.name().to_owned()));
    }
    let not_healthy = collectors
        .status()
        .iter()
        .filter(|status| status.health != CollectorHealth::Healthy)
        .map(|status| format!("{}: {:?}", status.name, status.health))
        .collect();
    Ok(Expected { schema: 1, metrics: emitted.into_iter().collect(), not_healthy })
}

pub fn verify(directory: &Path) -> Result<(), LabError> {
    let path = directory.join("expected.toml");
    let text = fs::read_to_string(&path).map_err(|error| LabError::io(&path, error))?;
    let committed: Expected = toml::from_str(&text)
        .map_err(|error| LabError::invalid(format!("{}: {error}", path.display())))?;
    let tree = directory.join("tree");
    let actual = expectations(&tree)?;
    if actual != committed {
        let missing: Vec<&String> =
            committed.metrics.iter().filter(|name| !actual.metrics.contains(name)).collect();
        let extra: Vec<&String> =
            actual.metrics.iter().filter(|name| !committed.metrics.contains(name)).collect();
        return Err(LabError::invalid(format!(
            "{}: metrics no longer emitted {missing:?}, new metrics {extra:?}, health expected {:?} found {:?}",
            directory.display(),
            committed.not_healthy,
            actual.not_healthy
        )));
    }
    let identity = Identity::of_this_host(&HostPaths::system());
    let found = scan(&tree, &identity);
    if found.is_empty() {
        Ok(())
    } else {
        Err(LabError::invalid(format!("{}: {}", directory.display(), found.join("; "))))
    }
}
