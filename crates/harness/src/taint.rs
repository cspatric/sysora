use std::collections::BTreeSet;

use serde_json::Value;
use sysora_tool::{Schema, TextFormat};

pub const MIN_LEAF_BYTES: usize = 6;
pub const MIN_OVERLAP_BYTES: usize = 8;
pub const MAX_LEAF_BYTES: usize = 1024;
pub const MAX_TAINTED_PER_RESULT: usize = 256;

fn clip(text: &str) -> String {
    let mut end = text.len().min(MAX_LEAF_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

pub fn tainted_leaves(schema: &Schema, value: &Value, external: bool) -> Vec<String> {
    let mut found = Vec::new();
    walk(Some(schema), value, external, &mut found);
    found.truncate(MAX_TAINTED_PER_RESULT);
    found
}

fn walk(schema: Option<&Schema>, value: &Value, external: bool, found: &mut Vec<String>) {
    if found.len() >= MAX_TAINTED_PER_RESULT {
        return;
    }
    match (schema, value) {
        (Some(Schema::Text { format, .. }), Value::String(text)) => {
            if (external || *format == TextFormat::Free) && text.len() >= MIN_LEAF_BYTES {
                found.push(clip(text));
            }
        }
        (None, Value::String(text)) => {
            if text.len() >= MIN_LEAF_BYTES {
                found.push(clip(text));
            }
        }
        (Some(Schema::Object(object)), Value::Object(map)) => {
            for (name, inner) in map {
                let property = object.property(name).map(|property| &property.schema);
                walk(property, inner, external, found);
            }
        }
        (Some(Schema::List { items, .. }), Value::Array(values)) => {
            for inner in values {
                walk(Some(items), inner, external, found);
            }
        }
        (None, Value::Object(map)) => {
            for inner in map.values() {
                walk(None, inner, external, found);
            }
        }
        (None, Value::Array(values)) => {
            for inner in values {
                walk(None, inner, external, found);
            }
        }
        _ => {}
    }
}

fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(values) => values.iter().for_each(|inner| strings(inner, out)),
        Value::Object(map) => map.values().for_each(|inner| strings(inner, out)),
        _ => {}
    }
}

fn overlaps(leaf: &str, tainted: &str) -> bool {
    leaf == tainted
        || (leaf.len() >= MIN_OVERLAP_BYTES && tainted.contains(leaf))
        || (tainted.len() >= MIN_OVERLAP_BYTES && leaf.contains(tainted))
}

pub fn derived_arguments(arguments: &Value, taint: &BTreeSet<String>) -> Vec<String> {
    let Value::Object(map) = arguments else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for (name, value) in map {
        let mut leaves = Vec::new();
        strings(value, &mut leaves);
        let hit = leaves.iter().any(|leaf| {
            leaf.len() >= MIN_LEAF_BYTES && taint.iter().any(|tainted| overlaps(leaf, tainted))
        });
        if hit {
            names.push(name.clone());
        }
    }
    names
}
