use std::fs;
use std::io;
use std::path::Path;

pub(crate) const MAX_DIRECTORY_ENTRIES: usize = 4096;

#[derive(Debug)]
pub(crate) struct Unreadable {
    pub(crate) directory: String,
    pub(crate) kind: io::ErrorKind,
}

#[derive(Debug, Default)]
pub(crate) struct Expansion {
    pub(crate) matches: Vec<String>,
    pub(crate) capped: bool,
    pub(crate) unreadable: Vec<Unreadable>,
}

pub(crate) fn has_wildcard(pattern: &str) -> bool {
    pattern.contains('*')
}

pub(crate) fn matches(pattern: &str, name: &str) -> bool {
    let pattern = pattern.as_bytes();
    let name = name.as_bytes();
    let mut at_pattern = 0;
    let mut at_name = 0;
    let mut resume: Option<(usize, usize)> = None;
    while let Some(&byte) = name.get(at_name) {
        match pattern.get(at_pattern) {
            Some(b'*') => {
                resume = Some((at_pattern, at_name));
                at_pattern += 1;
            }
            Some(&literal) if literal == byte => {
                at_pattern += 1;
                at_name += 1;
            }
            _ => {
                let Some((star, from)) = resume else { return false };
                at_pattern = star + 1;
                at_name = from + 1;
                resume = Some((star, from + 1));
            }
        }
    }
    pattern.get(at_pattern..).is_some_and(|rest| rest.iter().all(|&byte| byte == b'*'))
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() { name.to_owned() } else { format!("{base}/{name}") }
}

fn is_absent(kind: io::ErrorKind) -> bool {
    matches!(kind, io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

fn list_matching(
    root: &Path,
    base: &str,
    pattern: &str,
    cap: usize,
    expansion: &mut Expansion,
) -> Vec<String> {
    let entries = match fs::read_dir(root.join(base)) {
        Ok(entries) => entries,
        Err(error) => {
            if !is_absent(error.kind()) {
                expansion
                    .unreadable
                    .push(Unreadable { directory: base.to_owned(), kind: error.kind() });
            }
            return Vec::new();
        }
    };
    let mut names = Vec::new();
    for (scanned, entry) in entries.enumerate() {
        if scanned == cap {
            expansion.capped = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && let Ok(name) = entry.file_name().into_string()
            && matches(pattern, &name)
        {
            names.push(name);
        }
    }
    names.sort_unstable();
    names.into_iter().map(|name| join(base, &name)).collect()
}

fn expand_capped(root: &Path, pattern: &str, cap: usize) -> Expansion {
    let mut expansion = Expansion::default();
    let mut frontier = vec![String::new()];
    for component in pattern.split('/').filter(|part| !part.is_empty() && *part != ".") {
        let mut next = Vec::new();
        for base in &frontier {
            if has_wildcard(component) {
                next.extend(list_matching(root, base, component, cap, &mut expansion));
            } else {
                let path = join(base, component);
                if root.join(&path).is_dir() {
                    next.push(path);
                }
            }
        }
        if next.len() > cap {
            next.truncate(cap);
            expansion.capped = true;
        }
        frontier = next;
    }
    expansion.matches = frontier;
    expansion
}

pub(crate) fn expand(root: &Path, pattern: &str) -> Expansion {
    expand_capped(root, pattern, MAX_DIRECTORY_ENTRIES)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::{Expansion, expand, expand_capped, has_wildcard, matches};

    fn tree(directories: &[&str], files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for directory in directories {
            fs::create_dir_all(dir.path().join(directory)).unwrap();
        }
        for file in files {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        dir
    }

    fn matched(root: &Path, pattern: &str) -> Vec<String> {
        expand(root, pattern).matches
    }

    #[test]
    fn a_star_matches_any_run_within_one_component() {
        let table = [
            ("*", "anything", true),
            ("*", "", true),
            ("docker-*.scope", "docker-abc.scope", true),
            ("docker-*.scope", "docker-.scope", true),
            ("docker-*.scope", "docker-abc.service", false),
            ("docker-*.scope", "xdocker-abc.scope", false),
            ("docker-*.scope", "docker-abc.scopes", false),
            ("docker-*.scope", "docker.scope", false),
            ("*.scope", "a.scope", true),
            ("*.scope", ".scope", true),
            ("*.scope", "scope", false),
            ("pod*", "pod1234", true),
            ("pod*", "pod", true),
            ("pod*", "po", false),
            ("a*b*c", "abc", true),
            ("a*b*c", "aXXbYYc", true),
            ("a*b*c", "acb", false),
            ("a*b*c", "abcc", true),
            ("a**b", "ab", true),
            ("a**b", "axxb", true),
            ("*a", "ba", true),
            ("*a", "ab", false),
            ("abc", "abc", true),
            ("abc", "abcd", false),
            ("abc", "ab", false),
            ("", "", true),
            ("", "a", false),
            ("é*", "éa", true),
            ("*é", "caé", true),
            ("*é", "cae", false),
        ];
        for (pattern, name, expected) in table {
            assert_eq!(matches(pattern, name), expected, "{pattern:?} against {name:?}");
        }
    }

    #[test]
    fn question_marks_and_classes_have_no_special_meaning() {
        assert!(matches("a?c", "a?c"));
        assert!(!matches("a?c", "abc"));
        assert!(matches("[ab]", "[ab]"));
        assert!(!matches("[ab]", "a"));
        assert!(matches("a[*]b", "a[xyz]b"));
    }

    #[test]
    fn many_stars_do_not_make_matching_explode() {
        let name = "a".repeat(200);
        let pattern = format!("{}b", "a*".repeat(30));
        assert!(!matches(&pattern, &name));
        let pattern = format!("{}a", "*a".repeat(30));
        assert!(matches(&pattern, &name));
    }

    #[test]
    fn a_wildcard_is_recognized_anywhere_in_a_path() {
        assert!(has_wildcard("system.slice/docker-*.scope"));
        assert!(has_wildcard("*/pod1"));
        assert!(!has_wildcard("system.slice/docker.service"));
        assert!(!has_wildcard("a?b"));
    }

    #[test]
    fn expansion_returns_matching_directories_in_name_order() {
        let dir = tree(
            &[
                "system.slice/docker-b.scope",
                "system.slice/docker-a.scope",
                "system.slice/docker-c.service",
                "system.slice/other.scope",
                "system.slice/docker-d.scope",
            ],
            &["system.slice/docker-file.scope"],
        );
        assert_eq!(
            matched(dir.path(), "system.slice/docker-*.scope"),
            [
                "system.slice/docker-a.scope",
                "system.slice/docker-b.scope",
                "system.slice/docker-d.scope",
            ]
        );
    }

    #[test]
    fn expansion_spans_several_components_and_keeps_the_order() {
        let dir = tree(
            &[
                "kubepods.slice/burstable.slice/pod-2.slice",
                "kubepods.slice/burstable.slice/pod-1.slice",
                "kubepods.slice/besteffort.slice/pod-9.slice",
                "kubepods.slice/besteffort.slice/other",
                "kubepods.slice/guaranteed.slice",
            ],
            &[],
        );
        assert_eq!(
            matched(dir.path(), "kubepods.slice/*/pod-*"),
            [
                "kubepods.slice/besteffort.slice/pod-9.slice",
                "kubepods.slice/burstable.slice/pod-1.slice",
                "kubepods.slice/burstable.slice/pod-2.slice",
            ]
        );
        assert_eq!(
            matched(dir.path(), "*/*/pod-1*"),
            ["kubepods.slice/burstable.slice/pod-1.slice"]
        );
    }

    #[test]
    fn literal_components_after_a_star_must_exist() {
        let dir = tree(&["a/one/leaf", "a/two"], &[]);
        assert_eq!(matched(dir.path(), "a/*/leaf"), ["a/one/leaf"]);
    }

    #[test]
    fn a_pattern_that_matches_nothing_gives_an_empty_list() {
        let dir = tree(&["system.slice/other.scope"], &[]);
        assert_eq!(matched(dir.path(), "system.slice/docker-*.scope"), Vec::<String>::new());
        assert_eq!(matched(dir.path(), "missing/docker-*.scope"), Vec::<String>::new());
        assert_eq!(matched(dir.path(), "system.slice/other.scope/*"), Vec::<String>::new());
    }

    #[test]
    fn expansion_ignores_dots_empty_components_and_a_leading_slash() {
        let dir = tree(&["system.slice/docker-a.scope"], &[]);
        for pattern in [
            "/system.slice/docker-*.scope",
            "system.slice//docker-*.scope",
            "./system.slice/./docker-*.scope",
        ] {
            assert_eq!(matched(dir.path(), pattern), ["system.slice/docker-a.scope"], "{pattern}");
        }
    }

    #[test]
    fn expansion_does_not_follow_symbolic_links() {
        let dir = tree(&["real/docker-a.scope", "system.slice"], &[]);
        std::os::unix::fs::symlink(
            dir.path().join("real/docker-a.scope"),
            dir.path().join("system.slice/docker-link.scope"),
        )
        .unwrap();
        assert_eq!(matched(dir.path(), "system.slice/docker-*.scope"), Vec::<String>::new());
    }

    #[test]
    fn a_directory_is_scanned_for_a_bounded_number_of_entries() {
        let names: Vec<String> = (0..10).map(|index| format!("slice/d{index}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 4).matches.len(), 4);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 10).matches.len(), 10);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 100).matches.len(), 10);
    }

    #[test]
    fn the_matches_kept_between_components_are_bounded_too() {
        let names: Vec<String> =
            (0..6).flat_map(|a| (0..6).map(move |b| format!("p{a}/c{b}"))).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert_eq!(expand_capped(dir.path(), "p*/c*", 5).matches.len(), 5);
        assert_eq!(expand_capped(dir.path(), "p*/c*", 100).matches.len(), 36);
    }

    fn capped_of(expansion: &Expansion) -> bool {
        expansion.capped
    }

    #[test]
    fn a_scan_that_stops_at_the_cap_is_flagged_and_one_that_ends_exactly_there_is_not() {
        let names: Vec<String> = (0..10).map(|index| format!("slice/d{index}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert!(capped_of(&expand_capped(dir.path(), "slice/d*", 9)));
        assert!(!capped_of(&expand_capped(dir.path(), "slice/d*", 10)));
        assert!(!capped_of(&expand_capped(dir.path(), "slice/d*", 11)));
    }

    #[test]
    fn matches_cut_between_components_are_flagged() {
        let names: Vec<String> =
            (0..4).flat_map(|a| (0..4).map(move |b| format!("p{a}/c{b}"))).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert!(capped_of(&expand_capped(dir.path(), "p*/c*", 5)));
        assert!(!capped_of(&expand_capped(dir.path(), "p*/c*", 16)));
    }

    #[test]
    fn an_unreadable_directory_is_recorded_and_a_missing_one_is_not() {
        let dir = tree(&["locked/docker-a.scope", "open/docker-b.scope"], &[]);
        let locked = dir.path().join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&locked).is_ok();
        let expansion = expand(dir.path(), "locked/docker-*");
        let missing = expand(dir.path(), "absent/docker-*");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(missing.unreadable.is_empty());
        assert_eq!(missing.matches, Vec::<String>::new());
        if readable {
            return;
        }
        assert_eq!(expansion.matches, Vec::<String>::new());
        assert_eq!(expansion.unreadable.len(), 1);
        assert_eq!(expansion.unreadable[0].directory, "locked");
        assert_eq!(expansion.unreadable[0].kind, std::io::ErrorKind::PermissionDenied);
    }
}
