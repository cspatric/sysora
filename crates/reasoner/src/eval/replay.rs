use sysora_cognition::Scope;
use sysora_probes::CgroupRef;

use super::lab::Finding;
use super::trace::Recording;
use crate::snapshot::{CgroupSnapshot, HostSnapshot, basis_points};

#[derive(Clone, Debug)]
pub struct Replay {
    pub snapshot: HostSnapshot,
    pub scope: Scope,
    pub at: i64,
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(value: f64) -> Option<u64> {
    (value.is_finite() && value >= 0.0).then(|| value.round() as u64)
}

fn kibibytes(bytes: f64) -> Option<u64> {
    whole(bytes).map(|bytes| bytes / 1024)
}

fn pressure(recording: &Recording, resource: &str, at: i64) -> Option<f64> {
    recording.value("pressure.some_avg10", &[("resource", resource)], at)
}

fn cgroup_pressure(recording: &Recording, cgroup: &str, resource: &str, at: i64) -> Option<f64> {
    recording.value("cgroup.pressure_some_avg10", &[("cgroup", cgroup), ("resource", resource)], at)
}

fn group(recording: &Recording, cgroup: &str, at: i64) -> CgroupSnapshot {
    let count = |metric: &str| recording.value(metric, &[("cgroup", cgroup)], at).and_then(whole);
    CgroupSnapshot {
        memory_current: count("cgroup.memory_current_bytes"),
        memory_max: count("cgroup.memory_limit_bytes"),
        memory_max_events: count("cgroup.memory_limit_hits_total"),
        oom_kills: count("cgroup.memory_oom_kills_total"),
        memory_pressure: cgroup_pressure(recording, cgroup, "memory", at),
        cpu_pressure: cgroup_pressure(recording, cgroup, "cpu", at),
        io_pressure: cgroup_pressure(recording, cgroup, "io", at),
        throttled_periods: None,
        periods: None,
        pids_current: count("cgroup.pids_current"),
        pids_max: count("cgroup.pids_limit"),
    }
}

pub fn replay_host(recording: &Recording, finding: &Finding) -> Replay {
    let at = finding.at;
    let cgroup = finding.labels.get("cgroup").filter(|path| CgroupRef::new(path).is_some());
    let mount = finding.labels.get("mount");
    let mut snapshot = HostSnapshot {
        memory_total_kib: recording.value("mem.total_bytes", &[], at).and_then(kibibytes),
        memory_available_kib: recording.value("mem.available_bytes", &[], at).and_then(kibibytes),
        cpu_pressure: pressure(recording, "cpu", at),
        memory_pressure: pressure(recording, "memory", at),
        io_pressure: pressure(recording, "io", at),
        runnable: recording.value("cpu.procs_running", &[], at).and_then(whole),
        cpus: recording
            .value("cpu.cores", &[], at)
            .and_then(whole)
            .and_then(|cores| u32::try_from(cores).ok()),
        in_flight: recording.sum("disk.queue_depth", &[], at).and_then(whole),
        conntrack: recording
            .value("kernel.conntrack_percent", &[], at)
            .map(|percent| (u64::from(basis_points(percent)), 10_000)),
        ..HostSnapshot::default()
    };
    if let Some(path) = cgroup {
        snapshot.cgroup_path = Some(path.clone());
        snapshot.cgroup = group(recording, path, at);
    }
    if let Some(mount) = mount {
        let labels = [("mount", mount.as_str())];
        snapshot.used_basis_points =
            recording.value("fs.used_percent", &labels, at).map(basis_points);
        snapshot.inodes_used_basis_points =
            recording.value("fs.inodes_used_percent", &labels, at).map(basis_points);
    }
    let scope = Scope {
        process: None,
        cgroup: cgroup.and_then(|path| CgroupRef::new(path)),
        mounts: mount.map(|mount| vec![mount.clone()]).unwrap_or_default(),
    };
    Replay { snapshot, scope, at }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::replay_host;
    use crate::eval::lab::Finding;
    use crate::eval::trace::Recording;

    const TRACE: &str = concat!(
        "{\"trace\":\"series\",\"id\":0,\"metric\":\"mem.total_bytes\",\"labels\":{}}\n",
        "{\"trace\":\"series\",\"id\":1,\"metric\":\"mem.available_bytes\",\"labels\":{}}\n",
        "{\"trace\":\"series\",\"id\":2,\"metric\":\"cpu.procs_running\",\"labels\":{}}\n",
        "{\"trace\":\"series\",\"id\":3,\"metric\":\"cpu.cores\",\"labels\":{}}\n",
        "{\"trace\":\"series\",\"id\":4,\"metric\":\"pressure.some_avg10\",\"labels\":{\"resource\":\"cpu\"}}\n",
        "{\"trace\":\"series\",\"id\":5,\"metric\":\"cgroup.memory_current_bytes\",\"labels\":{\"cgroup\":\"app/svc\"}}\n",
        "{\"trace\":\"series\",\"id\":6,\"metric\":\"cgroup.memory_limit_bytes\",\"labels\":{\"cgroup\":\"app/svc\"}}\n",
        "{\"trace\":\"series\",\"id\":7,\"metric\":\"fs.used_percent\",\"labels\":{\"mount\":\"/data\"}}\n",
        "{\"trace\":\"series\",\"id\":8,\"metric\":\"fs.used_percent\",\"labels\":{\"mount\":\"/\"}}\n",
        "{\"trace\":\"tick\",\"at\":1000,\"values\":[[0,8589934592.0],[1,1073741824.0],[2,9.0],[3,4.0],[4,61.5],[5,900.0],[6,1000.0],[7,97.5],[8,10.0]]}\n",
    );

    fn finding(labels: &[(&str, &str)]) -> Finding {
        Finding {
            at: 1_200,
            rule: "r".to_owned(),
            domain: "d".to_owned(),
            metric: "m".to_owned(),
            labels: labels
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn the_host_is_rebuilt_from_what_the_series_recorded_and_nothing_else() {
        let recording = Recording::parse(TRACE.as_bytes()).unwrap();
        let replay =
            replay_host(&recording, &finding(&[("cgroup", "app/svc"), ("mount", "/data")]));
        let snapshot = &replay.snapshot;
        assert_eq!(snapshot.memory_total_kib, Some(8_388_608));
        assert_eq!(snapshot.memory_available_kib, Some(1_048_576));
        assert_eq!(snapshot.runnable, Some(9));
        assert_eq!(snapshot.cpus, Some(4));
        assert_eq!(snapshot.cpu_pressure, Some(61.5));
        assert_eq!(snapshot.memory_pressure, None);
        assert_eq!(snapshot.io_pressure, None);
        assert_eq!(snapshot.in_flight, None);
        assert_eq!(snapshot.conntrack, None);
        assert_eq!(snapshot.file_handles, None);
        assert_eq!(snapshot.used_basis_points, Some(9_750));
        assert_eq!(snapshot.inodes_used_basis_points, None);
        assert_eq!(snapshot.cgroup_path.as_deref(), Some("app/svc"));
        assert_eq!(snapshot.cgroup.memory_current, Some(900));
        assert_eq!(snapshot.cgroup.memory_max, Some(1_000));
        assert_eq!(snapshot.cgroup.oom_kills, None);
        assert_eq!(snapshot.cgroup.throttled_periods, None);
        assert_eq!(replay.scope.mounts, ["/data"]);
        assert_eq!(
            replay.scope.cgroup.as_ref().map(sysora_probes::CgroupRef::path),
            Some("app/svc")
        );
    }

    #[test]
    fn a_finding_without_labels_gives_a_host_wide_scope_and_no_group_or_filesystem() {
        let recording = Recording::parse(TRACE.as_bytes()).unwrap();
        let replay = replay_host(&recording, &finding(&[]));
        assert!(replay.scope.cgroup.is_none());
        assert_eq!(replay.scope.mounts.len(), 0);
        assert_eq!(replay.snapshot.cgroup_path, None);
        assert_eq!(replay.snapshot.used_basis_points, None);
        assert_eq!(replay.snapshot.runnable, Some(9));
    }

    #[test]
    fn an_unusable_group_path_is_not_followed() {
        let recording = Recording::parse(TRACE.as_bytes()).unwrap();
        let replay = replay_host(&recording, &finding(&[("cgroup", "../../etc")]));
        assert!(replay.scope.cgroup.is_none());
        assert_eq!(replay.snapshot.cgroup_path, None);
    }
}
