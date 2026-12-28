use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sysora_graph::{Completeness, Unavailable};
use thiserror::Error;

use crate::parse::read_number;
use crate::scan::classify;

pub const MAX_DEPTH: usize = 8;
pub const MAX_WALKED: usize = 65_536;
pub const MAX_TOP: usize = 64;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiscoverySettings {
    pub enabled: bool,
    pub max_depth: usize,
    pub max_walked: usize,
    pub top: usize,
    pub every: u32,
}

impl Default for DiscoverySettings {
    fn default() -> Self {
        Self { enabled: false, max_depth: 4, max_walked: 2_048, top: 8, every: 6 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("collectors.cgroup.discovery.{field} must be between {min} and {max}, it is {value}")]
pub struct DiscoveryProblem {
    pub field: &'static str,
    pub min: usize,
    pub max: usize,
    pub value: usize,
}

impl DiscoverySettings {
    pub fn validate(&self) -> Result<(), DiscoveryProblem> {
        let checks = [
            ("max_depth", self.max_depth, 1, MAX_DEPTH),
            ("max_walked", self.max_walked, 16, MAX_WALKED),
            ("top", self.top, 0, MAX_TOP),
            ("every", usize::try_from(self.every).unwrap_or(usize::MAX), 1, 360),
        ];
        for (field, value, min, max) in checks {
            if !(min..=max).contains(&value) {
                return Err(DiscoveryProblem { field, min, max, value });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) path: String,
    pub(crate) id: u64,
    pub(crate) memory: Option<u64>,
}

#[derive(Debug)]
pub(crate) struct Walk {
    pub(crate) found: Vec<Found>,
    pub(crate) completeness: Completeness,
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") }
}

fn children(directory: &Path) -> Result<(Vec<String>, bool), Unavailable> {
    let entries = fs::read_dir(directory).map_err(|error| classify(&error))?;
    let mut names = Vec::new();
    let mut invalid = false;
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        match entry.file_name().to_str() {
            Some(name) if !name.contains('/') => names.push(name.to_owned()),
            _ => invalid = true,
        }
    }
    names.sort();
    Ok((names, invalid))
}

pub(crate) fn walk(root: &Path, settings: &DiscoverySettings) -> Walk {
    let mut found = Vec::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::from([(String::new(), 0)]);
    let mut capped = false;
    let mut failed = 0_usize;
    let mut root_error = Unavailable::Failed;
    while let Some((relative, depth)) = queue.pop_front() {
        if found.len() >= settings.max_walked {
            capped = true;
            break;
        }
        let directory = if relative.is_empty() { root.to_path_buf() } else { root.join(&relative) };
        let metadata = match fs::metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) => {
                failed += 1;
                if relative.is_empty() {
                    root_error = classify(&error);
                }
                continue;
            }
        };
        let path = if relative.is_empty() { "/".to_owned() } else { format!("/{relative}") };
        let memory = read_number(&directory.join("memory.current")).ok().flatten();
        found.push(Found { path, id: metadata.ino(), memory });
        let (names, invalid) = match children(&directory) {
            Ok(listed) => listed,
            Err(why) => {
                failed += 1;
                if relative.is_empty() {
                    root_error = why;
                }
                continue;
            }
        };
        failed += usize::from(invalid);
        if depth >= settings.max_depth {
            capped |= !names.is_empty();
            continue;
        }
        queue.extend(names.iter().map(|name| (join(&relative, name), depth + 1)));
    }
    let examined = u32::try_from(found.len()).unwrap_or(u32::MAX);
    let completeness = if found.is_empty() {
        Completeness::Unavailable { reason: root_error }
    } else if capped {
        Completeness::Capped { examined }
    } else if failed > 0 {
        let total = u32::try_from(found.len() + failed).unwrap_or(u32::MAX);
        Completeness::Partial { examined, total }
    } else {
        Completeness::Complete
    };
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Walk { found, completeness }
}

pub(crate) fn shortfall(
    completeness: Completeness,
    settings: &DiscoverySettings,
) -> Option<String> {
    match completeness {
        Completeness::Complete => None,
        Completeness::Partial { examined, total } => Some(format!(
            "cgroup discovery read {examined} of {total} directories, the others could not be read"
        )),
        Completeness::Capped { examined } => Some(format!(
            "cgroup discovery stopped after {examined} directories (max_depth is {}, max_walked is {})",
            settings.max_depth, settings.max_walked
        )),
        Completeness::Unavailable { reason } => {
            let cause = match reason {
                Unavailable::Denied => "permission denied",
                Unavailable::Absent => "not found",
                Unavailable::Failed => "the read failed",
            };
            Some(format!("cgroup discovery could not read the cgroup root: {cause}"))
        }
    }
}

pub(crate) fn busiest(found: &[Found], top: usize) -> Vec<&Found> {
    let mut ranked: Vec<&Found> =
        found.iter().filter(|entry| entry.path != "/" && entry.memory.is_some()).collect();
    ranked.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.path.cmp(&b.path)));
    ranked.truncate(top);
    ranked
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use sysora_graph::{Completeness, Unavailable};

    use super::{DiscoverySettings, busiest, walk};

    fn tree(paths: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for path in paths {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        dir
    }

    fn settings(max_depth: usize, max_walked: usize) -> DiscoverySettings {
        DiscoverySettings { enabled: true, max_depth, max_walked, top: 8, every: 1 }
    }

    #[test]
    fn the_defaults_are_off_and_valid() {
        let defaults = DiscoverySettings::default();
        assert!(!defaults.enabled);
        assert_eq!(defaults.validate(), Ok(()));
    }

    #[test]
    fn every_limit_is_checked() {
        for (field, change) in [
            ("max_depth", DiscoverySettings { max_depth: 0, ..DiscoverySettings::default() }),
            ("max_depth", DiscoverySettings { max_depth: 9, ..DiscoverySettings::default() }),
            ("max_walked", DiscoverySettings { max_walked: 1, ..DiscoverySettings::default() }),
            ("top", DiscoverySettings { top: 65, ..DiscoverySettings::default() }),
            ("every", DiscoverySettings { every: 0, ..DiscoverySettings::default() }),
        ] {
            assert_eq!(change.validate().unwrap_err().field, field);
        }
    }

    #[test]
    fn unknown_keys_are_rejected_and_the_settings_round_trip() {
        assert!(toml::from_str::<DiscoverySettings>("enable = true").is_err());
        let parsed: DiscoverySettings = toml::from_str("enabled = true\ntop = 3").unwrap();
        assert_eq!(
            toml::from_str::<DiscoverySettings>(&toml::to_string(&parsed).unwrap()).unwrap(),
            parsed
        );
    }

    #[test]
    fn a_walk_lists_every_directory_with_its_inode_and_marks_the_root() {
        let dir = tree(&["system.slice/a.service", "system.slice/b.service", "user.slice"]);
        let walked = walk(dir.path(), &settings(4, 100));
        let paths: Vec<&str> = walked.found.iter().map(|found| found.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/",
                "/system.slice",
                "/system.slice/a.service",
                "/system.slice/b.service",
                "/user.slice"
            ]
        );
        assert_eq!(walked.completeness, Completeness::Complete);
        let ids: std::collections::BTreeSet<u64> =
            walked.found.iter().map(|found| found.id).collect();
        assert_eq!(ids.len(), 5);
    }

    #[test]
    fn the_depth_limit_marks_the_walk_capped_only_when_something_lies_below() {
        let dir = tree(&["a/b/c"]);
        let shallow = walk(dir.path(), &settings(2, 100));
        assert_eq!(shallow.found.len(), 3);
        assert_eq!(shallow.completeness, Completeness::Capped { examined: 3 });
        let deep = walk(dir.path(), &settings(3, 100));
        assert_eq!(deep.found.len(), 4);
        assert_eq!(deep.completeness, Completeness::Complete);
    }

    #[test]
    fn the_directory_cap_stops_the_walk_and_says_so() {
        let names: Vec<String> = (0..40).map(|index| format!("g{index:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let dir = tree(&refs);
        let walked = walk(dir.path(), &settings(4, 16));
        assert_eq!(walked.found.len(), 16);
        assert_eq!(walked.completeness, Completeness::Capped { examined: 16 });
        let exact = walk(dir.path(), &settings(4, 41));
        assert_eq!(exact.found.len(), 41);
        assert_eq!(exact.completeness, Completeness::Complete);
    }

    #[test]
    fn an_unreadable_directory_makes_the_walk_partial_and_a_missing_root_unavailable() {
        let dir = tree(&["open", "locked/inner"]);
        let locked = dir.path().join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read_dir(&locked).is_err() {
            let walked = walk(dir.path(), &settings(4, 100));
            assert!(matches!(walked.completeness, Completeness::Partial { examined: 3, total: 4 }));
            assert_eq!(walked.found.len(), 3);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        let missing = walk(&dir.path().join("none"), &settings(4, 100));
        assert_eq!(missing.completeness, Completeness::Unavailable { reason: Unavailable::Absent });
        assert_eq!(missing.found.len(), 0);
    }

    #[test]
    fn the_busiest_directories_are_those_with_the_most_memory() {
        let dir = tree(&["a", "b", "c", "d"]);
        for (name, bytes) in [("a", "100"), ("b", "900"), ("c", "500")] {
            fs::write(dir.path().join(name).join("memory.current"), format!("{bytes}\n")).unwrap();
        }
        let walked = walk(dir.path(), &settings(4, 100));
        let top: Vec<&str> =
            busiest(&walked.found, 2).iter().map(|found| found.path.as_str()).collect();
        assert_eq!(top, ["/b", "/c"]);
        assert_eq!(busiest(&walked.found, 10).len(), 3);
        assert_eq!(busiest(&walked.found, 0).len(), 0);
    }
}
