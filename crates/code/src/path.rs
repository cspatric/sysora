use std::fmt;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_COMPONENT_BYTES: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PathError {
    #[error("the path is empty")]
    Empty,
    #[error("the path is longer than 4096 bytes")]
    TooLong,
    #[error("a component of the path is longer than 255 bytes")]
    ComponentTooLong,
    #[error("the path is absolute")]
    Absolute,
    #[error("the path ends with a separator")]
    TrailingSeparator,
    #[error("the path has an empty component")]
    EmptyComponent,
    #[error("a component of the path contains a separator")]
    Separator,
    #[error("the path has a `.` component")]
    CurrentDirectory,
    #[error("the path has a `..` component")]
    ParentDirectory,
    #[error("the path contains a NUL byte")]
    Nul,
    #[error("the path contains a control character")]
    Control,
    #[error("the path contains a backslash")]
    Backslash,
    #[error("the path contains an invisible or direction changing character")]
    Invisible,
    #[error("the path names the version control directory")]
    Protected,
    #[error("the path is not valid UTF-8")]
    NotUtf8,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelativePath(String);

impl RelativePath {
    pub fn parse(text: &str) -> Result<Self, PathError> {
        if text.is_empty() {
            return Err(PathError::Empty);
        }
        if text.len() > MAX_PATH_BYTES {
            return Err(PathError::TooLong);
        }
        if text.starts_with('/') {
            return Err(PathError::Absolute);
        }
        if text.ends_with('/') {
            return Err(PathError::TrailingSeparator);
        }
        for component in text.split('/') {
            validate_component(component)?;
        }
        Ok(Self(text.to_owned()))
    }

    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, PathError> {
        Self::parse(std::str::from_utf8(bytes).map_err(|_| PathError::NotUtf8)?)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn components(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.0.split('/')
    }

    pub fn depth(&self) -> usize {
        self.components().count()
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or_default()
    }

    pub fn parent(&self) -> Option<Self> {
        self.0.rsplit_once('/').map(|(parent, _)| Self(parent.to_owned()))
    }

    pub fn join(&self, component: &str) -> Result<Self, PathError> {
        validate_component(component)?;
        let joined = format!("{}/{component}", self.0);
        if joined.len() > MAX_PATH_BYTES {
            return Err(PathError::TooLong);
        }
        Ok(Self(joined))
    }

    pub fn starts_with(&self, prefix: &Self) -> bool {
        self.0 == prefix.0
            || (self.0.len() > prefix.0.len()
                && self.0.starts_with(&prefix.0)
                && self.0.as_bytes()[prefix.0.len()] == b'/')
    }

    pub fn collision_key(&self) -> String {
        self.components().map(fold).collect::<Vec<_>>().join("/")
    }
}

impl fmt::Display for RelativePath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl serde::Serialize for RelativePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl AsRef<str> for RelativePath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

pub fn validate_component(component: &str) -> Result<(), PathError> {
    if component.is_empty() {
        return Err(PathError::EmptyComponent);
    }
    if component.contains('/') {
        return Err(PathError::Separator);
    }
    if component == "." {
        return Err(PathError::CurrentDirectory);
    }
    if component == ".." {
        return Err(PathError::ParentDirectory);
    }
    if component.len() > MAX_COMPONENT_BYTES {
        return Err(PathError::ComponentTooLong);
    }
    for character in component.chars() {
        if character == '\0' {
            return Err(PathError::Nul);
        }
        if character == '\\' {
            return Err(PathError::Backslash);
        }
        if character.is_control() {
            return Err(PathError::Control);
        }
        if is_invisible(character) {
            return Err(PathError::Invisible);
        }
    }
    if is_protected(component) {
        return Err(PathError::Protected);
    }
    Ok(())
}

pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= MAX_COMPONENT_BYTES
        && !name.contains(['/', '\0'])
}

fn is_protected(component: &str) -> bool {
    let folded = fold(component);
    folded == ".git" || folded == "git~1"
}

fn fold(component: &str) -> String {
    let stem = component.split(':').next().unwrap_or_default();
    let normalized: String = stem.nfkc().filter(|character| !is_invisible(*character)).collect();
    normalized.trim_end_matches(['.', ' ']).to_lowercase()
}

fn is_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::{PathError, RelativePath, is_plain_name, validate_component};

    const ATTACKS: [(&str, PathError); 37] = [
        ("", PathError::Empty),
        ("/etc/passwd", PathError::Absolute),
        ("//etc/passwd", PathError::Absolute),
        ("../etc/passwd", PathError::ParentDirectory),
        ("a/../../etc/passwd", PathError::ParentDirectory),
        ("a/b/..", PathError::ParentDirectory),
        ("..", PathError::ParentDirectory),
        (".", PathError::CurrentDirectory),
        ("./a", PathError::CurrentDirectory),
        ("a/./b", PathError::CurrentDirectory),
        ("a//b", PathError::EmptyComponent),
        ("a/", PathError::TrailingSeparator),
        ("a\\b", PathError::Backslash),
        ("..\\..\\windows", PathError::Backslash),
        ("C:\\Windows\\system32", PathError::Backslash),
        ("a/b\0c", PathError::Nul),
        ("a\nb", PathError::Control),
        ("a\tb", PathError::Control),
        ("a\u{7f}b", PathError::Control),
        ("a\u{85}b", PathError::Control),
        ("a/\u{202e}txt.exe", PathError::Invisible),
        ("a\u{200b}b", PathError::Invisible),
        ("a\u{feff}b", PathError::Invisible),
        ("a\u{2066}b", PathError::Invisible),
        (".git", PathError::Protected),
        (".git/config", PathError::Protected),
        ("a/.git/hooks/pre-commit", PathError::Protected),
        (".GIT/hooks/pre-commit", PathError::Protected),
        (".Git/config", PathError::Protected),
        (".git.", PathError::Protected),
        (".git ", PathError::Protected),
        ("git~1/config", PathError::Protected),
        ("GIT~1/config", PathError::Protected),
        (".git::$INDEX_ALLOCATION/config", PathError::Protected),
        ("\u{ff0e}\u{ff47}\u{ff49}\u{ff54}/config", PathError::Protected),
        ("\u{ff0e}GIT/config", PathError::Protected),
        (".g\u{200c}it/config", PathError::Invisible),
    ];

    #[test]
    fn the_attack_corpus_is_refused_with_the_expected_reason() {
        let mut wrong = Vec::new();
        for (text, expected) in ATTACKS {
            match RelativePath::parse(text) {
                Err(found) if found == expected => {}
                other => wrong.push(format!("{text:?}: expected {expected:?}, got {other:?}")),
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn ordinary_paths_are_accepted() {
        for text in [
            "src/main.rs",
            "a",
            ".github/workflows/ci.yml",
            ".gitignore",
            ".gitattributes",
            ".gitmodules",
            ".gitkeep",
            "a.git/config",
            "my.git",
            "docs/ünicode café.md",
            "dir with spaces/file name.txt",
            "日本語/ファイル.txt",
            "a/b/c/d/e/f",
            "..a",
            "a..",
            "...",
            "-rf",
            "~/x",
        ] {
            let path = RelativePath::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(path.as_str(), text);
        }
    }

    #[test]
    fn length_limits_are_enforced() {
        assert_eq!(RelativePath::parse(&"a".repeat(256)), Err(PathError::ComponentTooLong));
        assert!(RelativePath::parse(&"a".repeat(255)).is_ok());
        let long = vec!["a".repeat(100); 50].join("/");
        assert_eq!(RelativePath::parse(&long), Err(PathError::TooLong));
        let at_limit = format!("{}/{}", "a".repeat(255), "b".repeat(255));
        assert!(RelativePath::parse(&at_limit).is_ok());
    }

    #[test]
    fn bytes_that_are_not_utf8_are_refused() {
        assert_eq!(RelativePath::parse_bytes(b"a/\xff"), Err(PathError::NotUtf8));
        assert_eq!(RelativePath::parse_bytes(b"a/b").unwrap().as_str(), "a/b");
    }

    #[test]
    fn components_parent_and_file_name_agree() {
        let path = RelativePath::parse("src/code/path.rs").unwrap();
        assert_eq!(path.components().collect::<Vec<_>>(), ["src", "code", "path.rs"]);
        assert_eq!(path.depth(), 3);
        assert_eq!(path.file_name(), "path.rs");
        assert_eq!(path.parent().unwrap().as_str(), "src/code");
        assert_eq!(RelativePath::parse("top").unwrap().parent(), None);
        assert_eq!(RelativePath::parse("top").unwrap().file_name(), "top");
    }

    #[test]
    fn join_applies_the_same_rules() {
        let base = RelativePath::parse("src").unwrap();
        assert_eq!(base.join("main.rs").unwrap().as_str(), "src/main.rs");
        assert_eq!(base.join(".."), Err(PathError::ParentDirectory));
        assert_eq!(base.join("a/b"), Err(PathError::Separator));
        assert_eq!(base.join("../x"), Err(PathError::Separator));
        assert_eq!(base.join(".git"), Err(PathError::Protected));
        assert_eq!(base.join(""), Err(PathError::EmptyComponent));
    }

    #[test]
    fn a_prefix_must_end_on_a_component_boundary() {
        let parent = RelativePath::parse("src/a").unwrap();
        assert!(RelativePath::parse("src/a/b").unwrap().starts_with(&parent));
        assert!(RelativePath::parse("src/a").unwrap().starts_with(&parent));
        assert!(!RelativePath::parse("src/ab").unwrap().starts_with(&parent));
        assert!(!RelativePath::parse("src").unwrap().starts_with(&parent));
    }

    #[test]
    fn paths_that_collide_on_a_normalizing_or_case_folding_filesystem_share_a_key() {
        let composed = RelativePath::parse("caf\u{e9}/README").unwrap();
        let decomposed = RelativePath::parse("cafe\u{301}/readme").unwrap();
        assert_ne!(composed, decomposed);
        assert_eq!(composed.collision_key(), decomposed.collision_key());
        let other = RelativePath::parse("cafe/readme").unwrap();
        assert_ne!(composed.collision_key(), other.collision_key());
    }

    #[test]
    fn plain_names_exclude_separators_and_dot_entries() {
        for name in ["a", ".hidden", "with space", "\u{e9}"] {
            assert!(is_plain_name(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256)] {
            assert!(!is_plain_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_single_component_is_validated_like_a_path() {
        assert_eq!(validate_component("a"), Ok(()));
        assert_eq!(validate_component(".GIT"), Err(PathError::Protected));
        assert_eq!(validate_component("a\\b"), Err(PathError::Backslash));
    }
}
