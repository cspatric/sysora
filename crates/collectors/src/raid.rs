use std::path::Path;

use sysora_telemetry::{Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::optional_metric::{
    RAID_ACTIVE, RAID_BROKEN, RAID_DEGRADED_DISKS, RAID_DISKS, RAID_FAILED_MEMBERS,
    RAID_SYNC_PROGRESS_PERCENT,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector};

const MAX_ARRAYS: usize = 64;
const MAX_NAME_BYTES: usize = 32;
const ACTIONS: [&str; 4] = ["resync", "recovery", "reshape", "check"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Active,
    Broken,
    Inactive,
}

#[derive(Clone, Debug, PartialEq)]
struct Array {
    name: String,
    state: State,
    disks: Option<(u64, u64)>,
    failed: u64,
    sync: Option<(&'static str, f64)>,
}

#[derive(Debug, Default, PartialEq)]
struct Parsed {
    arrays: Vec<Array>,
    truncated: bool,
    malformed: usize,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn header(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_once(" : ")?;
    let name = name.trim();
    (!name.contains(char::is_whitespace) && !name.is_empty()).then_some((name, rest))
}

fn count_failed(devices: &str) -> u64 {
    let mut failed = 0;
    for token in devices.split_whitespace() {
        let Some((_, flags)) = token.split_once(']') else { continue };
        if flags.contains("(F)") {
            failed += 1;
        }
    }
    failed
}

fn disks_of(line: &str) -> Option<(u64, u64)> {
    line.split_whitespace().find_map(|token| {
        let inner = token.strip_prefix('[')?.strip_suffix(']')?;
        let (configured, working) = inner.split_once('/')?;
        Some((configured.parse().ok()?, working.parse().ok()?))
    })
}

fn sync_of(line: &str) -> Option<(&'static str, f64)> {
    for action in ACTIONS {
        let Some(position) = line.find(action) else { continue };
        let rest = line[position + action.len()..].trim_start();
        let rest = rest.strip_prefix('=')?;
        let percent: f64 = rest.trim_start().split('%').next()?.trim().parse().ok()?;
        if percent.is_finite() && percent >= 0.0 {
            return Some((action, percent.min(100.0)));
        }
        return None;
    }
    None
}

fn parse_array(name: &str, rest: &str, body: &[&str]) -> Option<Array> {
    let mut tokens = rest.split_whitespace();
    let state = match tokens.next()? {
        "active" => State::Active,
        "broken" => State::Broken,
        "inactive" => State::Inactive,
        _ => return None,
    };
    let devices = rest.split_once(char::is_whitespace).map_or("", |(_, tail)| tail);
    let mut disks = None;
    let mut sync = None;
    for line in body {
        disks = disks.or_else(|| disks_of(line));
        sync = sync.or_else(|| sync_of(line));
    }
    Some(Array { name: name.to_owned(), state, disks, failed: count_failed(devices), sync })
}

struct Pending<'a> {
    name: &'a str,
    rest: &'a str,
    body: Vec<&'a str>,
}

fn finish(pending: Option<Pending<'_>>, parsed: &mut Parsed) {
    let Some(pending) = pending else { return };
    if !valid_name(pending.name) {
        parsed.malformed += 1;
    } else if parsed.arrays.len() >= MAX_ARRAYS {
        parsed.truncated = true;
    } else if let Some(array) = parse_array(pending.name, pending.rest, &pending.body) {
        parsed.arrays.push(array);
    } else {
        parsed.malformed += 1;
    }
}

fn parse_mdstat(path: &Path, text: &str) -> Result<Parsed, CollectError> {
    let mut lines = text.lines().skip_while(|line| line.trim().is_empty());
    match lines.next() {
        Some(first) if first.starts_with("Personalities :") => {}
        _ => return Err(CollectError::parse(path, "the file does not start with Personalities")),
    }
    let mut parsed = Parsed::default();
    let mut current: Option<Pending<'_>> = None;
    for line in lines {
        if line.starts_with("unused devices:") {
            finish(current.take(), &mut parsed);
            continue;
        }
        if !line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
            finish(current.take(), &mut parsed);
            current = header(line).map(|(name, rest)| Pending { name, rest, body: Vec::new() });
            continue;
        }
        if let Some(pending) = current.as_mut() {
            pending.body.push(line);
        }
    }
    finish(current, &mut parsed);
    Ok(parsed)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RaidCollector;

impl RaidCollector {
    pub fn new() -> Self {
        Self
    }
}

impl Collector for RaidCollector {
    fn name(&self) -> &'static str {
        "raid"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("mdstat");
        let parsed = parse_mdstat(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        for array in &parsed.arrays {
            let labels = Labels::single("array", array.name.clone());
            buffer.labeled(&RAID_ACTIVE, &labels, f64::from(array.state == State::Active));
            buffer.labeled(&RAID_BROKEN, &labels, f64::from(array.state == State::Broken));
            buffer.labeled_count(&RAID_FAILED_MEMBERS, &labels, array.failed);
            if let Some((configured, working)) = array.disks {
                buffer.labeled_count(&RAID_DISKS, &labels, configured);
                buffer.labeled_count(
                    &RAID_DEGRADED_DISKS,
                    &labels,
                    configured.saturating_sub(working),
                );
            }
            if let Some((action, percent)) = array.sync {
                let labels = labels.with("action", action);
                buffer.labeled(&RAID_SYNC_PROGRESS_PERCENT, &labels, percent);
            }
        }
        if parsed.truncated {
            context.notes().degrade(Reason::new(
                ReasonCode::Limited,
                format!("only the first {MAX_ARRAYS} arrays of {} are reported", path.display()),
            ));
        } else if parsed.malformed > 0 {
            context.notes().degrade(Reason::new(
                ReasonCode::Malformed,
                format!("{} entries of {} could not be read", parsed.malformed, path.display()),
            ));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::path::Path;

    use sysora_telemetry::ReasonCode;

    use super::{RaidCollector, State, parse_mdstat};
    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, count, degradations, has, value_where};

    const CLEAN: &str = "\
Personalities : [raid1] [raid6] [raid5] [raid4]
md0 : active raid1 sdb1[1] sda1[0]
      976630336 blocks super 1.2 [2/2] [UU]
      bitmap: 0/8 pages [0KB], 65536KB chunk

unused devices: <none>
";

    const DEGRADED: &str = "\
Personalities : [raid1] [raid6] [raid5] [raid4]
md0 : active raid1 sdb1[1] sda1[0]
      976630336 blocks super 1.2 [2/2] [UU]

md1 : active raid5 sdd1[3] sdc1[1] sdb2[0] sda2[2](F)
      3906762240 blocks super 1.2 level 5, 512k chunk, algorithm 2 [4/3] [UUU_]
      [>....................]  recovery =  2.3% (46143228/1953381120) finish=480.4min speed=66139K/sec
      bitmap: 15/15 pages [60KB], 65536KB chunk

md2 : inactive sde1[0](S)
      1953381120 blocks super 1.2

md3 : active (auto-read-only) raid1 sdf1[0] sdg1[1]
      1000 blocks [2/2] [UU]
      resync=PENDING

md4 : active raid0 sdh1[0] sdi1[1]
      2000 blocks super 1.2 512k chunks

md5 : broken raid1 sdj1[0](F) sdk1[1](F)
      100 blocks super 1.2 [2/0] [__]

unused devices: <none>
";

    fn parse(text: &str) -> super::Parsed {
        parse_mdstat(Path::new("/proc/mdstat"), text).unwrap()
    }

    fn collect(text: &str) -> Vec<sysora_telemetry::Sample> {
        let host = FakeHost::new();
        host.proc("mdstat", text);
        RaidCollector::new().collect(&host.context(0)).unwrap()
    }

    #[test]
    fn a_clean_array_has_no_failures_and_no_resync() {
        let samples = collect(CLEAN);
        assert_close(value_where(&samples, "raid.active", "array", "md0"), 1.0);
        assert_close(value_where(&samples, "raid.broken", "array", "md0"), 0.0);
        assert_close(value_where(&samples, "raid.disks", "array", "md0"), 2.0);
        assert_close(value_where(&samples, "raid.degraded_disks", "array", "md0"), 0.0);
        assert_close(value_where(&samples, "raid.failed_members", "array", "md0"), 0.0);
        assert!(!has(&samples, "raid.sync_progress_percent"));
    }

    #[test]
    fn a_degraded_array_reports_the_missing_disk_the_failed_member_and_the_progress() {
        let samples = collect(DEGRADED);
        assert_close(value_where(&samples, "raid.disks", "array", "md1"), 4.0);
        assert_close(value_where(&samples, "raid.degraded_disks", "array", "md1"), 1.0);
        assert_close(value_where(&samples, "raid.failed_members", "array", "md1"), 1.0);
        let progress = samples
            .iter()
            .find(|sample| sample.metric.name() == "raid.sync_progress_percent")
            .unwrap();
        assert_close(progress.value, 2.3);
        assert_eq!(progress.labels.get("array"), Some("md1"));
        assert_eq!(progress.labels.get("action"), Some("recovery"));
        assert_eq!(count(&samples, "raid.sync_progress_percent"), 1);
    }

    #[test]
    fn inactive_and_broken_arrays_are_not_active() {
        let samples = collect(DEGRADED);
        assert_close(value_where(&samples, "raid.active", "array", "md2"), 0.0);
        assert_close(value_where(&samples, "raid.broken", "array", "md2"), 0.0);
        assert_close(value_where(&samples, "raid.active", "array", "md5"), 0.0);
        assert_close(value_where(&samples, "raid.broken", "array", "md5"), 1.0);
        assert_close(value_where(&samples, "raid.degraded_disks", "array", "md5"), 2.0);
        assert_close(value_where(&samples, "raid.failed_members", "array", "md5"), 2.0);
    }

    #[test]
    fn an_array_without_a_device_status_has_no_disk_counts() {
        let samples = collect(DEGRADED);
        let named = |metric: &str, array: &str| {
            samples.iter().any(|sample| {
                sample.metric.name() == metric && sample.labels.get("array") == Some(array)
            })
        };
        assert!(named("raid.active", "md4"));
        assert!(!named("raid.disks", "md4"));
        assert!(!named("raid.degraded_disks", "md4"));
        assert!(!named("raid.disks", "md2"));
    }

    #[test]
    fn a_read_only_array_that_waits_for_a_resync_has_no_progress_value() {
        let samples = collect(DEGRADED);
        assert_close(value_where(&samples, "raid.active", "array", "md3"), 1.0);
        assert_eq!(count(&samples, "raid.sync_progress_percent"), 1);
    }

    #[test]
    fn every_resync_action_is_recognized() {
        for action in ["resync", "recovery", "reshape", "check"] {
            let text = format!(
                "Personalities : [raid1]\nmd0 : active raid1 sda[0] sdb[1]\n      10 blocks [2/2] [UU]\n      [===>................]  {action} = 17.5% (1/2) finish=1.0min speed=1K/sec\n\nunused devices: <none>\n"
            );
            let parsed = parse(&text);
            assert_eq!(parsed.arrays[0].sync, Some((action, 17.5)), "{action}");
        }
    }

    #[test]
    fn a_host_without_arrays_reports_nothing_and_is_available() {
        let samples = collect("Personalities : \nunused devices: <none>\n");
        assert_eq!(samples, []);
    }

    #[test]
    fn the_state_and_the_members_are_read_from_the_header() {
        let parsed = parse(DEGRADED);
        let states: Vec<State> = parsed.arrays.iter().map(|array| array.state).collect();
        assert_eq!(
            states,
            [
                State::Active,
                State::Active,
                State::Inactive,
                State::Active,
                State::Active,
                State::Broken
            ]
        );
        assert_eq!(parsed.arrays[1].failed, 1);
        assert_eq!(parsed.arrays[5].failed, 2);
    }

    #[test]
    fn a_file_that_is_not_an_mdstat_is_a_parse_error() {
        for text in ["", "garbage\n", "md0 : active raid1 sda[0]\n", "\u{0}\u{0}"] {
            let error = parse_mdstat(Path::new("/proc/mdstat"), text).unwrap_err();
            assert!(!error.is_unavailable(), "{text:?}");
        }
    }

    #[test]
    fn entries_that_cannot_be_read_degrade_the_collector_and_the_rest_is_kept() {
        let text = "Personalities : [raid1]\nmd0 : weird raid1 sda[0]\n      1 blocks [2/2] [UU]\n\nmd1 : active raid1 sdb[0] sdc[1]\n      1 blocks [2/2] [UU]\n\nbad name : active raid1\n      1 blocks\n\nunused devices: <none>\n";
        let host = FakeHost::new();
        host.proc("mdstat", text);
        let context = host.context(0);
        let samples = RaidCollector::new().collect(&context).unwrap();
        assert_eq!(count(&samples, "raid.active"), 1);
        let reasons = degradations(&context);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons[0].code, ReasonCode::Malformed);
    }

    #[test]
    fn at_most_sixty_four_arrays_are_reported_and_the_cut_is_said() {
        let mut text = String::from("Personalities : [raid1]\n");
        for index in 0..70 {
            write!(text, "md{index} : active raid1 sda[0] sdb[1]\n      1 blocks [2/2] [UU]\n\n")
                .unwrap();
        }
        text.push_str("unused devices: <none>\n");
        let host = FakeHost::new();
        host.proc("mdstat", &text);
        let context = host.context(0);
        let samples = RaidCollector::new().collect(&context).unwrap();
        assert_eq!(count(&samples, "raid.active"), 64);
        assert_eq!(degradations(&context)[0].code, ReasonCode::Limited);
    }

    #[test]
    fn a_progress_beyond_one_hundred_is_capped_and_an_unreadable_one_is_ignored() {
        let over = "Personalities : [raid1]\nmd0 : active raid1 sda[0] sdb[1]\n      1 blocks [2/2] [UU]\n      recovery = 250.0% (1/2)\n";
        assert_eq!(parse(over).arrays[0].sync, Some(("recovery", 100.0)));
        let bad = over.replace("250.0%", "lots%");
        assert_eq!(parse(&bad).arrays[0].sync, None);
        let negative = over.replace("250.0%", "-3.0%");
        assert_eq!(parse(&negative).arrays[0].sync, None);
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        let error = RaidCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }

    #[test]
    fn the_collector_is_named_for_the_registry() {
        assert_eq!(RaidCollector::new().name(), "raid");
    }
}
