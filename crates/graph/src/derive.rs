use crate::{ContainerId, UnitName};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Derived {
    pub unit: Option<UnitName>,
    pub container: Option<ContainerId>,
}

pub fn derive(path: &str) -> Derived {
    let mut derived = Derived::default();
    for component in path.split('/').filter(|component| !component.is_empty()) {
        if let Some(unit) = UnitName::parse(component) {
            derived.unit = Some(unit);
        }
        if let Some(container) = container_in(component) {
            derived.container = Some(container);
        }
    }
    derived
}

fn container_in(component: &str) -> Option<ContainerId> {
    if let Some(id) = ContainerId::parse(component) {
        return Some(id);
    }
    let stem = UnitName::SUFFIXES
        .iter()
        .find_map(|suffix| component.strip_suffix(suffix))
        .unwrap_or(component);
    let tail = stem.rsplit('-').next().unwrap_or(stem);
    ContainerId::parse(tail)
}

pub fn parent_path(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/"),
        Some(position) => trimmed.get(..position),
        None => None,
    }
}

pub fn depth(path: &str) -> usize {
    path.split('/').filter(|component| !component.is_empty()).count()
}

#[cfg(test)]
mod tests {
    use super::{depth, derive, parent_path};

    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_service_cgroup_yields_its_unit_and_no_container() {
        let derived = derive("/system.slice/ssh.service");
        assert_eq!(derived.unit.unwrap().as_str(), "ssh.service");
        assert!(derived.container.is_none());
    }

    #[test]
    fn the_deepest_unit_component_wins() {
        let derived = derive("/user.slice/user-1000.slice/session-3.scope");
        assert_eq!(derived.unit.unwrap().as_str(), "session-3.scope");
        let derived = derive("/system.slice/a.service/b.service/leaf");
        assert_eq!(derived.unit.unwrap().as_str(), "b.service");
    }

    #[test]
    fn a_scope_named_after_a_container_id_is_a_unit_and_a_container() {
        let derived = derive(&format!("/system.slice/runtime-{ID}.scope"));
        assert_eq!(derived.container.unwrap().as_str(), ID);
        assert!(derived.unit.is_some());
        let derived = derive(&format!("/machine.slice/two-part-prefix-{ID}.scope"));
        assert_eq!(derived.container.unwrap().as_str(), ID);
    }

    #[test]
    fn a_bare_identifier_component_is_a_container_without_a_unit() {
        let derived = derive(&format!("/anything/{ID}"));
        assert_eq!(derived.container.unwrap().as_str(), ID);
        assert!(derived.unit.is_none());
    }

    #[test]
    fn near_misses_are_not_containers() {
        assert!(derive(&format!("/x/{}", &ID[..63])).container.is_none());
        assert!(derive(&format!("/x/{ID}0")).container.is_none());
        assert!(derive(&format!("/x/{}", ID.to_uppercase())).container.is_none());
        assert!(derive(&format!("/x/prefix-{}.scope", &ID[..60])).container.is_none());
        assert!(derive("/").container.is_none());
    }

    #[test]
    fn nothing_is_derived_from_the_root_or_an_empty_path() {
        assert_eq!(derive("/"), super::Derived::default());
        assert_eq!(derive(""), super::Derived::default());
    }

    #[test]
    fn parent_paths_walk_up_to_the_root() {
        assert_eq!(parent_path("/a/b/c"), Some("/a/b"));
        assert_eq!(parent_path("/a"), Some("/"));
        assert_eq!(parent_path("/"), None);
        assert_eq!(parent_path(""), None);
        assert_eq!(parent_path("/a/b/"), Some("/a"));
    }

    #[test]
    fn depth_counts_components() {
        assert_eq!(depth("/"), 0);
        assert_eq!(depth("/a"), 1);
        assert_eq!(depth("/a//b/"), 2);
    }

    #[test]
    fn arbitrary_text_never_panics_and_stays_bounded() {
        let mut state = 0x1234_5678_u64;
        let alphabet: Vec<char> = "/-.@:_ab09fFxyz\\ é\u{0}".chars().collect();
        for _ in 0..2_000 {
            let mut text = String::new();
            for _ in 0..(state % 90) {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let index = usize::try_from(state >> 33).unwrap() % alphabet.len();
                text.push(alphabet[index]);
            }
            let derived = derive(&text);
            if let Some(unit) = derived.unit {
                assert!(unit.as_str().len() <= 128);
            }
            let _ = parent_path(&text);
            let _ = depth(&text);
        }
    }
}
