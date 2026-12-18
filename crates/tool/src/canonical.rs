use serde_json::Value;
use sysora_audit::Digest;

pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

fn write_string(text: &str, out: &mut String) {
    out.push_str(&serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned()));
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => write_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                if let Some(inner) = map.get(key) {
                    write_value(inner, out);
                }
            }
            out.push('}');
        }
    }
}

pub fn action_digest(
    kind: &str,
    name: &str,
    arguments: &Value,
    binding: Option<&Digest>,
) -> Digest {
    let mut text = String::from("{\"arguments\":");
    write_value(arguments, &mut text);
    text.push_str(",\"binding\":");
    match binding {
        Some(digest) => write_string(&digest.to_hex(), &mut text),
        None => text.push_str("null"),
    }
    text.push_str(",\"kind\":");
    write_string(kind, &mut text);
    text.push_str(",\"name\":");
    write_string(name, &mut text);
    text.push('}');
    Digest::of(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_audit::Digest;

    use super::{action_digest, canonical_json};

    #[test]
    fn keys_are_sorted_at_every_level_and_whitespace_is_gone() {
        let value = json!({ "b": [1, { "z": null, "a": true }], "a": "x" });
        assert_eq!(canonical_json(&value), r#"{"a":"x","b":[1,{"a":true,"z":null}]}"#);
    }

    #[test]
    fn the_same_value_in_a_different_order_has_the_same_form() {
        let first: serde_json::Value =
            serde_json::from_str(r#"{"a":1,"b":{"c":2,"d":3}}"#).unwrap();
        let second: serde_json::Value =
            serde_json::from_str(r#"{"b":{"d":3,"c":2},"a":1}"#).unwrap();
        assert_eq!(canonical_json(&first), canonical_json(&second));
    }

    #[test]
    fn strings_are_escaped_so_that_values_cannot_forge_structure() {
        let value = json!({ "a": "\",\"b\":\"x" });
        assert_eq!(canonical_json(&value), r#"{"a":"\",\"b\":\"x"}"#);
        assert_ne!(canonical_json(&value), canonical_json(&json!({ "a": "", "b": "x" })));
    }

    #[test]
    fn the_digest_binds_kind_name_arguments_and_binding() {
        let base = action_digest("tool", "evidence.series", &json!({ "metric": "m" }), None);
        assert_eq!(base, action_digest("tool", "evidence.series", &json!({ "metric": "m" }), None));
        assert_ne!(
            base,
            action_digest("action", "evidence.series", &json!({ "metric": "m" }), None)
        );
        assert_ne!(base, action_digest("tool", "evidence.other", &json!({ "metric": "m" }), None));
        assert_ne!(base, action_digest("tool", "evidence.series", &json!({ "metric": "n" }), None));
        let bound = action_digest(
            "tool",
            "evidence.series",
            &json!({ "metric": "m" }),
            Some(&Digest::of(b"x")),
        );
        assert_ne!(base, bound);
        assert_ne!(
            bound,
            action_digest(
                "tool",
                "evidence.series",
                &json!({ "metric": "m" }),
                Some(&Digest::of(b"y"))
            )
        );
    }

    #[test]
    fn a_name_cannot_be_moved_into_the_arguments_to_collide() {
        let first = action_digest("tool", "ab", &json!({}), None);
        let second = action_digest("tool", "a", &json!({ "b": 1 }), None);
        assert_ne!(first, second);
    }
}
