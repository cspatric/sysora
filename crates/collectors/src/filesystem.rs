use std::collections::HashSet;
use std::path::Path;

use rustix::fs::{StatVfs, statvfs};
use serde::{Deserialize, Serialize};
use sysora_telemetry::{Labels, Sample};

use crate::buffer::SampleBuffer;
use crate::math::percent_of;
use crate::metric::{
    FS_AVAIL_BYTES, FS_INODES_USED_PERCENT, FS_READ_ONLY, FS_SIZE_BYTES, FS_USED_PERCENT,
};
use crate::parse::{decode_octal_escapes, owned, read_text};
use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesystemSettings {
    pub mounts_file: String,
    pub include_fstypes: Vec<String>,
    pub exclude_mount_prefixes: Vec<String>,
    pub max_mounts: usize,
}

impl Default for FilesystemSettings {
    fn default() -> Self {
        Self {
            mounts_file: "self/mounts".to_owned(),
            include_fstypes: owned(&[
                "ext2", "ext3", "ext4", "xfs", "btrfs", "zfs", "f2fs", "vfat", "exfat", "ntfs",
                "ntfs3", "nfs", "nfs4", "cifs", "fuseblk", "virtiofs", "overlay",
            ]),
            exclude_mount_prefixes: owned(&[
                "/proc",
                "/sys",
                "/dev",
                "/run/containerd",
                "/run/docker",
                "/var/lib/docker",
                "/var/lib/containerd",
                "/var/lib/kubelet/pods",
                "/var/lib/kubelet/plugins",
            ]),
            max_mounts: 64,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountEntry {
    device: String,
    mount_point: String,
    fstype: String,
    options: String,
}

impl MountEntry {
    fn is_read_only(&self) -> bool {
        self.options.split(',').any(|option| option == "ro")
    }
}

fn parse_mounts(text: &str) -> Vec<MountEntry> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some(MountEntry {
                device: decode_octal_escapes(fields.next()?),
                mount_point: decode_octal_escapes(fields.next()?),
                fstype: fields.next()?.to_owned(),
                options: fields.next()?.to_owned(),
            })
        })
        .collect()
}

fn is_excluded(mount_point: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| Path::new(mount_point).starts_with(prefix))
}

fn select(mounts: Vec<MountEntry>, settings: &FilesystemSettings) -> Vec<MountEntry> {
    let mut devices = HashSet::new();
    mounts
        .into_iter()
        .filter(|mount| settings.include_fstypes.contains(&mount.fstype))
        .filter(|mount| !is_excluded(&mount.mount_point, &settings.exclude_mount_prefixes))
        .filter(|mount| !mount.device.starts_with("/dev/") || devices.insert(mount.device.clone()))
        .take(settings.max_mounts)
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct FsStats {
    fragment_size: u64,
    blocks: u64,
    blocks_free: u64,
    blocks_available: u64,
    files: u64,
    files_free: u64,
}

impl From<StatVfs> for FsStats {
    fn from(stats: StatVfs) -> Self {
        Self {
            fragment_size: stats.f_frsize,
            blocks: stats.f_blocks,
            blocks_free: stats.f_bfree,
            blocks_available: stats.f_bavail,
            files: stats.f_files,
            files_free: stats.f_ffree,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Measurement {
    size: u64,
    available: u64,
    used_percent: Option<f64>,
    inodes_used_percent: Option<f64>,
}

fn measure(stats: FsStats) -> Option<Measurement> {
    if stats.blocks == 0 {
        return None;
    }
    let size = stats.blocks.saturating_mul(stats.fragment_size);
    let available = stats.blocks_available.saturating_mul(stats.fragment_size);
    let used = stats.blocks.saturating_sub(stats.blocks_free).saturating_mul(stats.fragment_size);
    Some(Measurement {
        size,
        available,
        used_percent: percent_of(used, used.saturating_add(available)),
        inodes_used_percent: percent_of(stats.files.saturating_sub(stats.files_free), stats.files),
    })
}

#[derive(Clone, Debug, Default)]
pub struct FilesystemCollector {
    settings: FilesystemSettings,
}

impl FilesystemCollector {
    pub fn new(settings: FilesystemSettings) -> Self {
        Self { settings }
    }
}

impl Collector for FilesystemCollector {
    fn name(&self) -> &'static str {
        "filesystem"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path(&self.settings.mounts_file);
        let mounts = parse_mounts(&read_text(&path)?);
        if mounts.is_empty() {
            return Err(CollectError::parse(&path, "there are no mount entries"));
        }
        let mut buffer = SampleBuffer::new(context.at);
        for mount in select(mounts, &self.settings) {
            let Ok(stats) = statvfs(context.paths.host_path(&mount.mount_point)) else { continue };
            let Some(measurement) = measure(FsStats::from(stats)) else { continue };
            let labels = Labels::from_pairs([
                ("mount", mount.mount_point.clone()),
                ("device", mount.device.clone()),
                ("fstype", mount.fstype.clone()),
            ]);
            buffer.labeled_count(&FS_SIZE_BYTES, &labels, measurement.size);
            buffer.labeled_count(&FS_AVAIL_BYTES, &labels, measurement.available);
            if let Some(percent) = measurement.used_percent {
                buffer.labeled(&FS_USED_PERCENT, &labels, percent);
            }
            if let Some(percent) = measurement.inodes_used_percent {
                buffer.labeled(&FS_INODES_USED_PERCENT, &labels, percent);
            }
            buffer.labeled_count(&FS_READ_ONLY, &labels, u64::from(mount.is_read_only()));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FilesystemCollector, FilesystemSettings, FsStats, Measurement, measure, parse_mounts,
        select,
    };
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, find, value_where};

    const MOUNTS: &str = "\
/dev/sda1 / ext4 rw,relatime 0 0
proc /proc proc rw,nosuid 0 0
tmpfs /dev/shm tmpfs rw 0 0
/dev/sda1 /var/lib/kubelet/pods/abc/volumes ext4 rw 0 0
/dev/sda1 /mnt/bind ext4 rw 0 0
/dev/sdb1 /mnt/my\\040disk xfs ro,noatime 0 0
overlay /var/lib/containerd/io.containerd.runtime/x overlay rw 0 0
overlay /var/lib/docker/overlay2/y/merged overlay rw 0 0
server:/export /mnt/nfs nfs4 rw 0 0
broken line
";

    fn settings(max_mounts: usize) -> FilesystemSettings {
        FilesystemSettings { max_mounts, ..FilesystemSettings::default() }
    }

    #[test]
    fn mount_fields_are_decoded_and_malformed_lines_skipped() {
        let mounts = parse_mounts(MOUNTS);
        assert_eq!(mounts.len(), 9);
        assert_eq!(mounts[5].mount_point, "/mnt/my disk");
        assert_eq!(mounts[5].fstype, "xfs");
        assert!(mounts[5].is_read_only());
        assert!(!mounts[0].is_read_only());
    }

    #[test]
    fn selection_keeps_real_filesystems_once_per_device() {
        let selected: Vec<String> = select(parse_mounts(MOUNTS), &settings(64))
            .into_iter()
            .map(|m| m.mount_point)
            .collect();
        assert_eq!(selected, ["/", "/mnt/my disk", "/mnt/nfs"]);
    }

    #[test]
    fn exclusion_matches_whole_path_components() {
        let mounts =
            parse_mounts("/dev/sdc1 /devices ext4 rw 0 0\n/dev/sdd1 /dev/pts2 ext4 rw 0 0\n");
        let selected = select(mounts, &settings(64));
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].mount_point, "/devices");
    }

    #[test]
    fn the_mount_cap_keeps_the_first_entries() {
        let selected = select(parse_mounts(MOUNTS), &settings(2));
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[1].mount_point, "/mnt/my disk");
        assert_eq!(select(parse_mounts(MOUNTS), &settings(0)), Vec::new());
    }

    #[test]
    fn measurements_follow_df_semantics() {
        let measurement = measure(FsStats {
            fragment_size: 4096,
            blocks: 1000,
            blocks_free: 400,
            blocks_available: 300,
            files: 1000,
            files_free: 900,
        })
        .unwrap();
        assert_eq!(measurement.size, 4_096_000);
        assert_eq!(measurement.available, 1_228_800);
        assert_close(measurement.used_percent.unwrap(), 2_457_600.0 / 3_686_400.0 * 100.0);
        assert_close(measurement.inodes_used_percent.unwrap(), 10.0);
    }

    #[test]
    fn filesystems_without_blocks_or_inodes_are_handled() {
        let empty = FsStats {
            fragment_size: 4096,
            blocks: 0,
            blocks_free: 0,
            blocks_available: 0,
            files: 0,
            files_free: 0,
        };
        assert_eq!(measure(empty), None);
        let no_inodes = FsStats { blocks: 10, blocks_free: 5, blocks_available: 5, ..empty };
        let Measurement { inodes_used_percent, .. } = measure(no_inodes).unwrap();
        assert_eq!(inodes_used_percent, None);
    }

    #[test]
    fn reports_usage_for_the_selected_mounts() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /data ext4 ro 0 0\n/dev/sdc1 /gone ext4 rw 0 0\n",
        )
        .root_dir("data");
        let samples = FilesystemCollector::default().collect(&host.context(0)).unwrap();
        assert_eq!(count(&samples, "fs.size_bytes"), 2);
        assert_eq!(count(&samples, "fs.read_only"), 2);
        let size = find(&samples, "fs.size_bytes").unwrap();
        assert!(size.value > 0.0);
        assert_eq!(size.labels.get("device"), Some("/dev/sda1"));
        assert_eq!(size.labels.get("fstype"), Some("ext4"));
        let used = value_where(&samples, "fs.used_percent", "mount", "/data");
        assert!((0.0..=100.0).contains(&used));
        assert_close(value_where(&samples, "fs.read_only", "mount", "/"), 0.0);
        assert_close(value_where(&samples, "fs.read_only", "mount", "/data"), 1.0);
    }

    #[test]
    fn the_mounts_file_can_be_redirected() {
        let host = FakeHost::new();
        host.proc("1/mounts", "/dev/sda1 / ext4 rw 0 0\n");
        let settings = FilesystemSettings {
            mounts_file: "1/mounts".to_owned(),
            ..FilesystemSettings::default()
        };
        let samples = FilesystemCollector::new(settings).collect(&host.context(0)).unwrap();
        assert_eq!(count(&samples, "fs.size_bytes"), 1);
    }

    #[test]
    fn a_missing_mounts_file_is_unavailable() {
        let host = FakeHost::new();
        let error = FilesystemCollector::default().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn an_empty_mounts_file_is_a_parse_error() {
        let host = FakeHost::new();
        host.proc("self/mounts", "garbage\n");
        let error = FilesystemCollector::default().collect(&host.context(0)).unwrap_err();
        assert!(!error.is_unavailable());
    }

    #[test]
    fn settings_are_partially_configurable() {
        let settings: FilesystemSettings = toml::from_str("max_mounts = 8").unwrap();
        assert_eq!(settings.max_mounts, 8);
        assert_eq!(settings.mounts_file, "self/mounts");
        assert!(toml::from_str::<FilesystemSettings>("unknown = 1").is_err());
    }
}
