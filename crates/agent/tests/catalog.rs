use std::collections::BTreeSet;

use sysora_observers::{
    ObserversConfig, default_anomaly_rules, default_forecast_rules, default_threshold_rules,
};

fn produced() -> BTreeSet<String> {
    sysora_collectors::catalog()
        .iter()
        .chain(sysora_collectors::optional_catalog())
        .chain(sysora_agent::metric::catalog())
        .map(|metric| metric.name().to_owned())
        .collect()
}

#[test]
fn every_default_rule_watches_a_metric_the_agent_produces() {
    let known = produced();
    let watched = default_threshold_rules()
        .into_iter()
        .map(|rule| (rule.id, rule.metric))
        .chain(default_forecast_rules().into_iter().map(|rule| (rule.id, rule.metric)))
        .chain(default_anomaly_rules().into_iter().map(|rule| (rule.id, rule.metric)));
    let unknown: Vec<(String, String)> =
        watched.filter(|(_, metric)| !known.contains(metric)).collect();
    assert_eq!(unknown, Vec::new(), "rules watching metrics nobody produces");
}

#[test]
fn collector_and_agent_metric_names_never_collide() {
    let collectors = sysora_collectors::catalog().len();
    let optional = sysora_collectors::optional_catalog().len();
    let agent = sysora_agent::metric::catalog().len();
    assert_eq!(produced().len(), collectors + optional + agent);
}

#[test]
fn the_default_observers_configuration_builds_a_pipeline() {
    let pipeline = ObserversConfig::default().pipeline(Vec::new()).unwrap();
    assert_eq!(pipeline.len(), 3);
}
