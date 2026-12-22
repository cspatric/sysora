#![doc = include_str!("../README.md")]

pub const SCHEMA: &str = include_str!("../schema/sysora-config.schema.json");

pub const SCHEMA_FILE: &str = "crates/schema/schema/sysora-config.schema.json";

#[cfg(feature = "generate")]
pub fn generate() -> String {
    let schema = schemars::schema_for!(sysora_agent::Config);
    let mut text = serde_json::to_string_pretty(&schema).unwrap_or_default();
    text.push('\n');
    text
}
