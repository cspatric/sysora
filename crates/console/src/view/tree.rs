use serde_json::Value;

use crate::html::Html;

pub(crate) const MAX_DEPTH: usize = 8;
pub(crate) const MAX_NODES: usize = 1500;
pub(crate) const MAX_ITEMS: usize = 100;
pub(crate) const MAX_BYTES: usize = 256 * 1024;
const KEY_CHARS: usize = 64;
const STRING_CHARS: usize = 300;

#[derive(Debug)]
struct Budget {
    nodes: usize,
    bytes_at_most: usize,
    notified: bool,
}

pub(crate) fn pick<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |current, key| current.get(*key))
}

pub(crate) fn render(html: &mut Html, value: &Value) {
    let mut budget =
        Budget { nodes: MAX_NODES, bytes_at_most: html.len() + MAX_BYTES, notified: false };
    html.raw("<ul class=\"tree\">");
    entry(html, None, value, 0, &mut budget);
    html.raw("</ul>");
}

fn exhausted(html: &mut Html, budget: &mut Budget) -> bool {
    if budget.nodes > 0 && html.len() < budget.bytes_at_most {
        return false;
    }
    if !budget.notified {
        budget.notified = true;
        html.raw(
            "<li>[the rest of this document is not shown: it is larger than the page bound]</li>",
        );
    }
    true
}

fn entry(html: &mut Html, label: Option<&str>, value: &Value, depth: usize, budget: &mut Budget) {
    if exhausted(html, budget) {
        return;
    }
    budget.nodes -= 1;
    html.raw("<li>");
    if let Some(label) = label {
        html.raw("<code>").field(label, KEY_CHARS).raw("</code>: ");
    }
    match value {
        Value::Null => {
            html.raw("null");
        }
        Value::Bool(flag) => {
            html.raw(if *flag { "true" } else { "false" });
        }
        Value::Number(number) => {
            html.number(number);
        }
        Value::String(text) => {
            html.raw("\"").field(text, STRING_CHARS).raw("\"");
        }
        Value::Array(items) => {
            if depth >= MAX_DEPTH {
                html.raw("[list of ").number(items.len()).raw(" items, nested too deeply to show]");
            } else if items.is_empty() {
                html.raw("[]");
            } else {
                html.raw("<ol>");
                for (shown, item) in items.iter().enumerate() {
                    if shown >= MAX_ITEMS {
                        html.raw("<li>[")
                            .number(items.len() - shown)
                            .raw(" more items not shown]</li>");
                        break;
                    }
                    entry(html, None, item, depth + 1, budget);
                    if budget.notified {
                        break;
                    }
                }
                html.raw("</ol>");
            }
        }
        Value::Object(map) => {
            if depth >= MAX_DEPTH {
                html.raw("{object with ")
                    .number(map.len())
                    .raw(" entries, nested too deeply to show}");
            } else if map.is_empty() {
                html.raw("{}");
            } else {
                html.raw("<ul>");
                for (shown, (key, item)) in map.iter().enumerate() {
                    if shown >= MAX_ITEMS {
                        html.raw("<li>[")
                            .number(map.len() - shown)
                            .raw(" more entries not shown]</li>");
                        break;
                    }
                    entry(html, Some(key), item, depth + 1, budget);
                    if budget.notified {
                        break;
                    }
                }
                html.raw("</ul>");
            }
        }
    }
    html.raw("</li>");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{MAX_BYTES, MAX_DEPTH, MAX_ITEMS, MAX_NODES, pick, render};
    use crate::html::Html;

    fn shown(value: &Value) -> String {
        let mut html = Html::new();
        render(&mut html, value);
        html.finish()
    }

    #[test]
    fn a_small_document_is_a_nested_list_with_escaped_text() {
        let out = shown(&json!({"a": {"b": [1, true, null, "<x>"]}, "k<": "v&"}));
        assert!(out.starts_with("<ul class=\"tree\">"));
        assert!(out.contains("<code>a</code>: <ul>"));
        assert!(out.contains("\"&lt;x&gt;\""));
        assert!(out.contains("<code>k&lt;</code>: \"v&amp;\""));
        assert!(out.contains("true") && out.contains("null"));
        assert!(!out.contains("<x>"));
    }

    #[test]
    fn depth_items_nodes_and_bytes_are_all_bounded() {
        let mut deep = json!("leaf");
        for _ in 0..200 {
            deep = json!({"n": deep});
        }
        let out = shown(&deep);
        assert!(out.contains("nested too deeply"));
        assert!(!out.contains("leaf"));
        assert!(out.matches("<ul>").count() <= MAX_DEPTH + 1);

        let wide = Value::Array((0..10_000).map(|n| json!(n)).collect());
        let out = shown(&wide);
        assert!(out.contains(&format!("{} more items not shown", 10_000 - MAX_ITEMS)));
        assert!(out.matches("<li>").count() <= MAX_ITEMS + 3);

        let broad = Value::Array(
            (0..100).map(|_| Value::Array((0..100).map(|n| json!(n)).collect())).collect(),
        );
        let out = shown(&broad);
        assert!(out.matches("<li>").count() <= MAX_NODES + 200);
        assert!(out.contains("not shown"));

        let heavy = Value::Array(
            (0..10)
                .map(|_| Value::Array((0..100).map(|_| json!({"k": "<".repeat(10_000)})).collect()))
                .collect(),
        );
        let out = shown(&heavy);
        assert!(out.len() <= MAX_BYTES + 4096, "{}", out.len());
        assert!(out.contains("the rest of this document is not shown"));
    }

    #[test]
    fn hostile_keys_and_strings_are_cleaned_and_cut() {
        let out = shown(&json!({"\u{202e}key<script>": "a\u{0}b".repeat(500)}));
        assert!(out.contains("[U+202E]key&lt;script&gt;"));
        assert!(out.contains("a[U+0000]b"));
        assert!(!out.contains('\u{202e}') && !out.contains('\0') && !out.contains("<script>"));
        assert!(out.contains('…'));
    }

    #[test]
    fn a_path_is_followed_through_objects_only() {
        let value = json!({"store": {"series": 12}, "list": [1]});
        assert_eq!(pick(&value, &["store", "series"]).and_then(Value::as_u64), Some(12));
        assert!(pick(&value, &["store", "missing"]).is_none());
        assert!(pick(&value, &["list", "x"]).is_none());
    }
}
