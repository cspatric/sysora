use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use sysora_graph::Unavailable;

const DEADLINE_CHECK_INTERVAL: usize = 1_024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline {
    end: Option<Instant>,
}

impl Deadline {
    pub(crate) fn after(budget: Duration) -> Self {
        Self { end: Instant::now().checked_add(budget) }
    }

    pub(crate) fn passed(&self) -> bool {
        self.end.is_some_and(|end| Instant::now() >= end)
    }
}

pub(crate) fn classify(error: &io::Error) -> Unavailable {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Unavailable::Denied
    } else if error.kind() == io::ErrorKind::NotFound
        || error.raw_os_error() == Some(Errno::SRCH.raw_os_error())
    {
        Unavailable::Absent
    } else {
        Unavailable::Failed
    }
}

#[derive(Debug)]
pub(crate) struct Bounded {
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

pub(crate) fn read_bounded(path: &Path, limit: usize) -> Result<Bounded, Unavailable> {
    let file = File::open(path).map_err(|error| classify(&error))?;
    let reach = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::new();
    file.take(reach).read_to_end(&mut bytes).map_err(|error| classify(&error))?;
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
        if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
            bytes.truncate(end + 1);
        }
    }
    Ok(Bounded { text: String::from_utf8_lossy(&bytes).into_owned(), truncated })
}

pub(crate) fn file_identity(path: &Path) -> Result<(u64, u64), Unavailable> {
    let metadata = fs::metadata(path).map_err(|error| classify(&error))?;
    Ok((metadata.dev(), metadata.ino()))
}

pub(crate) fn device_numbers(device: u64) -> (u32, u32) {
    let major = ((device >> 8) & 0xfff) | ((device >> 32) & 0xffff_f000);
    let minor = (device & 0xff) | ((device >> 12) & 0xffff_ff00);
    (u32::try_from(major).unwrap_or(u32::MAX), u32::try_from(minor).unwrap_or(u32::MAX))
}

pub(crate) fn link_target(path: &Path) -> Result<String, Unavailable> {
    fs::read_link(path)
        .map(|target| target.to_string_lossy().into_owned())
        .map_err(|error| classify(&error))
}

#[derive(Debug)]
pub(crate) struct Listed {
    pub(crate) pids: Vec<u32>,
    pub(crate) truncated: bool,
}

fn numeric(name: &std::ffi::OsStr) -> Option<u32> {
    let text = name.to_str()?;
    if text.is_empty() || text.len() > 10 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(crate) fn list_pids(
    directory: &Path,
    max: usize,
    deadline: &Deadline,
) -> Result<Listed, Unavailable> {
    let entries = fs::read_dir(directory).map_err(|error| classify(&error))?;
    let mut pids = Vec::new();
    let mut truncated = false;
    for (index, entry) in entries.enumerate() {
        if index % DEADLINE_CHECK_INTERVAL == DEADLINE_CHECK_INTERVAL - 1 && deadline.passed() {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            truncated = true;
            break;
        };
        let Some(pid) = numeric(&entry.file_name()) else { continue };
        if pids.len() >= max {
            truncated = true;
            break;
        }
        pids.push(pid);
    }
    pids.sort_unstable();
    Ok(Listed { pids, truncated })
}

#[derive(Debug)]
pub(crate) struct Names {
    pub(crate) names: Vec<String>,
    pub(crate) truncated: bool,
}

pub(crate) fn list_names(directory: &Path, max: usize) -> Result<Names, Unavailable> {
    let entries = fs::read_dir(directory).map_err(|error| classify(&error))?;
    let mut names = Vec::new();
    let mut truncated = false;
    for entry in entries {
        let Ok(entry) = entry else {
            truncated = true;
            break;
        };
        if names.len() >= max {
            truncated = true;
            break;
        }
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(Names { names, truncated })
}

pub(crate) fn count_entries(
    directory: &Path,
    max: usize,
    deadline: &Deadline,
) -> Result<(usize, bool), Unavailable> {
    let entries = fs::read_dir(directory).map_err(|error| classify(&error))?;
    let mut count = 0;
    for entry in entries {
        if count >= max
            || (count % DEADLINE_CHECK_INTERVAL == DEADLINE_CHECK_INTERVAL - 1 && deadline.passed())
        {
            return Ok((count, true));
        }
        if entry.is_err() {
            return Ok((count, true));
        }
        count += 1;
    }
    Ok((count, false))
}

pub(crate) fn bracketed_id(text: &str, kind: &str) -> Option<u64> {
    let inner = text.strip_prefix(kind)?.strip_prefix(":[")?.strip_suffix(']')?;
    inner.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use sysora_graph::Unavailable;

    use super::{
        Deadline, bracketed_id, count_entries, device_numbers, file_identity, link_target,
        list_names, list_pids, read_bounded,
    };

    #[test]
    fn device_numbers_follow_the_kernel_encoding_for_small_and_large_values() {
        assert_eq!(device_numbers(0x0801), (8, 1));
        assert_eq!(device_numbers(0), (0, 0));
        let make = |major: u64, minor: u64| {
            ((major & 0xfff) << 8)
                | ((major & !0xfff) << 32)
                | (minor & 0xff)
                | ((minor & !0xff) << 12)
        };
        assert_eq!(device_numbers(make(259, 3)), (259, 3));
        assert_eq!(device_numbers(make(0x1234, 0x56789)), (0x1234, 0x56789));
    }

    #[test]
    fn a_file_identity_is_stable_and_missing_files_are_absent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        fs::write(&path, "x").unwrap();
        let first = file_identity(&path).unwrap();
        assert_eq!(first, file_identity(&path).unwrap());
        fs::write(dir.path().join("other"), "x").unwrap();
        assert_ne!(first.1, file_identity(&dir.path().join("other")).unwrap().1);
        assert_eq!(file_identity(&dir.path().join("none")).unwrap_err(), Unavailable::Absent);
    }

    #[test]
    fn a_zero_budget_deadline_has_already_passed() {
        assert!(Deadline::after(Duration::ZERO).passed());
        assert!(!Deadline::after(Duration::from_secs(3_600)).passed());
        assert!(!Deadline::after(Duration::MAX).passed());
    }

    #[test]
    fn numeric_entries_are_listed_in_ascending_order_and_names_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["30", "4", "1234", "self", "12x", "", "99999999999", "-5"] {
            if !name.is_empty() {
                fs::write(dir.path().join(name), "").unwrap();
            }
        }
        let listed = list_pids(dir.path(), 100, &Deadline::after(Duration::from_secs(60))).unwrap();
        assert_eq!(listed.pids, [4, 30, 1234]);
        assert!(!listed.truncated);
    }

    #[test]
    fn the_listing_stops_at_the_cap_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        for pid in 1..=10 {
            fs::write(dir.path().join(pid.to_string()), "").unwrap();
        }
        let deadline = Deadline::after(Duration::from_secs(60));
        let listed = list_pids(dir.path(), 4, &deadline).unwrap();
        assert_eq!(listed.pids.len(), 4);
        assert!(listed.truncated);
        let exact = list_pids(dir.path(), 10, &deadline).unwrap();
        assert_eq!(exact.pids.len(), 10);
        assert!(!exact.truncated);
    }

    #[test]
    fn a_missing_directory_is_absent_and_a_denied_one_is_denied() {
        let dir = tempfile::tempdir().unwrap();
        let deadline = Deadline::after(Duration::from_secs(60));
        assert_eq!(
            list_pids(&dir.path().join("none"), 10, &deadline).unwrap_err(),
            Unavailable::Absent
        );
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read_dir(&locked).is_err() {
            assert_eq!(list_pids(&locked, 10, &deadline).unwrap_err(), Unavailable::Denied);
            assert_eq!(list_names(&locked, 10).unwrap_err(), Unavailable::Denied);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn bounded_reads_cut_at_a_whole_line_and_report_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("table");
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let whole = read_bounded(&path, 100).unwrap();
        assert_eq!(whole.text, "one\ntwo\nthree\n");
        assert!(!whole.truncated);
        let cut = read_bounded(&path, 10).unwrap();
        assert_eq!(cut.text, "one\ntwo\n");
        assert!(cut.truncated);
        let exact = read_bounded(&path, 14).unwrap();
        assert!(!exact.truncated);
    }

    #[test]
    fn invalid_utf8_is_replaced_not_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("raw");
        fs::write(&path, [b'a', 0xff, b'\n']).unwrap();
        assert_eq!(read_bounded(&path, 10).unwrap().text, "a\u{fffd}\n");
    }

    #[test]
    fn links_are_read_without_following_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fd");
        std::os::unix::fs::symlink("socket:[4242]", &path).unwrap();
        assert_eq!(link_target(&path).unwrap(), "socket:[4242]");
        assert_eq!(link_target(&dir.path().join("missing")).unwrap_err(), Unavailable::Absent);
    }

    #[test]
    fn entry_counts_are_capped_and_marked() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..20 {
            fs::write(dir.path().join(format!("e{index}")), "").unwrap();
        }
        let deadline = Deadline::after(Duration::from_secs(60));
        assert_eq!(count_entries(dir.path(), 100, &deadline).unwrap(), (20, false));
        assert_eq!(count_entries(dir.path(), 5, &deadline).unwrap(), (5, true));
        let names = list_names(dir.path(), 8).unwrap();
        assert_eq!(names.names.len(), 8);
        assert!(names.truncated);
    }

    #[test]
    fn bracketed_identifiers_need_the_exact_kind() {
        assert_eq!(bracketed_id("net:[4026531840]", "net"), Some(4_026_531_840));
        assert_eq!(bracketed_id("socket:[77]", "socket"), Some(77));
        assert_eq!(bracketed_id("socket:[77]", "net"), None);
        assert_eq!(bracketed_id("socket:77", "socket"), None);
        assert_eq!(bracketed_id("socket:[x]", "socket"), None);
        assert_eq!(bracketed_id("socket:[77", "socket"), None);
    }
}
