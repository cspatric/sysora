use sysora_graph::{DeviceNumber, MountKey, MountRecord};

use crate::parse::decode_octal_escapes;

#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub(crate) mounts: Vec<MountRecord>,
    pub(crate) truncated: bool,
    pub(crate) malformed: usize,
}

fn parse_line(line: &str, namespace: u64) -> Option<MountRecord> {
    let fields: Vec<&str> = line.split_ascii_whitespace().collect();
    let id: u32 = fields.first()?.parse().ok()?;
    let device = DeviceNumber::parse(fields.get(2)?)?;
    let mount_point = decode_octal_escapes(fields.get(4)?);
    let separator = fields.iter().skip(6).position(|field| *field == "-")? + 6;
    let file_system = (*fields.get(separator + 1)?).to_owned();
    let source = decode_octal_escapes(fields.get(separator + 2)?);
    Some(MountRecord { key: MountKey { namespace, id }, device, mount_point, file_system, source })
}

pub(crate) fn parse_mountinfo(text: &str, namespace: u64, max: usize) -> Parsed {
    let mut parsed = Parsed::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match parse_line(line, namespace) {
            Some(record) => {
                if parsed.mounts.len() >= max {
                    parsed.truncated = true;
                    break;
                }
                parsed.mounts.push(record);
            }
            None => parsed.malformed += 1,
        }
    }
    parsed
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MountIndex {
    entries: Vec<(String, MountKey)>,
}

impl MountIndex {
    pub(crate) fn new(mounts: &[MountRecord]) -> Self {
        let mut entries: Vec<(String, MountKey)> =
            mounts.iter().map(|mount| (mount.mount_point.clone(), mount.key)).collect();
        entries.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| b.1.id.cmp(&a.1.id)));
        Self { entries }
    }

    pub(crate) fn holding(&self, path: &str) -> Option<MountKey> {
        let path = path.strip_suffix(" (deleted)").unwrap_or(path);
        self.entries.iter().find(|(point, _)| contains(point, path)).map(|(_, key)| *key)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

fn contains(mount_point: &str, path: &str) -> bool {
    if mount_point == "/" {
        return path.starts_with('/');
    }
    path.strip_prefix(mount_point).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use sysora_fixtures::MountSpec;

    use super::{MountIndex, contains, parse_mountinfo};

    fn text(specs: &[MountSpec]) -> String {
        specs.iter().map(MountSpec::line).collect()
    }

    #[test]
    fn a_mountinfo_line_yields_the_identity_device_and_source() {
        let specs = [
            MountSpec::new(25, 8, 1, "/", "ext4", "/dev/sda1"),
            MountSpec::new(40, 0, 45, "/var/lib/data dir", "tmpfs", "tmpfs"),
        ];
        let parsed = parse_mountinfo(&text(&specs), 99, 100);
        assert_eq!(parsed.mounts.len(), 2);
        assert_eq!(parsed.mounts[0].key.namespace, 99);
        assert_eq!(parsed.mounts[0].key.id, 25);
        assert_eq!(parsed.mounts[0].device.to_string(), "8:1");
        assert_eq!(parsed.mounts[0].file_system, "ext4");
        assert_eq!(parsed.mounts[0].source, "/dev/sda1");
        assert_eq!(parsed.mounts[1].mount_point, "/var/lib/data dir");
    }

    #[test]
    fn escaped_spaces_and_missing_separators_are_handled() {
        let line = "30 1 0:27 / /mnt/with\\040space rw - tmpfs tmpfs rw\n";
        let parsed = parse_mountinfo(line, 1, 10);
        assert_eq!(parsed.mounts[0].mount_point, "/mnt/with space");
        let broken = "30 1 0:27 / /mnt rw tmpfs tmpfs rw\n31 1 x /\nshort\n";
        let parsed = parse_mountinfo(broken, 1, 10);
        assert_eq!(parsed.mounts.len(), 0);
        assert_eq!(parsed.malformed, 3);
    }

    #[test]
    fn optional_fields_before_the_separator_do_not_move_the_file_system() {
        let line = "36 35 98:0 /mnt1 /mnt2 rw,noatime master:1 shared:2 - ext3 /dev/root rw\n";
        let parsed = parse_mountinfo(line, 1, 10);
        assert_eq!(parsed.mounts[0].file_system, "ext3");
        assert_eq!(parsed.mounts[0].source, "/dev/root");
    }

    #[test]
    fn the_mount_cap_truncates_and_says_so() {
        let specs: Vec<MountSpec> = (1..=10)
            .map(|id| MountSpec::new(id, 8, id, &format!("/m{id}"), "ext4", "/dev/x"))
            .collect();
        let parsed = parse_mountinfo(&text(&specs), 1, 4);
        assert_eq!(parsed.mounts.len(), 4);
        assert!(parsed.truncated);
    }

    #[test]
    fn the_longest_mount_point_that_contains_the_path_wins() {
        let specs = [
            MountSpec::new(1, 8, 1, "/", "ext4", "/dev/a"),
            MountSpec::new(2, 8, 2, "/var", "ext4", "/dev/b"),
            MountSpec::new(3, 8, 3, "/var/log", "xfs", "/dev/c"),
        ];
        let index = MountIndex::new(&parse_mountinfo(&text(&specs), 5, 10).mounts);
        assert_eq!(index.len(), 3);
        assert_eq!(index.holding("/var/log/app.log").unwrap().id, 3);
        assert_eq!(index.holding("/var/log").unwrap().id, 3);
        assert_eq!(index.holding("/var/lib/x").unwrap().id, 2);
        assert_eq!(index.holding("/var/logger/x").unwrap().id, 2);
        assert_eq!(index.holding("/etc/passwd").unwrap().id, 1);
        assert_eq!(index.holding("/var/log/gone (deleted)").unwrap().id, 3);
        assert_eq!(index.holding("relative"), None);
        assert_eq!(MountIndex::default().holding("/x"), None);
    }

    #[test]
    fn containment_respects_component_boundaries() {
        assert!(contains("/", "/a"));
        assert!(contains("/a", "/a"));
        assert!(contains("/a", "/a/b"));
        assert!(!contains("/a", "/ab"));
        assert!(!contains("/a/b", "/a"));
        assert!(!contains("/", "relative"));
    }
}
