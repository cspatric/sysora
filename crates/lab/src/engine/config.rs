use std::fmt::Write;

use crate::util::sha256_hex;

pub const RECORDER_PLACEHOLDER: &str = "{RUN}/trace.jsonl";
const FILESYSTEMS: [&str; 18] = [
    "ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "nfs",
    "nfs4", "cifs", "fuseblk", "virtiofs", "overlay", "tmpfs",
];
const EXCLUDED_MOUNTS: [&str; 12] = [
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/snap",
    "/run/containerd",
    "/run/docker",
    "/var/lib/docker",
    "/var/lib/containerd",
    "/var/lib/kubelet/pods",
    "/var/lib/kubelet/plugins",
    "/tmp/containerd-mount*",
];

fn list(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|item| format!("\"{item}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

pub fn render(recorder: &str, interval_seconds: u32, cgroup_pattern: &str) -> String {
    let mut text = String::new();
    let _ = write!(
        text,
        "[agent]\ninterval = \"{interval_seconds}s\"\n\n[models]\nenabled = false\n\n\
         [status]\nenabled = false\n\n[recorder]\nenabled = true\npath = \"{recorder}\"\n\
         max_bytes = 67108864\nkeep = 1\n\n[logging]\nlevel = \"info\"\n\n\
         [collectors.cgroup]\npaths = [\"{cgroup_pattern}\"]\n\n\
         [collectors.filesystem]\ninclude_fstypes = {}\nexclude_mount_prefixes = {}\n\n\
         [collectors.network]\nexclude_names = []\n",
        list(&FILESYSTEMS),
        list(&EXCLUDED_MOUNTS),
    );
    text
}

pub fn digest(interval_seconds: u32, cgroup_pattern: &str) -> String {
    sha256_hex(render(RECORDER_PLACEHOLDER, interval_seconds, cgroup_pattern).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{RECORDER_PLACEHOLDER, digest, render};

    #[test]
    fn the_digest_ignores_the_run_specific_path() {
        let first = render("/a/trace.jsonl", 1, "p/*");
        let second = render("/b/trace.jsonl", 1, "p/*");
        assert_ne!(first, second);
        assert_eq!(digest(1, "p/*"), digest(1, "p/*"));
        assert_ne!(digest(1, "p/*"), digest(2, "p/*"));
        assert!(render(RECORDER_PLACEHOLDER, 1, "p/*").contains("{RUN}"));
    }

    #[test]
    fn the_rendered_configuration_names_tmpfs_and_the_loopback_interface() {
        let text = render("/t", 1, "p/*");
        assert!(text.contains("\"tmpfs\""));
        assert!(text.contains("exclude_names = []"));
        assert!(text.contains("enabled = false"));
    }
}
