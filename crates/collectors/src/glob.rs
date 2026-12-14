use std::fs;
use std::path::Path;

pub(crate) const MAX_DIRECTORY_ENTRIES: usize = 4096;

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

fn list_matching(root: &Path, base: &str, pattern: &str, cap: usize) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join(base)) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .take(cap)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| matches(pattern, name))
        .collect();
    names.sort_unstable();
    names.into_iter().map(|name| join(base, &name)).collect()
}

fn expand_capped(root: &Path, pattern: &str, cap: usize) -> Vec<String> {
    let mut frontier = vec![String::new()];
    for component in pattern.split('/').filter(|part| !part.is_empty() && *part != ".") {
        let mut next = Vec::new();
        for base in &frontier {
            if has_wildcard(component) {
                next.extend(list_matching(root, base, component, cap));
            } else {
                let path = join(base, component);
                if root.join(&path).is_dir() {
                    next.push(path);
                }
            }
        }
        next.truncate(cap);
        frontier = next;
    }
    frontier
}

pub(crate) fn expand(root: &Path, pattern: &str) -> Vec<String> {
    expand_capped(root, pattern, MAX_DIRECTORY_ENTRIES)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{expand, expand_capped, has_wildcard, matches};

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
            expand(dir.path(), "system.slice/docker-*.scope"),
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
            expand(dir.path(), "kubepods.slice/*/pod-*"),
            [
                "kubepods.slice/besteffort.slice/pod-9.slice",
                "kubepods.slice/burstable.slice/pod-1.slice",
                "kubepods.slice/burstable.slice/pod-2.slice",
            ]
        );
        assert_eq!(
            expand(dir.path(), "*/*/pod-1*"),
            ["kubepods.slice/burstable.slice/pod-1.slice"]
        );
    }

    #[test]
    fn literal_components_after_a_star_must_exist() {
        let dir = tree(&["a/one/leaf", "a/two"], &[]);
        assert_eq!(expand(dir.path(), "a/*/leaf"), ["a/one/leaf"]);
    }

    #[test]
    fn a_pattern_that_matches_nothing_gives_an_empty_list() {
        let dir = tree(&["system.slice/other.scope"], &[]);
        assert_eq!(expand(dir.path(), "system.slice/docker-*.scope"), Vec::<String>::new());
        assert_eq!(expand(dir.path(), "missing/docker-*.scope"), Vec::<String>::new());
        assert_eq!(expand(dir.path(), "system.slice/other.scope/*"), Vec::<String>::new());
    }

    #[test]
    fn expansion_ignores_dots_empty_components_and_a_leading_slash() {
        let dir = tree(&["system.slice/docker-a.scope"], &[]);
        for pattern in [
            "/system.slice/docker-*.scope",
            "system.slice//docker-*.scope",
            "./system.slice/./docker-*.scope",
        ] {
            assert_eq!(expand(dir.path(), pattern), ["system.slice/docker-a.scope"], "{pattern}");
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
        assert_eq!(expand(dir.path(), "system.slice/docker-*.scope"), Vec::<String>::new());
    }

    #[test]
    fn a_directory_is_scanned_for_a_bounded_number_of_entries() {
        let names: Vec<String> = (0..10).map(|index| format!("slice/d{index}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 4).len(), 4);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 10).len(), 10);
        assert_eq!(expand_capped(dir.path(), "slice/d*", 100).len(), 10);
    }

    #[test]
    fn the_matches_kept_between_components_are_bounded_too() {
        let names: Vec<String> =
            (0..6).flat_map(|a| (0..6).map(move |b| format!("p{a}/c{b}"))).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs, &[]);
        assert_eq!(expand_capped(dir.path(), "p*/c*", 5).len(), 5);
        assert_eq!(expand_capped(dir.path(), "p*/c*", 100).len(), 36);
    }
}
