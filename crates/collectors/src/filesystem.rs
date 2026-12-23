use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::fs::{StatVfs, statvfs};
use serde::{Deserialize, Serialize};
use sysora_telemetry::{CapabilityState, Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::math::percent_of;
use crate::metric::{
    FS_AVAIL_BYTES, FS_INODES_USED_PERCENT, FS_READ_ONLY, FS_SIZE_BYTES, FS_USED_PERCENT,
};
use crate::parse::{decode_octal_escapes, owned, read_text};
use crate::probe::{Pending, Pool, Reply, Task};
use crate::{CollectContext, CollectError, Collector};

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesystemSettings {
    pub mounts_file: String,
    pub include_fstypes: Vec<String>,
    pub exclude_mount_prefixes: Vec<String>,
    pub max_mounts: usize,
    #[serde(with = "sysora_telemetry::duration::text")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub probe_deadline: Duration,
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
                "/tmp/containerd-mount*",
            ]),
            max_mounts: 64,
            probe_deadline: Duration::from_secs(1),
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
        self.options.split(',').any(|option| matches!(option, "ro" | "emergency_ro"))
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
    prefixes.iter().any(|prefix| match prefix.strip_suffix('*') {
        Some(stem) => mount_point.starts_with(stem),
        None => Path::new(mount_point).starts_with(prefix),
    })
}

fn select(mounts: Vec<MountEntry>, settings: &FilesystemSettings) -> Vec<MountEntry> {
    let mut devices = HashSet::new();
    mounts
        .into_iter()
        .filter(|mount| settings.include_fstypes.contains(&mount.fstype))
        .filter(|mount| !is_excluded(&mount.mount_point, &settings.exclude_mount_prefixes))
        .filter(|mount| !mount.device.starts_with("/dev/") || devices.insert(mount.device.clone()))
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
    let available = if is_negative(stats.blocks_available) {
        0
    } else {
        stats.blocks_available.saturating_mul(stats.fragment_size)
    };
    let used = stats.blocks.saturating_sub(stats.blocks_free).saturating_mul(stats.fragment_size);
    Some(Measurement {
        size,
        available,
        used_percent: percent_of(used, used.saturating_add(available)),
        inodes_used_percent: percent_of(stats.files.saturating_sub(stats.files_free), stats.files),
    })
}

fn is_negative(printed_unsigned: u64) -> bool {
    printed_unsigned > i64::MAX.unsigned_abs()
}

type Stat = Task<FsStats>;

enum Launch {
    Started(Pending<FsStats>),
    Stuck(Duration),
    Failed(io::Error),
}

#[derive(Default)]
struct Outcome {
    measured: usize,
    skipped: usize,
    ignored: usize,
    first: Option<Reason>,
}

impl Outcome {
    fn skip(&mut self, reason: &Reason) {
        self.skipped += 1;
        self.first.get_or_insert_with(|| reason.clone());
    }

    fn ignore(&mut self) {
        self.ignored += 1;
    }
}

fn is_inaccessible_overlay(mount: &MountEntry, error: &io::Error) -> bool {
    mount.fstype == "overlay"
        && mount.mount_point != "/"
        && error.kind() == io::ErrorKind::PermissionDenied
}

pub struct FilesystemCollector {
    settings: FilesystemSettings,
    pool: Pool<FsStats>,
    stuck: HashMap<String, Pending<FsStats>>,
}

impl fmt::Debug for FilesystemCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FilesystemCollector")
            .field("settings", &self.settings)
            .field("stuck", &self.stuck.len())
            .finish_non_exhaustive()
    }
}

impl Default for FilesystemCollector {
    fn default() -> Self {
        Self::new(FilesystemSettings::default())
    }
}

fn stat_filesystem(path: &Path) -> io::Result<FsStats> {
    statvfs(path).map(FsStats::from).map_err(io::Error::from)
}

fn mount_labels(mount: &MountEntry) -> Labels {
    Labels::from_pairs([
        ("mount", mount.mount_point.clone()),
        ("device", mount.device.clone()),
        ("fstype", mount.fstype.clone()),
    ])
}

fn note_mount(
    context: &CollectContext<'_>,
    labels: &Labels,
    state: CapabilityState,
    reason: &Reason,
) {
    for metric in
        [&FS_SIZE_BYTES, &FS_AVAIL_BYTES, &FS_USED_PERCENT, &FS_INODES_USED_PERCENT, &FS_READ_ONLY]
    {
        context.notes().signal(metric, labels, state, reason.clone());
    }
}

fn classify(error: &io::Error) -> (CapabilityState, ReasonCode) {
    match error.kind() {
        io::ErrorKind::PermissionDenied => (CapabilityState::Denied, ReasonCode::PermissionDenied),
        io::ErrorKind::NotFound => (CapabilityState::Unsupported, ReasonCode::NotPresent),
        io::ErrorKind::TimedOut => (CapabilityState::Stuck, ReasonCode::DeadlineExceeded),
        _ => (CapabilityState::Degraded, ReasonCode::Faulted),
    }
}

fn emit(mount: &MountEntry, stats: FsStats, buffer: &mut SampleBuffer, outcome: &mut Outcome) {
    let Some(measurement) = measure(stats) else { return };
    let labels = mount_labels(mount);
    buffer.labeled_count(&FS_SIZE_BYTES, &labels, measurement.size);
    buffer.labeled_count(&FS_AVAIL_BYTES, &labels, measurement.available);
    if let Some(percent) = measurement.used_percent {
        buffer.labeled(&FS_USED_PERCENT, &labels, percent);
    }
    if let Some(percent) = measurement.inodes_used_percent {
        buffer.labeled(&FS_INODES_USED_PERCENT, &labels, percent);
    }
    buffer.labeled_count(&FS_READ_ONLY, &labels, u64::from(mount.is_read_only()));
    outcome.measured += 1;
}

impl FilesystemCollector {
    pub fn new(settings: FilesystemSettings) -> Self {
        Self::with_stat(settings, Arc::new(stat_filesystem))
    }

    fn with_stat(settings: FilesystemSettings, stat: Stat) -> Self {
        let pool = Pool::new("sysora-statvfs", stat, settings.max_mounts);
        Self { settings, pool, stuck: HashMap::new() }
    }

    fn launch(&mut self, mount_point: &str, path: PathBuf) -> Launch {
        let earlier = self.stuck.remove(mount_point);
        if let Some(pending) = earlier.and_then(|pending| pending.poll(&mut self.pool)) {
            let elapsed = pending.elapsed();
            self.stuck.insert(mount_point.to_owned(), pending);
            return Launch::Stuck(elapsed);
        }
        match self.pool.launch(path) {
            Ok(pending) => Launch::Started(pending),
            Err(error) => Launch::Failed(error),
        }
    }

    fn probe_batch(
        &mut self,
        context: &CollectContext<'_>,
        batch: Vec<MountEntry>,
        buffer: &mut SampleBuffer,
        outcome: &mut Outcome,
    ) {
        let deadline = Instant::now() + self.settings.probe_deadline;
        let mut started = Vec::new();
        for mount in batch {
            let path = context.paths.host_path(&mount.mount_point);
            match self.launch(&mount.mount_point, path) {
                Launch::Started(pending) => started.push((mount, pending)),
                Launch::Stuck(elapsed) => {
                    let detail = format!(
                        "statvfs on {} has not returned for {} s",
                        mount.mount_point,
                        elapsed.as_secs()
                    );
                    let reason = Reason::new(ReasonCode::DeadlineExceeded, detail);
                    note_mount(context, &mount_labels(&mount), CapabilityState::Stuck, &reason);
                    outcome.skip(&reason);
                }
                Launch::Failed(error) => {
                    let reason = Reason::new(ReasonCode::Faulted, error.to_string());
                    note_mount(context, &mount_labels(&mount), CapabilityState::Degraded, &reason);
                    outcome.skip(&reason);
                }
            }
        }
        for (mount, pending) in started {
            let wait = deadline.saturating_duration_since(Instant::now());
            match pending.wait(wait, &mut self.pool) {
                Reply::Done(Ok(stats)) => emit(&mount, stats, buffer, outcome),
                Reply::Done(Err(error)) => {
                    let (state, code) = classify(&error);
                    let detail = format!("statvfs on {}: {error}", mount.mount_point);
                    let reason = Reason::new(code, detail);
                    note_mount(context, &mount_labels(&mount), state, &reason);
                    if is_inaccessible_overlay(&mount, &error) {
                        outcome.ignore();
                    } else {
                        outcome.skip(&reason);
                    }
                }
                Reply::TimedOut(pending) => {
                    let detail = format!(
                        "statvfs on {} did not return within {} ms",
                        mount.mount_point,
                        self.settings.probe_deadline.as_millis()
                    );
                    let reason = Reason::new(ReasonCode::DeadlineExceeded, detail);
                    note_mount(context, &mount_labels(&mount), CapabilityState::Stuck, &reason);
                    outcome.skip(&reason);
                    self.stuck.insert(mount.mount_point, pending);
                }
                Reply::Lost => {
                    let detail = format!(
                        "the statvfs probe of {} ended without a result",
                        mount.mount_point
                    );
                    let reason = Reason::new(ReasonCode::Faulted, detail);
                    note_mount(context, &mount_labels(&mount), CapabilityState::Degraded, &reason);
                    outcome.skip(&reason);
                }
            }
        }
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
        let candidates = select(mounts, &self.settings);
        let listed: HashSet<&str> =
            candidates.iter().map(|mount| mount.mount_point.as_str()).collect();
        self.stuck.retain(|mount_point, _| listed.contains(mount_point.as_str()));
        let total = candidates.len();
        let mut buffer = SampleBuffer::new(context.at);
        let mut outcome = Outcome::default();
        let mut remaining = candidates.into_iter();
        while outcome.measured < self.settings.max_mounts {
            let room = self.settings.max_mounts - outcome.measured;
            let batch: Vec<MountEntry> = remaining.by_ref().take(room).collect();
            if batch.is_empty() {
                break;
            }
            self.probe_batch(context, batch, &mut buffer, &mut outcome);
        }
        let unexamined = remaining.count();
        context.notes().capped(unexamined);
        let considered = total.saturating_sub(outcome.ignored);
        if let Some(reason) = outcome.first {
            let detail = format!(
                "{} of {considered} mounts were not measured, first: {}",
                outcome.skipped, reason.detail
            );
            context.notes().degrade(Reason::new(reason.code, detail));
        } else if unexamined > 0 {
            let detail = format!(
                "max_mounts is {}: {unexamined} more mounts were not examined",
                self.settings.max_mounts
            );
            context.notes().degrade(Reason::new(ReasonCode::Limited, detail));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Sample};

    use super::{
        FilesystemCollector, FilesystemSettings, FsStats, Measurement, MountEntry, Stat,
        is_excluded, measure, parse_mounts, select, stat_filesystem,
    };
    use crate::testing::{FakeHost, assert_close, count, degradations, find, signals, value_where};
    use crate::{CollectContext, Collector, Note};

    struct Gate {
        open: Mutex<bool>,
        changed: Condvar,
    }

    impl Gate {
        fn closed() -> Arc<Self> {
            Arc::new(Self { open: Mutex::new(false), changed: Condvar::new() })
        }

        fn wait(&self) {
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.changed.wait(open).unwrap();
            }
        }

        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.changed.notify_all();
        }
    }

    fn mounts_measured(samples: &[Sample]) -> Vec<String> {
        let mut mounts: Vec<String> = samples
            .iter()
            .filter(|sample| sample.metric.name() == "fs.size_bytes")
            .filter_map(|sample| sample.labels.get("mount").map(str::to_owned))
            .collect();
        mounts.sort();
        mounts
    }

    fn quick(max_mounts: usize) -> FilesystemSettings {
        FilesystemSettings {
            max_mounts,
            probe_deadline: Duration::from_millis(100),
            ..FilesystemSettings::default()
        }
    }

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
    fn the_emergency_read_only_option_that_ext4_prints_marks_a_mount_read_only() {
        let mounts = parse_mounts(
            "/dev/sda1 / ext4 rw,relatime,errors=remount-ro,emergency_ro 0 0\n\
             /dev/sdb1 /data ext4 rw,emergency_ro,discard 0 0\n\
             /dev/sdc1 /log ext4 rw,relatime,shutdown 0 0\n\
             /dev/sdd1 /mnt ext4 rw,noemergency_ro,nro 0 0\n\
             /dev/sde1 /ro ext4 ro,errors=remount-ro 0 0\n",
        );
        let flags: Vec<bool> = mounts.iter().map(MountEntry::is_read_only).collect();
        assert_eq!(flags, [true, true, false, false, true]);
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
    fn a_trailing_star_matches_names_that_start_with_the_text_before_it() {
        let prefixes = vec!["/tmp/containerd-mount*".to_owned()];
        assert!(is_excluded("/tmp/containerd-mount4164821415", &prefixes));
        assert!(is_excluded("/tmp/containerd-mount", &prefixes));
        assert!(is_excluded("/tmp/containerd-mount4164821415/inner", &prefixes));
        assert!(!is_excluded("/tmp/containerd", &prefixes));
        assert!(!is_excluded("/tmp", &prefixes));
        assert!(!is_excluded("/mnt/containerd-mount1", &prefixes));
    }

    #[test]
    fn a_prefix_without_a_star_still_matches_whole_components() {
        let prefixes = vec!["/tmp/containerd-mount".to_owned()];
        assert!(!is_excluded("/tmp/containerd-mount4164821415", &prefixes));
        assert!(is_excluded("/tmp/containerd-mount/inner", &prefixes));
    }

    #[test]
    fn the_default_settings_skip_the_transient_mounts_of_containerd() {
        let mounts = parse_mounts(
            "overlay /tmp/containerd-mount4164821415 overlay ro,relatime 0 0\n\
             /dev/sda1 /tmp ext4 rw 0 0\n",
        );
        let selected = select(mounts, &settings(64));
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].mount_point, "/tmp");
    }

    #[test]
    fn selection_does_not_apply_the_cap() {
        assert_eq!(select(parse_mounts(MOUNTS), &settings(1)).len(), 3);
        assert_eq!(select(parse_mounts(MOUNTS), &settings(0)).len(), 3);
    }

    #[test]
    fn a_zero_cap_measures_nothing() {
        let host = FakeHost::new();
        host.proc("self/mounts", "/dev/sda1 / ext4 rw 0 0\n");
        let samples = FilesystemCollector::new(quick(0)).collect(&host.context(0)).unwrap();
        assert_eq!(samples, Vec::new());
    }

    #[test]
    fn unreadable_mounts_do_not_use_up_the_cap_and_are_reported() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "/dev/sda1 /gone ext4 rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n\
             /dev/sdc1 /b ext4 rw 0 0\n/dev/sdd1 /c ext4 rw 0 0\n",
        )
        .root_dir("a")
        .root_dir("b")
        .root_dir("c");
        let context = host.context(0);
        let samples = FilesystemCollector::new(quick(2)).collect(&context).unwrap();
        assert_eq!(mounts_measured(&samples), ["/a", "/b"]);
        let degraded = degradations(&context);
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::NotPresent);
        assert!(degraded[0].detail.contains("1 of 4 mounts were not measured"), "{degraded:?}");
    }

    #[test]
    fn an_unreadable_mount_is_noted_on_each_of_its_series() {
        let host = FakeHost::new();
        host.proc("self/mounts", "/dev/sda1 /gone ext4 rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n")
            .root_dir("a");
        let context = host.context(0);
        FilesystemCollector::new(quick(8)).collect(&context).unwrap();
        let noted = signals(&context);
        assert_eq!(noted.len(), 5);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Unsupported));
    }

    #[test]
    fn reaching_the_cap_with_everything_readable_is_reported_as_limited() {
        let host = FakeHost::new();
        host.proc("self/mounts", "/dev/sda1 /a ext4 rw 0 0\n/dev/sdb1 /b ext4 rw 0 0\n")
            .root_dir("a")
            .root_dir("b");
        let context = host.context(0);
        let samples = FilesystemCollector::new(quick(1)).collect(&context).unwrap();
        assert_eq!(mounts_measured(&samples), ["/a"]);
        let degraded = degradations(&context);
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::Limited);
        assert!(degraded[0].detail.contains("1 more mounts were not examined"), "{degraded:?}");
        assert_eq!(context.notes().take_capped(), 1);
    }

    #[test]
    fn a_denied_statvfs_is_noted_as_denied() {
        let host = FakeHost::new();
        host.proc("self/mounts", "/dev/sda1 /locked ext4 rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n")
            .root_dir("a");
        let stat: Stat = Arc::new(|path| {
            if path.ends_with("locked") {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                stat_filesystem(path)
            }
        });
        let context = host.context(0);
        let samples = FilesystemCollector::with_stat(quick(8), stat).collect(&context).unwrap();
        assert_eq!(mounts_measured(&samples), ["/a"]);
        let (states, degraded) = noted(&context);
        assert_eq!(states.len(), 5);
        assert!(states.iter().all(|state| *state == CapabilityState::Denied), "{states:?}");
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::PermissionDenied);
        assert!(degraded[0].detail.contains("1 of 2 mounts were not measured"), "{degraded:?}");
    }

    fn noted(context: &CollectContext<'_>) -> (Vec<CapabilityState>, Vec<Reason>) {
        let mut states = Vec::new();
        let mut degraded = Vec::new();
        for note in context.notes().take() {
            match note {
                Note::Signal { state, .. } => states.push(state),
                Note::Degrade(reason) => degraded.push(reason),
                Note::Interrupt { .. } => {}
            }
        }
        (states, degraded)
    }

    fn denying(suffix: &'static str) -> Stat {
        Arc::new(move |path| {
            if path.ends_with(suffix) {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                stat_filesystem(path)
            }
        })
    }

    #[test]
    fn a_denied_overlay_is_noted_but_does_not_degrade_the_collector() {
        let host = FakeHost::new();
        host.proc("self/mounts", "overlay /locked overlay rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n")
            .root_dir("a");
        let context = host.context(0);
        let samples =
            FilesystemCollector::with_stat(quick(8), denying("locked")).collect(&context).unwrap();
        assert_eq!(mounts_measured(&samples), ["/a"]);
        let (states, degraded) = noted(&context);
        assert_eq!(states.len(), 5);
        assert!(states.iter().all(|state| *state == CapabilityState::Denied), "{states:?}");
        assert_eq!(degraded, Vec::new());
    }

    #[test]
    fn a_denied_overlay_is_left_out_of_the_counts_of_a_real_degradation() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "overlay /locked overlay rw 0 0\n/dev/sda1 /gone ext4 rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n",
        )
        .root_dir("a");
        let context = host.context(0);
        FilesystemCollector::with_stat(quick(8), denying("locked")).collect(&context).unwrap();
        let degraded = degradations(&context);
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::NotPresent);
        assert!(degraded[0].detail.contains("1 of 2 mounts were not measured"), "{degraded:?}");
    }

    #[test]
    fn a_denied_overlay_at_the_root_is_still_reported() {
        let host = FakeHost::new();
        host.proc("self/mounts", "overlay / overlay rw 0 0\n");
        let stat: Stat = Arc::new(|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)));
        let context = host.context(0);
        let samples = FilesystemCollector::with_stat(quick(8), stat).collect(&context).unwrap();
        assert_eq!(samples, Vec::new());
        let degraded = degradations(&context);
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::PermissionDenied);
        assert!(degraded[0].detail.contains("1 of 1 mounts were not measured"), "{degraded:?}");
    }

    #[test]
    fn an_overlay_that_fails_for_another_reason_is_still_reported() {
        let host = FakeHost::new();
        host.proc("self/mounts", "overlay /gone overlay rw 0 0\n/dev/sdb1 /a ext4 rw 0 0\n")
            .root_dir("a");
        let context = host.context(0);
        FilesystemCollector::new(quick(8)).collect(&context).unwrap();
        let degraded = degradations(&context);
        assert_eq!(degraded.len(), 1);
        assert_eq!(degraded[0].code, ReasonCode::NotPresent);
        assert!(degraded[0].detail.contains("1 of 2 mounts were not measured"), "{degraded:?}");
    }

    #[test]
    fn a_hung_mount_does_not_stop_the_round_and_is_probed_only_once() {
        let host = FakeHost::new();
        host.proc("self/mounts", "/dev/sda1 /ok ext4 rw 0 0\n/dev/sdb1 /hung ext4 rw 0 0\n")
            .root_dir("ok")
            .root_dir("hung");
        let gate = Gate::closed();
        let hung_probes = Arc::new(AtomicUsize::new(0));
        let stat: Stat = {
            let gate = Arc::clone(&gate);
            let probes = Arc::clone(&hung_probes);
            Arc::new(move |path| {
                if path.ends_with("hung") {
                    probes.fetch_add(1, Ordering::SeqCst);
                    gate.wait();
                }
                stat_filesystem(path)
            })
        };
        let mut collector = FilesystemCollector::with_stat(quick(8), stat);

        let started = Instant::now();
        let context = host.context(0);
        let samples = collector.collect(&context).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(mounts_measured(&samples), ["/ok"]);
        let noted = signals(&context);
        assert_eq!(noted.len(), 5);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Stuck));

        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert_eq!(mounts_measured(&samples), ["/ok"]);
        assert_eq!(hung_probes.load(Ordering::SeqCst), 1);
        let degraded = degradations(&context);
        assert_eq!(degraded[0].code, ReasonCode::DeadlineExceeded);

        gate.release();
        let mut recovered = false;
        for round in 2..200 {
            thread::sleep(Duration::from_millis(20));
            let samples = collector.collect(&host.context(round * 10)).unwrap();
            if mounts_measured(&samples) == ["/hung", "/ok"] {
                recovered = true;
                break;
            }
        }
        assert!(recovered, "the mount was never measured again");
        assert_eq!(hung_probes.load(Ordering::SeqCst), 2);
    }

    fn recording_threads(threads: &Arc<Mutex<HashSet<thread::ThreadId>>>) -> Stat {
        let threads = Arc::clone(threads);
        Arc::new(move |path| {
            threads.lock().unwrap().insert(thread::current().id());
            stat_filesystem(path)
        })
    }

    #[test]
    fn the_probe_threads_live_across_rounds() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "/dev/sda1 /a ext4 rw 0 0\n/dev/sdb1 /b ext4 rw 0 0\n/dev/sdc1 /c ext4 rw 0 0\n",
        )
        .root_dir("a")
        .root_dir("b")
        .root_dir("c");
        let threads = Arc::new(Mutex::new(HashSet::new()));
        let mut collector = FilesystemCollector::with_stat(quick(8), recording_threads(&threads));

        for round in 0..20 {
            let samples = collector.collect(&host.context(round)).unwrap();
            assert_eq!(mounts_measured(&samples), ["/a", "/b", "/c"]);
        }

        let used = threads.lock().unwrap().len();
        assert!(used <= 3, "60 probes used {used} threads");
    }

    #[test]
    fn a_hung_mount_holds_one_thread_and_the_others_keep_theirs() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "/dev/sda1 /a ext4 rw 0 0\n/dev/sdb1 /b ext4 rw 0 0\n/dev/sdc1 /hung ext4 rw 0 0\n",
        )
        .root_dir("a")
        .root_dir("b")
        .root_dir("hung");
        let gate = Gate::closed();
        let threads = Arc::new(Mutex::new(HashSet::new()));
        let stat: Stat = {
            let gate = Arc::clone(&gate);
            let recording = recording_threads(&threads);
            Arc::new(move |path| {
                if path.ends_with("hung") {
                    gate.wait();
                }
                recording(path)
            })
        };
        let mut collector = FilesystemCollector::with_stat(quick(8), stat);

        for round in 0..10 {
            let samples = collector.collect(&host.context(round)).unwrap();
            assert_eq!(mounts_measured(&samples), ["/a", "/b"], "round {round}");
        }
        gate.release();
        let mut recovered = false;
        for round in 10..200 {
            thread::sleep(Duration::from_millis(20));
            let samples = collector.collect(&host.context(round)).unwrap();
            if mounts_measured(&samples) == ["/a", "/b", "/hung"] {
                recovered = true;
                break;
            }
        }
        assert!(recovered, "the mount was never measured again");
        for round in 200..210 {
            collector.collect(&host.context(round)).unwrap();
        }

        let used = threads.lock().unwrap().len();
        assert!(used <= 3, "three mounts used {used} threads");
    }

    #[test]
    fn a_negative_available_count_is_zero_available_and_a_full_filesystem() {
        let measurement = measure(FsStats {
            fragment_size: 4096,
            blocks: 1000,
            blocks_free: 100,
            blocks_available: u64::MAX - 7,
            files: 10,
            files_free: 5,
        })
        .unwrap();
        assert_eq!(measurement.available, 0);
        assert_close(measurement.used_percent.unwrap(), 100.0);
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
    fn a_mount_in_emergency_read_only_is_reported_as_read_only() {
        let host = FakeHost::new();
        host.proc(
            "self/mounts",
            "/dev/sda1 / ext4 rw,relatime,emergency_ro 0 0\n/dev/sdb1 /data ext4 rw,relatime 0 0\n",
        )
        .root_dir("data");
        let samples = FilesystemCollector::default().collect(&host.context(0)).unwrap();
        assert_close(value_where(&samples, "fs.read_only", "mount", "/"), 1.0);
        assert_close(value_where(&samples, "fs.read_only", "mount", "/data"), 0.0);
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
        assert_eq!(settings.probe_deadline, Duration::from_secs(1));
        let tuned: FilesystemSettings = toml::from_str("probe_deadline = \"250ms\"").unwrap();
        assert_eq!(tuned.probe_deadline, Duration::from_millis(250));
        assert_eq!(settings.mounts_file, "self/mounts");
        assert!(toml::from_str::<FilesystemSettings>("unknown = 1").is_err());
    }
}
