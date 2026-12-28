use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use sysora_tool::MAX_PATH_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedPath {
    Canonical(String),
    Unresolvable,
}

pub trait PathResolver: Send + Sync {
    fn canonicalize(&self, path: &str) -> Option<String>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FsResolver;

impl PathResolver for FsResolver {
    fn canonicalize(&self, path: &str) -> Option<String> {
        if path.len() > MAX_PATH_BYTES || !path.starts_with('/') || path.contains('\0') {
            return None;
        }
        let path = Path::new(path);
        match fs::canonicalize(path) {
            Ok(real) => real.to_str().map(str::to_owned),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(path).is_ok() {
                    return None;
                }
                let parent = fs::canonicalize(path.parent()?).ok()?;
                let name = path.file_name()?;
                parent.join(name).to_str().map(str::to_owned)
            }
            Err(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FixedResolver {
    entries: BTreeMap<String, String>,
}

impl FixedResolver {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn mapping(mut self, path: &str, canonical: &str) -> Self {
        self.entries.insert(path.to_owned(), canonical.to_owned());
        self
    }
}

impl PathResolver for FixedResolver {
    fn canonicalize(&self, path: &str) -> Option<String> {
        self.entries.get(path).cloned()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::{FixedResolver, FsResolver, PathResolver};

    fn resolver_for(dir: &tempfile::TempDir) -> (String, FsResolver) {
        let real = fs::canonicalize(dir.path()).unwrap();
        (real.to_str().unwrap().to_owned(), FsResolver)
    }

    #[test]
    fn an_existing_path_resolves_to_its_real_location() {
        let dir = tempfile::tempdir().unwrap();
        let (real, resolver) = resolver_for(&dir);
        fs::create_dir(dir.path().join("data")).unwrap();
        fs::write(dir.path().join("data/file"), b"x").unwrap();
        assert_eq!(
            resolver.canonicalize(&format!("{real}/data/file")),
            Some(format!("{real}/data/file"))
        );
    }

    #[test]
    fn dot_dot_and_symlinks_are_resolved_before_matching() {
        let dir = tempfile::tempdir().unwrap();
        let (real, resolver) = resolver_for(&dir);
        fs::create_dir_all(dir.path().join("allowed")).unwrap();
        fs::create_dir_all(dir.path().join("secret")).unwrap();
        symlink(dir.path().join("secret"), dir.path().join("allowed/link")).unwrap();
        assert_eq!(
            resolver.canonicalize(&format!("{real}/allowed/../secret")),
            Some(format!("{real}/secret"))
        );
        assert_eq!(
            resolver.canonicalize(&format!("{real}/allowed/link")),
            Some(format!("{real}/secret"))
        );
    }

    #[test]
    fn a_new_file_in_an_existing_directory_resolves_through_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let (real, resolver) = resolver_for(&dir);
        assert_eq!(
            resolver.canonicalize(&format!("{real}/new-file")),
            Some(format!("{real}/new-file"))
        );
    }

    #[test]
    fn a_dangling_symlink_is_not_treated_as_a_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let (real, resolver) = resolver_for(&dir);
        symlink("/nonexistent/target", dir.path().join("dangling")).unwrap();
        assert_eq!(resolver.canonicalize(&format!("{real}/dangling")), None);
    }

    #[test]
    fn deeper_missing_directories_and_odd_input_do_not_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let (real, resolver) = resolver_for(&dir);
        assert_eq!(resolver.canonicalize(&format!("{real}/a/b/c")), None);
        assert_eq!(resolver.canonicalize("relative/path"), None);
        assert_eq!(resolver.canonicalize(""), None);
        assert_eq!(resolver.canonicalize("/tmp/a\0b"), None);
        assert_eq!(resolver.canonicalize(&format!("/{}", "a".repeat(5_000))), None);
        assert_eq!(resolver.canonicalize(&format!("{real}/missing/..")), None);
    }

    #[test]
    fn the_fixed_resolver_answers_only_for_what_it_was_given() {
        let resolver = FixedResolver::new().mapping("/a", "/real/a");
        assert_eq!(resolver.canonicalize("/a"), Some("/real/a".to_owned()));
        assert_eq!(resolver.canonicalize("/b"), None);
    }
}
