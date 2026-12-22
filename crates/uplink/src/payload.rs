use std::borrow::Cow;

use serde::Serialize;
use serde_json::{Value, json};
use sysora_redact::Redactor as TextRedactor;

const OMITTED_KEY: &str = "omitted";
const MAX_DEPTH: usize = 32;

pub(crate) const STATUS_PROTECTED: &[&str] = &[
    "version",
    "running",
    "pid",
    "started_at",
    "updated_at",
    "interval",
    "ticks",
    "last_tick",
    "stopped_reason",
    "governor",
    "environment",
];

pub(crate) const CASE_PROTECTED: &[&str] = &[
    "schema",
    "id",
    "opened_at",
    "trigger",
    "policy",
    "table_version",
    "stop",
    "leading",
    "leading_belief",
    "cpu_micros",
    "wall_micros",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Built {
    pub(crate) bytes: Vec<u8>,
    pub(crate) omitted: Vec<String>,
}

fn scrub(value: &mut Value, key: &str, text: &TextRedactor, depth: usize) {
    if depth > MAX_DEPTH {
        *value = Value::Null;
        return;
    }
    match value {
        Value::String(content) => {
            let replacement = match text.redact_field(key, content).text {
                Cow::Owned(changed) => Some(changed),
                Cow::Borrowed(_) => None,
            };
            if let Some(changed) = replacement {
                *content = changed;
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub(item, key, text, depth + 1);
            }
        }
        Value::Object(map) => {
            for (name, item) in map.iter_mut() {
                scrub(item, name, text, depth + 1);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn emptied(value: &Value) -> Value {
    match value {
        Value::Array(_) => Value::Array(Vec::new()),
        Value::Object(_) => Value::Object(serde_json::Map::new()),
        _ => Value::Null,
    }
}

fn size_of(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

fn fit(mut value: Value, max_bytes: usize, protected: &[&str]) -> Option<Built> {
    let mut omitted: Vec<String> = Vec::new();
    loop {
        let bytes = serde_json::to_vec(&value).ok()?;
        if bytes.len() <= max_bytes {
            return Some(Built { bytes, omitted });
        }
        let object = value.as_object_mut()?;
        let largest = object
            .iter()
            .filter(|(key, _)| {
                key.as_str() != OMITTED_KEY
                    && !protected.contains(&key.as_str())
                    && !omitted.contains(key)
            })
            .map(|(key, item)| (key.clone(), size_of(item)))
            .max_by_key(|(_, size)| *size)?;
        let replacement = emptied(object.get(&largest.0)?);
        object.insert(largest.0.clone(), replacement);
        omitted.push(largest.0);
        object.insert(OMITTED_KEY.to_owned(), json!(omitted));
    }
}

pub(crate) fn document<T: Serialize>(
    item: &T,
    text: &TextRedactor,
    max_bytes: usize,
    protected: &[&str],
) -> Option<Built> {
    let mut value = serde_json::to_value(item).ok()?;
    scrub(&mut value, "", text, 0);
    fit(value, max_bytes, protected)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_redact::Redactor as TextRedactor;

    use super::{Built, document, fit};

    fn text() -> TextRedactor {
        TextRedactor::default()
    }

    fn parse(built: &Built) -> Value {
        serde_json::from_slice(&built.bytes).unwrap()
    }

    #[test]
    fn a_document_that_fits_is_serialized_unchanged_and_nothing_is_omitted() {
        let value = json!({"version": "1", "items": [1, 2, 3]});
        let built = document(&value, &text(), 1024, &["version"]).unwrap();
        assert_eq!(built.omitted, Vec::<String>::new());
        assert_eq!(parse(&built), value);
    }

    #[test]
    fn secrets_in_any_string_leaf_are_masked() {
        let value = json!({
            "note": "token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB leaked",
            "nested": {"list": ["password=hunter2hunter2"]},
            "number": 7
        });
        let built = document(&value, &text(), 4096, &[]).unwrap();
        let text = String::from_utf8(built.bytes).unwrap();
        assert!(!text.contains("ghp_0123456789"), "{text}");
        assert!(!text.contains("hunter2hunter2"), "{text}");
        assert!(text.contains("\"number\":7"));
    }

    #[test]
    fn the_largest_unprotected_field_is_emptied_first_and_named() {
        let value = json!({
            "version": "1",
            "small": ["a"],
            "huge": vec!["x".repeat(100); 50],
            "medium": vec!["y".repeat(20); 10],
        });
        let built = fit(value, 600, &["version"]).unwrap();
        let parsed = parse(&built);
        assert_eq!(built.omitted, vec!["huge".to_owned()]);
        assert_eq!(parsed["huge"], json!([]));
        assert_eq!(parsed["omitted"], json!(["huge"]));
        assert_eq!(parsed["version"], "1");
        assert_eq!(parsed["small"], json!(["a"]));
        assert!(built.bytes.len() <= 600);
    }

    #[test]
    fn fields_are_emptied_one_by_one_until_the_document_fits() {
        let value = json!({
            "keep": "k",
            "a": vec!["x".repeat(100); 5],
            "b": vec!["x".repeat(100); 4],
            "c": vec!["x".repeat(100); 3],
        });
        let built = fit(value, 950, &["keep"]).unwrap();
        assert_eq!(built.omitted.len(), 1);
        let tighter = fit(
            json!({"keep": "k", "a": vec!["x".repeat(100); 5], "b": vec!["x".repeat(100); 4]}),
            120,
            &["keep"],
        )
        .unwrap();
        assert_eq!(tighter.omitted, vec!["a".to_owned(), "b".to_owned()]);
        assert!(tighter.bytes.len() <= 120);
    }

    #[test]
    fn a_document_whose_protected_part_alone_is_too_large_is_refused() {
        let value = json!({"version": "x".repeat(500), "other": [1]});
        assert!(fit(value, 100, &["version"]).is_none());
        assert!(fit(json!([1, 2, 3]), 2, &[]).is_none());
    }

    #[test]
    fn an_object_field_is_emptied_to_an_object_and_a_scalar_to_null() {
        let value = json!({"keep": 1, "map": {"k": "v".repeat(300)}});
        let built = fit(value, 100, &["keep"]).unwrap();
        assert_eq!(parse(&built)["map"], json!({}));
        let scalar = fit(json!({"keep": 1, "text": "t".repeat(300)}), 100, &["keep"]).unwrap();
        assert_eq!(parse(&scalar)["text"], Value::Null);
    }

    #[test]
    fn a_very_deep_document_is_cut_instead_of_overflowing_the_stack() {
        let mut value = json!("deep");
        for _ in 0..200 {
            value = json!({"inner": value});
        }
        let built = document(&value, &text(), 1_000_000, &[]).unwrap();
        assert!(!String::from_utf8(built.bytes).unwrap().contains("deep"));
    }
}
