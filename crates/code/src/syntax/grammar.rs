use tree_sitter::Language as Grammar;

use crate::language::Language;

pub(super) const SUPPORTED: [Language; 7] = [
    Language::C,
    Language::Go,
    Language::Java,
    Language::JavaScript,
    Language::Python,
    Language::Rust,
    Language::TypeScript,
];

pub(super) fn is_supported(language: Language) -> bool {
    SUPPORTED.contains(&language)
}

pub(super) fn is_compiled(language: Language) -> bool {
    grammar(language, false).is_some()
}

pub(super) fn grammar(language: Language, tsx: bool) -> Option<Grammar> {
    match language {
        #[cfg(feature = "lang-c")]
        Language::C => Some(tree_sitter_c::LANGUAGE.into()),
        #[cfg(feature = "lang-go")]
        Language::Go => Some(tree_sitter_go::LANGUAGE.into()),
        #[cfg(feature = "lang-java")]
        Language::Java => Some(tree_sitter_java::LANGUAGE.into()),
        #[cfg(feature = "lang-javascript")]
        Language::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
        #[cfg(feature = "lang-python")]
        Language::Python => Some(tree_sitter_python::LANGUAGE.into()),
        #[cfg(feature = "lang-rust")]
        Language::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        #[cfg(feature = "lang-typescript")]
        Language::TypeScript => Some(if tsx {
            tree_sitter_typescript::LANGUAGE_TSX.into()
        } else {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        }),
        _ => {
            let _ = tsx;
            None
        }
    }
}

pub(super) fn symbol_query(language: Language) -> &'static str {
    match language {
        Language::C => super::queries::C,
        Language::Go => super::queries::GO,
        Language::Java => super::queries::JAVA,
        Language::JavaScript => super::queries::JAVASCRIPT,
        Language::Python => super::queries::PYTHON,
        Language::Rust => super::queries::RUST,
        Language::TypeScript => super::queries::TYPESCRIPT,
        _ => "",
    }
}
