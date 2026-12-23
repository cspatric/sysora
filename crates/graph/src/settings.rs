use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphSettings {
    pub enabled: bool,
    pub max_entities: usize,
    pub max_edges: usize,
    pub max_inferred_edges: usize,
    pub max_bytes: usize,
    pub timeline_events: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub edge_ttl: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub ended_retention: Duration,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub short_lived: Duration,
    pub peer_addresses: PeerAddresses,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerAddresses {
    #[default]
    Hashed,
    Clear,
}

pub const HARD_MAX_ENTITIES: usize = 200_000;
pub const HARD_MAX_EDGES: usize = 1_000_000;
pub const HARD_MAX_BYTES: usize = 256 * 1024 * 1024;

impl Default for GraphSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_entities: 20_000,
            max_edges: 100_000,
            max_inferred_edges: 2_000,
            max_bytes: 24 * 1024 * 1024,
            timeline_events: 8_192,
            edge_ttl: Duration::from_secs(600),
            ended_retention: Duration::from_secs(300),
            short_lived: Duration::from_secs(30),
            peer_addresses: PeerAddresses::Hashed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SettingsProblem {
    #[error("graph.{field} must be between {min} and {max}, got {value}")]
    OutOfRange { field: &'static str, min: usize, max: usize, value: usize },
    #[error("graph.{field} must be longer than zero")]
    ZeroDuration { field: &'static str },
    #[error("graph.{field} must be at least one second")]
    BelowOneSecond { field: &'static str },
    #[error("graph.edge_ttl must be longer than graph.short_lived")]
    TtlBelowShortLived,
}

impl GraphSettings {
    pub fn problems(&self) -> Vec<SettingsProblem> {
        let mut problems = Vec::new();
        let mut range = |field: &'static str, value: usize, min: usize, max: usize| {
            if value < min || value > max {
                problems.push(SettingsProblem::OutOfRange { field, min, max, value });
            }
        };
        range("max_entities", self.max_entities, 64, HARD_MAX_ENTITIES);
        range("max_edges", self.max_edges, 64, HARD_MAX_EDGES);
        range("max_inferred_edges", self.max_inferred_edges, 0, 100_000);
        range("max_bytes", self.max_bytes, 64 * 1024, HARD_MAX_BYTES);
        range("timeline_events", self.timeline_events, 0, 1_000_000);
        for (field, value) in
            [("edge_ttl", self.edge_ttl), ("ended_retention", self.ended_retention)]
        {
            if value < Duration::from_secs(1) {
                problems.push(SettingsProblem::BelowOneSecond { field });
            }
        }
        if self.short_lived.is_zero() {
            problems.push(SettingsProblem::ZeroDuration { field: "short_lived" });
        }
        if self.edge_ttl >= Duration::from_secs(1) && self.edge_ttl <= self.short_lived {
            problems.push(SettingsProblem::TtlBelowShortLived);
        }
        problems
    }

    pub fn validate(&self) -> Result<(), SettingsProblem> {
        match self.problems().into_iter().next() {
            Some(problem) => Err(problem),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{GraphSettings, PeerAddresses, SettingsProblem};

    #[test]
    fn the_defaults_match_the_documented_budget_and_are_off() {
        let settings = GraphSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.max_entities, 20_000);
        assert_eq!(settings.max_edges, 100_000);
        assert_eq!(settings.max_bytes, 24 * 1024 * 1024);
        assert_eq!(settings.peer_addresses, PeerAddresses::Hashed);
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let result: Result<GraphSettings, _> = toml::from_str("max_nodes = 5");
        assert!(result.is_err());
    }

    #[test]
    fn durations_use_the_text_format() {
        let settings: GraphSettings =
            toml::from_str("edge_ttl = \"2m\"\nshort_lived = \"10s\"").unwrap();
        assert_eq!(settings.edge_ttl, Duration::from_secs(120));
        assert_eq!(settings.short_lived, Duration::from_secs(10));
    }

    #[test]
    fn out_of_range_caps_are_reported_with_their_field() {
        let settings = GraphSettings { max_entities: 10, ..GraphSettings::default() };
        assert_eq!(
            settings.validate(),
            Err(SettingsProblem::OutOfRange {
                field: "max_entities",
                min: 64,
                max: 200_000,
                value: 10
            })
        );
        let settings = GraphSettings { max_edges: 5_000_000, ..GraphSettings::default() };
        assert!(matches!(
            settings.validate(),
            Err(SettingsProblem::OutOfRange { field: "max_edges", .. })
        ));
    }

    #[test]
    fn short_durations_and_a_ttl_below_the_folding_threshold_are_rejected() {
        let settings =
            GraphSettings { ended_retention: Duration::ZERO, ..GraphSettings::default() };
        assert_eq!(
            settings.validate(),
            Err(SettingsProblem::BelowOneSecond { field: "ended_retention" })
        );
        let settings =
            GraphSettings { edge_ttl: Duration::from_millis(900), ..GraphSettings::default() };
        assert_eq!(settings.validate(), Err(SettingsProblem::BelowOneSecond { field: "edge_ttl" }));
        let settings = GraphSettings { short_lived: Duration::ZERO, ..GraphSettings::default() };
        assert_eq!(
            settings.validate(),
            Err(SettingsProblem::ZeroDuration { field: "short_lived" })
        );
        let settings = GraphSettings {
            edge_ttl: Duration::from_secs(5),
            short_lived: Duration::from_secs(30),
            ..GraphSettings::default()
        };
        assert_eq!(settings.validate(), Err(SettingsProblem::TtlBelowShortLived));
    }

    #[test]
    fn peer_addresses_parse_from_snake_case() {
        let settings: GraphSettings = toml::from_str("peer_addresses = \"clear\"").unwrap();
        assert_eq!(settings.peer_addresses, PeerAddresses::Clear);
        assert!(toml::from_str::<GraphSettings>("peer_addresses = \"plain\"").is_err());
    }
}
