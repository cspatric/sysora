#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod support;

use support::{sysora, text};

#[test]
fn the_schema_is_printed_without_a_configuration_file() {
    let output = sysora(&["config", "schema"]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(schema["$schema"], "https://json-schema.org/draft/2020-12/schema");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(text(&output.stdout), sysora_schema::SCHEMA);
    assert!(schema["properties"]["trust"].is_object());
    assert!(schema["properties"]["privacy"].is_object());
}
