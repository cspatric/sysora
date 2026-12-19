#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use sysora_agent::Config;
use sysora_schema::{SCHEMA, SCHEMA_FILE, generate};

#[test]
fn the_committed_schema_is_what_the_types_generate() {
    assert!(
        SCHEMA == generate(),
        "the committed schema is stale, run: cargo test -p sysora-schema --features generate -- --ignored regenerate"
    );
}

#[test]
#[ignore = "writes the committed schema"]
fn regenerate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::write(root.join(SCHEMA_FILE), generate()).unwrap();
}

#[test]
fn the_default_configuration_satisfies_the_schema() {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
    let defaults = serde_json::to_value(Config::default()).unwrap();
    assert!(schema["properties"].is_object());
    let properties = schema["properties"].as_object().unwrap();
    for key in defaults.as_object().unwrap().keys() {
        assert!(properties.contains_key(key), "{key} is not in the schema");
    }
    assert_eq!(schema["additionalProperties"], serde_json::Value::Bool(false));
}
