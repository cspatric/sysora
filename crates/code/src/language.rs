use serde::Serialize;

use crate::path::RelativePath;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    C,
    Cpp,
    CSharp,
    Go,
    Java,
    JavaScript,
    Kotlin,
    Php,
    Python,
    Ruby,
    Rust,
    Scala,
    Shell,
    Swift,
    TypeScript,
}

impl Language {
    pub const ALL: [Self; 15] = [
        Self::C,
        Self::Cpp,
        Self::CSharp,
        Self::Go,
        Self::Java,
        Self::JavaScript,
        Self::Kotlin,
        Self::Php,
        Self::Python,
        Self::Ruby,
        Self::Rust,
        Self::Scala,
        Self::Shell,
        Self::Swift,
        Self::TypeScript,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::CSharp => "csharp",
            Self::Go => "go",
            Self::Java => "java",
            Self::JavaScript => "javascript",
            Self::Kotlin => "kotlin",
            Self::Php => "php",
            Self::Python => "python",
            Self::Ruby => "ruby",
            Self::Rust => "rust",
            Self::Scala => "scala",
            Self::Shell => "shell",
            Self::Swift => "swift",
            Self::TypeScript => "typescript",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        let lowered = name.to_ascii_lowercase();
        Self::ALL.into_iter().find(|language| language.name() == lowered).or(
            match lowered.as_str() {
                "js" => Some(Self::JavaScript),
                "ts" => Some(Self::TypeScript),
                "py" => Some(Self::Python),
                "rs" => Some(Self::Rust),
                "c++" => Some(Self::Cpp),
                "c#" => Some(Self::CSharp),
                "sh" | "bash" => Some(Self::Shell),
                _ => None,
            },
        )
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        let language = match extension.to_ascii_lowercase().as_str() {
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Self::Cpp,
            "cs" => Self::CSharp,
            "go" => Self::Go,
            "java" => Self::Java,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "kt" | "kts" => Self::Kotlin,
            "php" => Self::Php,
            "py" | "pyi" => Self::Python,
            "rb" => Self::Ruby,
            "rs" => Self::Rust,
            "scala" | "sc" => Self::Scala,
            "sh" | "bash" | "zsh" => Self::Shell,
            "swift" => Self::Swift,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            _ => return None,
        };
        Some(language)
    }

    pub fn from_path(path: &RelativePath) -> Option<Self> {
        path.file_name().rsplit_once('.').and_then(|(_, extension)| Self::from_extension(extension))
    }
}

#[cfg(test)]
mod tests {
    use super::Language;
    use crate::path::RelativePath;

    #[test]
    fn extensions_and_names_map_to_languages() {
        let path = RelativePath::parse("src/deep/main.RS").unwrap();
        assert_eq!(Language::from_path(&path), Some(Language::Rust));
        assert_eq!(Language::from_extension("tsx"), Some(Language::TypeScript));
        assert_eq!(Language::from_extension("md"), None);
        assert_eq!(Language::parse("Python"), Some(Language::Python));
        assert_eq!(Language::parse("js"), Some(Language::JavaScript));
        assert_eq!(Language::parse("cobol"), None);
        for language in Language::ALL {
            assert_eq!(Language::parse(language.name()), Some(language));
        }
        let no_extension = RelativePath::parse("Makefile").unwrap();
        assert_eq!(Language::from_path(&no_extension), None);
    }
}
