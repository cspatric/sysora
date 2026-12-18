use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "source", content = "value", rename_all = "snake_case")]
pub enum Fact<T> {
    #[default]
    Unknown,
    Declared(T),
    Discovered(T),
}

impl<T: Copy> Fact<T> {
    pub fn value(&self) -> Option<T> {
        match self {
            Self::Unknown => None,
            Self::Declared(value) | Self::Discovered(value) => Some(*value),
        }
    }

    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    pub fn source(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Declared(_) => "declared",
            Self::Discovered(_) => "discovered",
        }
    }

    pub fn resolve(declared: Self, discovered: Self) -> Self {
        match (declared, discovered) {
            (Self::Declared(value), _) => Self::Declared(value),
            (_, Self::Discovered(value)) | (Self::Discovered(value), Self::Unknown) => {
                Self::Discovered(value)
            }
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeclaredCapabilities {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub tool_calling: Option<bool>,
    pub streaming: Option<bool>,
    pub structured_output: Option<bool>,
    pub vision: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ModelCapabilities {
    pub context_window: Fact<u32>,
    pub max_output_tokens: Fact<u32>,
    pub tool_calling: Fact<bool>,
    pub streaming: Fact<bool>,
    pub structured_output: Fact<bool>,
    pub vision: Fact<bool>,
}

fn declared<T>(value: Option<T>) -> Fact<T> {
    value.map_or(Fact::Unknown, Fact::Declared)
}

impl ModelCapabilities {
    pub fn from_declared(values: DeclaredCapabilities) -> Self {
        Self {
            context_window: declared(values.context_window),
            max_output_tokens: declared(values.max_output_tokens),
            tool_calling: declared(values.tool_calling),
            streaming: declared(values.streaming),
            structured_output: declared(values.structured_output),
            vision: declared(values.vision),
        }
    }

    pub fn resolve(declared: &Self, discovered: &Self) -> Self {
        Self {
            context_window: Fact::resolve(declared.context_window, discovered.context_window),
            max_output_tokens: Fact::resolve(
                declared.max_output_tokens,
                discovered.max_output_tokens,
            ),
            tool_calling: Fact::resolve(declared.tool_calling, discovered.tool_calling),
            streaming: Fact::resolve(declared.streaming, discovered.streaming),
            structured_output: Fact::resolve(
                declared.structured_output,
                discovered.structured_output,
            ),
            vision: Fact::resolve(declared.vision, discovered.vision),
        }
    }

    pub fn supports_tools(&self) -> bool {
        self.tool_calling.value() == Some(true)
    }

    pub fn supports_streaming(&self) -> bool {
        self.streaming.value() == Some(true)
    }

    pub fn supports_structured_output(&self) -> bool {
        self.structured_output.value() == Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::{DeclaredCapabilities, Fact, ModelCapabilities};

    #[test]
    fn an_unknown_fact_has_no_value_and_says_so() {
        let fact: Fact<u32> = Fact::default();
        assert!(fact.is_unknown());
        assert_eq!(fact.value(), None);
        assert_eq!(fact.source(), "unknown");
    }

    #[test]
    fn the_operator_declaration_wins_over_what_the_endpoint_reported() {
        assert_eq!(
            Fact::resolve(Fact::Declared(4096), Fact::Discovered(8192)),
            Fact::Declared(4096)
        );
        assert_eq!(Fact::resolve(Fact::Unknown, Fact::Discovered(8192)), Fact::Discovered(8192));
        assert_eq!(Fact::resolve(Fact::Declared(1), Fact::Unknown), Fact::Declared(1));
        assert_eq!(Fact::<u32>::resolve(Fact::Unknown, Fact::Unknown), Fact::Unknown);
    }

    #[test]
    fn resolution_works_field_by_field_and_keeps_the_source() {
        let declared = ModelCapabilities::from_declared(DeclaredCapabilities {
            context_window: Some(32_768),
            tool_calling: Some(false),
            ..DeclaredCapabilities::default()
        });
        let discovered = ModelCapabilities {
            context_window: Fact::Discovered(8192),
            tool_calling: Fact::Discovered(true),
            vision: Fact::Discovered(true),
            ..ModelCapabilities::default()
        };
        let resolved = ModelCapabilities::resolve(&declared, &discovered);
        assert_eq!(resolved.context_window, Fact::Declared(32_768));
        assert_eq!(resolved.tool_calling, Fact::Declared(false));
        assert!(!resolved.supports_tools());
        assert_eq!(resolved.vision, Fact::Discovered(true));
        assert_eq!(resolved.streaming, Fact::Unknown);
        assert!(!resolved.supports_streaming());
        assert!(!resolved.supports_structured_output());
    }

    #[test]
    fn a_fact_serializes_with_its_source() {
        let json = serde_json::to_value(ModelCapabilities {
            context_window: Fact::Declared(8192),
            tool_calling: Fact::Discovered(true),
            ..ModelCapabilities::default()
        })
        .unwrap();
        assert_eq!(
            json["context_window"],
            serde_json::json!({"source": "declared", "value": 8192})
        );
        assert_eq!(
            json["tool_calling"],
            serde_json::json!({"source": "discovered", "value": true})
        );
        assert_eq!(json["vision"], serde_json::json!({"source": "unknown"}));
    }
}
