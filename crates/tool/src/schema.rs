use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::risk::Provenance;

pub const MAX_DEPTH: usize = 6;
pub const MAX_PROPERTIES: usize = 32;
pub const MAX_CHOICES: usize = 64;
pub const MAX_LIST_ITEMS: usize = 512;
pub const MAX_TEXT_BYTES: usize = 8 * 1024;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_IDENTIFIER_BYTES: usize = 128;
pub const MAX_NAME_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    Free,
    Identifier,
    Path,
}

impl TextFormat {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Identifier => "identifier",
            Self::Path => "path",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Schema {
    Boolean,
    Integer { min: Option<i64>, max: Option<i64> },
    Number { min: Option<f64>, max: Option<f64> },
    Text { format: TextFormat, max_bytes: usize },
    Choice(Vec<String>),
    List { items: Box<Schema>, max_items: usize },
    Object(ObjectSchema),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub name: String,
    pub schema: Schema,
    pub required: bool,
    pub description: String,
    pub provenance: Provenance,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectSchema {
    properties: Vec<Property>,
}

impl ObjectSchema {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn required(self, name: &str, schema: Schema, description: &str) -> Self {
        self.push(name, schema, true, description)
    }

    #[must_use]
    pub fn optional(self, name: &str, schema: Schema, description: &str) -> Self {
        self.push(name, schema, false, description)
    }

    #[must_use]
    pub fn with_provenance(mut self, name: &str, level: Provenance) -> Self {
        if let Some(property) = self.properties.iter_mut().find(|property| property.name == name) {
            property.provenance = level;
        }
        self
    }

    fn push(mut self, name: &str, schema: Schema, required: bool, description: &str) -> Self {
        self.properties.push(Property {
            name: name.to_owned(),
            schema,
            required,
            description: description.to_owned(),
            provenance: Provenance::ModelGenerated,
        });
        self
    }

    pub fn properties(&self) -> &[Property] {
        &self.properties
    }

    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties.iter().find(|property| property.name == name)
    }
}

impl Schema {
    pub const fn boolean() -> Self {
        Self::Boolean
    }

    pub const fn integer(min: Option<i64>, max: Option<i64>) -> Self {
        Self::Integer { min, max }
    }

    pub const fn number(min: Option<f64>, max: Option<f64>) -> Self {
        Self::Number { min, max }
    }

    pub const fn text(max_bytes: usize) -> Self {
        Self::Text { format: TextFormat::Free, max_bytes }
    }

    pub const fn identifier() -> Self {
        Self::Text { format: TextFormat::Identifier, max_bytes: MAX_IDENTIFIER_BYTES }
    }

    pub const fn path() -> Self {
        Self::Text { format: TextFormat::Path, max_bytes: MAX_PATH_BYTES }
    }

    pub fn choice(values: &[&str]) -> Self {
        Self::Choice(values.iter().map(|value| (*value).to_owned()).collect())
    }

    pub fn list(items: Self, max_items: usize) -> Self {
        Self::List { items: Box::new(items), max_items }
    }

    pub const fn object(object: ObjectSchema) -> Self {
        Self::Object(object)
    }

    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer { .. } => "integer",
            Self::Number { .. } => "number",
            Self::Text { .. } | Self::Choice(_) => "string",
            Self::List { .. } => "array",
            Self::Object(_) => "object",
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DefinitionError {
    #[error("{path}: nesting is deeper than {MAX_DEPTH} levels")]
    TooDeep { path: String },
    #[error("{path}: more than {MAX_PROPERTIES} properties")]
    TooManyProperties { path: String },
    #[error("{path}: `{name}` is not a valid property name")]
    BadName { path: String, name: String },
    #[error("{path}: the property `{name}` appears twice")]
    DuplicateName { path: String, name: String },
    #[error("{path}: a choice needs between 1 and {MAX_CHOICES} distinct non-empty values")]
    BadChoice { path: String },
    #[error("{path}: the minimum is above the maximum or a bound is not finite")]
    BadRange { path: String },
    #[error("{path}: the text limit must be between 1 and {limit} bytes")]
    BadTextLimit { path: String, limit: usize },
    #[error("{path}: a list holds between 1 and {MAX_LIST_ITEMS} items")]
    BadListLimit { path: String },
}

pub fn valid_property_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    name.len() <= MAX_NAME_BYTES
        && first.is_ascii_lowercase()
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

impl Schema {
    pub fn check_definition(&self) -> Result<(), DefinitionError> {
        self.check_at("", 0)
    }

    fn check_at(&self, path: &str, depth: usize) -> Result<(), DefinitionError> {
        let here = if path.is_empty() { "/".to_owned() } else { path.to_owned() };
        if depth > MAX_DEPTH {
            return Err(DefinitionError::TooDeep { path: here });
        }
        match self {
            Self::Boolean => Ok(()),
            Self::Integer { min, max } => match (min, max) {
                (Some(low), Some(high)) if low > high => {
                    Err(DefinitionError::BadRange { path: here })
                }
                _ => Ok(()),
            },
            Self::Number { min, max } => {
                let finite = |bound: &Option<f64>| bound.is_none_or(f64::is_finite);
                let ordered = match (min, max) {
                    (Some(low), Some(high)) => low <= high,
                    _ => true,
                };
                if finite(min) && finite(max) && ordered {
                    Ok(())
                } else {
                    Err(DefinitionError::BadRange { path: here })
                }
            }
            Self::Text { format, max_bytes } => {
                let limit = match format {
                    TextFormat::Free => MAX_TEXT_BYTES,
                    TextFormat::Identifier => MAX_IDENTIFIER_BYTES,
                    TextFormat::Path => MAX_PATH_BYTES,
                };
                if (1..=limit).contains(max_bytes) {
                    Ok(())
                } else {
                    Err(DefinitionError::BadTextLimit { path: here, limit })
                }
            }
            Self::Choice(values) => {
                let distinct: BTreeSet<&String> = values.iter().collect();
                let sound = (1..=MAX_CHOICES).contains(&values.len())
                    && distinct.len() == values.len()
                    && values
                        .iter()
                        .all(|value| !value.is_empty() && value.len() <= MAX_NAME_BYTES);
                if sound { Ok(()) } else { Err(DefinitionError::BadChoice { path: here }) }
            }
            Self::List { items, max_items } => {
                if !(1..=MAX_LIST_ITEMS).contains(max_items) {
                    return Err(DefinitionError::BadListLimit { path: here });
                }
                items.check_at(&format!("{path}/*"), depth + 1)
            }
            Self::Object(object) => {
                if object.properties.len() > MAX_PROPERTIES {
                    return Err(DefinitionError::TooManyProperties { path: here });
                }
                let mut seen = BTreeSet::new();
                for property in &object.properties {
                    if !valid_property_name(&property.name) {
                        return Err(DefinitionError::BadName {
                            path: here,
                            name: property.name.clone(),
                        });
                    }
                    if !seen.insert(property.name.as_str()) {
                        return Err(DefinitionError::DuplicateName {
                            path: here,
                            name: property.name.clone(),
                        });
                    }
                    property.schema.check_at(&format!("{path}/{}", property.name), depth + 1)?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Problem {
    #[error("expected {expected}, found {found}")]
    Type { expected: &'static str, found: &'static str },
    #[error("the property `{0}` is required")]
    Missing(String),
    #[error("the property `{0}` is not part of the schema")]
    Unknown(String),
    #[error("{found} is below the minimum {limit}")]
    TooSmall { limit: String, found: String },
    #[error("{found} is above the maximum {limit}")]
    TooLarge { limit: String, found: String },
    #[error("{found} bytes exceed the limit of {limit}")]
    TooLong { limit: usize, found: usize },
    #[error("{found} items exceed the limit of {limit}")]
    TooManyItems { limit: usize, found: usize },
    #[error("`{0}` is not one of the allowed values")]
    NotAllowed(String),
    #[error("not a valid {format}: {reason}")]
    Format { format: &'static str, reason: &'static str },
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("{path}: {problem}")]
pub struct SchemaError {
    pub path: String,
    pub problem: Problem,
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn pointer(path: &str, token: &str) -> String {
    let escaped = token.replace('~', "~0").replace('/', "~1");
    format!("{path}/{escaped}")
}

fn shown(text: &str) -> String {
    text.chars().take(40).collect()
}

fn here(path: &str) -> String {
    if path.is_empty() { "/".to_owned() } else { path.to_owned() }
}

fn fail(path: &str, problem: Problem) -> SchemaError {
    SchemaError { path: here(path), problem }
}

pub fn check_identifier(text: &str) -> Result<(), &'static str> {
    let mut bytes = text.bytes();
    let Some(first) = bytes.next() else {
        return Err("it is empty");
    };
    if !first.is_ascii_alphanumeric() {
        return Err("it must start with a letter or a digit");
    }
    if bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-')) {
        Ok(())
    } else {
        Err("it holds a character other than letters, digits, '.', '_', ':' and '-'")
    }
}

pub fn check_path(text: &str) -> Result<(), &'static str> {
    if text.contains('\0') {
        return Err("it holds a NUL byte");
    }
    if !text.starts_with('/') {
        return Err("it is not absolute");
    }
    if text == "/" {
        return Ok(());
    }
    if text.ends_with('/') {
        return Err("it ends with a slash");
    }
    for component in text[1..].split('/') {
        match component {
            "" => return Err("it holds an empty component"),
            "." | ".." => return Err("it is not in normal form"),
            _ => {}
        }
    }
    Ok(())
}

impl Schema {
    pub fn validate(&self, value: &Value) -> Result<(), SchemaError> {
        self.validate_at(value, "")
    }

    fn validate_at(&self, value: &Value, path: &str) -> Result<(), SchemaError> {
        match self {
            Self::Boolean => match value {
                Value::Bool(_) => Ok(()),
                other => {
                    Err(fail(path, Problem::Type { expected: "boolean", found: kind_of(other) }))
                }
            },
            Self::Integer { min, max } => validate_integer(value, *min, *max, path),
            Self::Number { min, max } => validate_number(value, *min, *max, path),
            Self::Text { format, max_bytes } => validate_text(value, *format, *max_bytes, path),
            Self::Choice(values) => {
                let Value::String(text) = value else {
                    return Err(fail(
                        path,
                        Problem::Type { expected: "string", found: kind_of(value) },
                    ));
                };
                if values.iter().any(|allowed| allowed == text) {
                    Ok(())
                } else {
                    Err(fail(path, Problem::NotAllowed(shown(text))))
                }
            }
            Self::List { items, max_items } => {
                let Value::Array(entries) = value else {
                    return Err(fail(
                        path,
                        Problem::Type { expected: "array", found: kind_of(value) },
                    ));
                };
                if entries.len() > *max_items {
                    return Err(fail(
                        path,
                        Problem::TooManyItems { limit: *max_items, found: entries.len() },
                    ));
                }
                for (index, entry) in entries.iter().enumerate() {
                    items.validate_at(entry, &pointer(path, &index.to_string()))?;
                }
                Ok(())
            }
            Self::Object(object) => validate_object(object, value, path),
        }
    }
}

fn validate_integer(
    value: &Value,
    min: Option<i64>,
    max: Option<i64>,
    path: &str,
) -> Result<(), SchemaError> {
    let Some(number) = value.as_i64() else {
        return Err(fail(path, Problem::Type { expected: "integer", found: kind_of(value) }));
    };
    if let Some(limit) = min
        && number < limit
    {
        return Err(fail(
            path,
            Problem::TooSmall { limit: limit.to_string(), found: number.to_string() },
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(fail(
            path,
            Problem::TooLarge { limit: limit.to_string(), found: number.to_string() },
        ));
    }
    Ok(())
}

fn validate_number(
    value: &Value,
    min: Option<f64>,
    max: Option<f64>,
    path: &str,
) -> Result<(), SchemaError> {
    let Some(number) = value.as_f64().filter(|number| number.is_finite()) else {
        return Err(fail(path, Problem::Type { expected: "number", found: kind_of(value) }));
    };
    if let Some(limit) = min
        && number < limit
    {
        return Err(fail(
            path,
            Problem::TooSmall { limit: limit.to_string(), found: number.to_string() },
        ));
    }
    if let Some(limit) = max
        && number > limit
    {
        return Err(fail(
            path,
            Problem::TooLarge { limit: limit.to_string(), found: number.to_string() },
        ));
    }
    Ok(())
}

fn validate_text(
    value: &Value,
    format: TextFormat,
    max_bytes: usize,
    path: &str,
) -> Result<(), SchemaError> {
    let Value::String(text) = value else {
        return Err(fail(path, Problem::Type { expected: "string", found: kind_of(value) }));
    };
    if text.len() > max_bytes {
        return Err(fail(path, Problem::TooLong { limit: max_bytes, found: text.len() }));
    }
    if text.contains('\0') {
        return Err(fail(
            path,
            Problem::Format { format: format.name(), reason: "it holds a NUL byte" },
        ));
    }
    let outcome = match format {
        TextFormat::Free => Ok(()),
        TextFormat::Identifier => check_identifier(text),
        TextFormat::Path => check_path(text),
    };
    outcome.map_err(|reason| fail(path, Problem::Format { format: format.name(), reason }))
}

fn validate_object(object: &ObjectSchema, value: &Value, path: &str) -> Result<(), SchemaError> {
    let Value::Object(map) = value else {
        return Err(fail(path, Problem::Type { expected: "object", found: kind_of(value) }));
    };
    for key in map.keys() {
        if object.property(key).is_none() {
            return Err(fail(path, Problem::Unknown(shown(key))));
        }
    }
    for property in object.properties() {
        match map.get(&property.name) {
            Some(inner) => property.schema.validate_at(inner, &pointer(path, &property.name))?,
            None if property.required => {
                return Err(fail(path, Problem::Missing(property.name.clone())));
            }
            None => {}
        }
    }
    Ok(())
}

impl Schema {
    pub fn to_json_schema(&self) -> Value {
        match self {
            Self::Boolean => json!({ "type": "boolean" }),
            Self::Integer { min, max } => {
                let mut map = Map::new();
                map.insert("type".to_owned(), json!("integer"));
                if let Some(limit) = min {
                    map.insert("minimum".to_owned(), json!(limit));
                }
                if let Some(limit) = max {
                    map.insert("maximum".to_owned(), json!(limit));
                }
                Value::Object(map)
            }
            Self::Number { min, max } => {
                let mut map = Map::new();
                map.insert("type".to_owned(), json!("number"));
                if let Some(limit) = min {
                    map.insert("minimum".to_owned(), json!(limit));
                }
                if let Some(limit) = max {
                    map.insert("maximum".to_owned(), json!(limit));
                }
                Value::Object(map)
            }
            Self::Text { format, max_bytes } => {
                let mut map = Map::new();
                map.insert("type".to_owned(), json!("string"));
                map.insert("maxLength".to_owned(), json!(max_bytes));
                match format {
                    TextFormat::Free => {}
                    TextFormat::Identifier => {
                        map.insert("pattern".to_owned(), json!("^[A-Za-z0-9][A-Za-z0-9._:-]*$"));
                    }
                    TextFormat::Path => {
                        map.insert("pattern".to_owned(), json!("^/"));
                        map.insert("x-sysora-format".to_owned(), json!("normalized-absolute-path"));
                    }
                }
                Value::Object(map)
            }
            Self::Choice(values) => json!({ "type": "string", "enum": values }),
            Self::List { items, max_items } => {
                json!({ "type": "array", "items": items.to_json_schema(), "maxItems": max_items })
            }
            Self::Object(object) => {
                let mut properties = Map::new();
                let mut required = Vec::new();
                for property in object.properties() {
                    let mut inner = property.schema.to_json_schema();
                    if let Value::Object(map) = &mut inner {
                        map.insert("description".to_owned(), json!(property.description));
                        map.insert(
                            "x-sysora-provenance".to_owned(),
                            json!(property.provenance.name()),
                        );
                    }
                    properties.insert(property.name.clone(), inner);
                    if property.required {
                        required.push(property.name.clone());
                    }
                }
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": properties,
                    "required": required,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        DefinitionError, MAX_DEPTH, MAX_PROPERTIES, ObjectSchema, Problem, Schema,
        check_identifier, check_path, valid_property_name,
    };
    use crate::risk::Provenance;

    fn series_input() -> Schema {
        Schema::object(
            ObjectSchema::new()
                .required("metric", Schema::identifier(), "the metric name")
                .optional("last_seconds", Schema::integer(Some(10), Some(3600)), "the window")
                .optional("state", Schema::choice(&["open", "closed"]), "which incidents")
                .optional("path", Schema::path(), "a path")
                .optional("ratio", Schema::number(Some(0.0), Some(1.0)), "a ratio")
                .optional("flag", Schema::boolean(), "a flag")
                .optional("note", Schema::text(16), "free text")
                .optional("names", Schema::list(Schema::identifier(), 3), "names"),
        )
    }

    fn problem(schema: &Schema, value: &serde_json::Value) -> Problem {
        schema.validate(value).unwrap_err().problem
    }

    #[test]
    fn a_conforming_value_is_accepted() {
        let value = json!({
            "metric": "mem.used_percent", "last_seconds": 60, "state": "open",
            "path": "/var/lib/sysora", "ratio": 0.5, "flag": true, "note": "hello",
            "names": ["a", "b"]
        });
        series_input().validate(&value).unwrap();
        series_input().validate(&json!({ "metric": "m" })).unwrap();
    }

    #[test]
    fn a_missing_required_property_and_an_unknown_one_are_refused() {
        let schema = series_input();
        assert_eq!(problem(&schema, &json!({})), Problem::Missing("metric".to_owned()));
        assert_eq!(
            problem(&schema, &json!({ "metric": "m", "extra": 1 })),
            Problem::Unknown("extra".to_owned())
        );
    }

    #[test]
    fn types_are_strict() {
        let schema = series_input();
        for (name, value) in [
            ("metric", json!(5)),
            ("last_seconds", json!("60")),
            ("last_seconds", json!(60.5)),
            ("last_seconds", json!(1e3)),
            ("flag", json!("true")),
            ("ratio", json!("0.5")),
            ("names", json!("a")),
            ("state", json!(1)),
        ] {
            let mut input = json!({ "metric": "m" });
            input[name] = value;
            assert!(matches!(problem(&schema, &input), Problem::Type { .. }), "{name}");
        }
        assert!(matches!(problem(&schema, &json!([])), Problem::Type { expected: "object", .. }));
        assert!(matches!(problem(&schema, &json!(null)), Problem::Type { .. }));
    }

    #[test]
    fn bounds_are_inclusive_and_reported() {
        let schema = series_input();
        schema.validate(&json!({ "metric": "m", "last_seconds": 10 })).unwrap();
        schema.validate(&json!({ "metric": "m", "last_seconds": 3600 })).unwrap();
        assert!(matches!(
            problem(&schema, &json!({ "metric": "m", "last_seconds": 9 })),
            Problem::TooSmall { .. }
        ));
        assert!(matches!(
            problem(&schema, &json!({ "metric": "m", "last_seconds": 3601 })),
            Problem::TooLarge { .. }
        ));
        assert!(matches!(
            problem(&schema, &json!({ "metric": "m", "ratio": 1.5 })),
            Problem::TooLarge { .. }
        ));
        assert!(matches!(
            problem(&schema, &json!({ "metric": "m", "note": "x".repeat(17) })),
            Problem::TooLong { limit: 16, found: 17 }
        ));
        assert!(matches!(
            problem(&schema, &json!({ "metric": "m", "names": ["a", "b", "c", "d"] })),
            Problem::TooManyItems { .. }
        ));
    }

    #[test]
    fn a_choice_accepts_only_its_values_and_echoes_little() {
        let schema = series_input();
        let error =
            schema.validate(&json!({ "metric": "m", "state": "x".repeat(200) })).unwrap_err();
        assert!(matches!(error.problem, Problem::NotAllowed(_)));
        assert!(error.to_string().len() < 150, "{error}");
        assert_eq!(error.path, "/state");
    }

    #[test]
    fn identifiers_and_paths_are_checked_for_form() {
        for good in ["a", "mem.used_percent", "A1:b-c_d", "9lives"] {
            check_identifier(good).unwrap();
        }
        for bad in ["", ".x", "a b", "a/b", "a\n", "é"] {
            assert!(check_identifier(bad).is_err(), "{bad:?}");
        }
        for good in ["/", "/etc", "/var/lib/sysora", "/a.b/.c"] {
            check_path(good).unwrap();
        }
        for bad in ["", "etc", "/etc/", "/a//b", "/a/./b", "/a/../b", "/..", "/a\0b", "//"] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn text_with_a_nul_byte_is_refused_and_the_error_never_echoes_free_text() {
        let schema = series_input();
        let error =
            schema.validate(&json!({ "metric": "m", "note": "secret\u{0}tail" })).unwrap_err();
        assert!(!error.to_string().contains("secret"), "{error}");
        let error = schema
            .validate(&json!({ "metric": "bad metric with a password=hunter2" }))
            .unwrap_err();
        assert!(!error.to_string().contains("hunter2"), "{error}");
    }

    #[test]
    fn error_paths_are_json_pointers() {
        let schema = Schema::object(ObjectSchema::new().required(
            "outer",
            Schema::list(
                Schema::object(ObjectSchema::new().required("a/b", Schema::boolean(), "")),
                4,
            ),
            "",
        ));
        let error = schema.validate(&json!({ "outer": [{ "a/b": true }, { "a/b": 1 }] }));
        assert_eq!(error.unwrap_err().path, "/outer/1/a~1b");
    }

    #[test]
    fn the_definition_is_checked_for_depth_size_names_and_ranges() {
        series_input().check_definition().unwrap();
        let mut deep = Schema::boolean();
        for _ in 0..=MAX_DEPTH {
            deep = Schema::list(deep, 1);
        }
        assert!(matches!(deep.check_definition(), Err(DefinitionError::TooDeep { .. })));
        let many = (0..=MAX_PROPERTIES).fold(ObjectSchema::new(), |object, index| {
            object.optional(&format!("p{index}"), Schema::boolean(), "")
        });
        assert!(matches!(
            Schema::object(many).check_definition(),
            Err(DefinitionError::TooManyProperties { .. })
        ));
        let bad_name =
            Schema::object(ObjectSchema::new().required("Bad-Name", Schema::boolean(), ""));
        assert!(matches!(bad_name.check_definition(), Err(DefinitionError::BadName { .. })));
        let twice =
            Schema::object(ObjectSchema::new().required("a", Schema::boolean(), "").required(
                "a",
                Schema::boolean(),
                "",
            ));
        assert!(matches!(twice.check_definition(), Err(DefinitionError::DuplicateName { .. })));
        assert!(matches!(
            Schema::integer(Some(5), Some(1)).check_definition(),
            Err(DefinitionError::BadRange { .. })
        ));
        assert!(matches!(
            Schema::number(Some(f64::NAN), None).check_definition(),
            Err(DefinitionError::BadRange { .. })
        ));
        assert!(matches!(
            Schema::choice(&[]).check_definition(),
            Err(DefinitionError::BadChoice { .. })
        ));
        assert!(matches!(
            Schema::choice(&["a", "a"]).check_definition(),
            Err(DefinitionError::BadChoice { .. })
        ));
        assert!(matches!(
            Schema::text(0).check_definition(),
            Err(DefinitionError::BadTextLimit { .. })
        ));
        assert!(matches!(
            Schema::text(1 << 20).check_definition(),
            Err(DefinitionError::BadTextLimit { .. })
        ));
        assert!(matches!(
            Schema::list(Schema::boolean(), 0).check_definition(),
            Err(DefinitionError::BadListLimit { .. })
        ));
    }

    #[test]
    fn property_names_are_snake_case() {
        for good in ["a", "last_seconds", "x1"] {
            assert!(valid_property_name(good), "{good}");
        }
        for bad in ["", "1a", "A", "a-b", "a.b", &"a".repeat(65)] {
            assert!(!valid_property_name(bad), "{bad}");
        }
    }

    #[test]
    fn provenance_defaults_to_model_generated_and_can_be_changed() {
        let object = ObjectSchema::new()
            .required("a", Schema::boolean(), "")
            .required("b", Schema::boolean(), "")
            .with_provenance("b", Provenance::Operator)
            .with_provenance("missing", Provenance::Trusted);
        assert_eq!(object.property("a").unwrap().provenance, Provenance::ModelGenerated);
        assert_eq!(object.property("b").unwrap().provenance, Provenance::Operator);
        assert!(object.property("missing").is_none());
    }

    #[test]
    fn the_json_schema_is_closed_and_lists_what_is_required() {
        let value = series_input().to_json_schema();
        assert_eq!(value["type"], "object");
        assert_eq!(value["additionalProperties"], false);
        assert_eq!(value["required"], json!(["metric"]));
        assert_eq!(value["properties"]["last_seconds"]["minimum"], 10);
        assert_eq!(value["properties"]["last_seconds"]["maximum"], 3600);
        assert_eq!(value["properties"]["state"]["enum"], json!(["open", "closed"]));
        assert_eq!(value["properties"]["names"]["maxItems"], 3);
        assert_eq!(value["properties"]["metric"]["pattern"], "^[A-Za-z0-9][A-Za-z0-9._:-]*$");
        assert_eq!(value["properties"]["metric"]["x-sysora-provenance"], "model-generated");
        assert_eq!(value["properties"]["metric"]["description"], "the metric name");
    }
}
