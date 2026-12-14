use std::collections::BTreeSet;
use std::time::Duration;

use sysora_collectors::{CollectorHealth, CollectorsSettings, catalog};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

#[cfg(test)]
mod fixture {
    use std::fs;
    use std::path::Path;

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn populate_system(root: &Path, round: u64) {
        let faults = 100 + 500 * round;
        write(
            root,
            "proc/meminfo",
            "MemTotal: 16384000 kB\nMemAvailable: 8192000 kB\nSwapTotal: 2097152 kB\nSwapFree: 1572864 kB\n",
        );
        write(
            root,
            "proc/vmstat",
            &format!(
                "pgmajfault {faults}\npswpin {faults}\npswpout {faults}\nallocstall_normal {faults}\noom_kill {round}\n"
            ),
        );
        let pressure = "some avg10=1.00 avg60=0.50 avg300=0.10 total=1\nfull avg10=0.50 avg60=0.20 avg300=0.05 total=1\n";
        for resource in ["cpu", "memory", "io"] {
            write(root, &format!("proc/pressure/{resource}"), pressure);
        }
        write(root, "proc/loadavg", "1.00 0.50 0.25 3/400 1234\n");
        write(root, "sys/devices/system/cpu/online", "0-3\n");
        write(root, "proc/uptime", "5000.50 9000.00\n");
        write(
            root,
            "proc/stat",
            &format!(
                "cpu  {} 0 {} {} {} 0 0 {} 0 0\ncpu0 1 0 1 1 0 0 0 0 0 0\ncpu1 1 0 1 1 0 0 0 0 0 0\n\
                 ctxt {}\nprocs_running 2\nprocs_blocked 1\n",
                1000 + 400 * round,
                500 + 100 * round,
                8000 + 400 * round,
                100 + 50 * round,
                50 * round,
                1000 + 2000 * round
            ),
        );
        write(root, "proc/sys/fs/file-nr", "1000\t0\t4000\n");
        write(root, "proc/sys/net/netfilter/nf_conntrack_count", "250\n");
        write(root, "proc/sys/net/netfilter/nf_conntrack_max", "1000\n");
        write(root, "proc/sys/kernel/pid_max", "4194304\n");
        write(root, "proc/sys/kernel/threads-max", "100000\n");
    }

    fn populate_io(root: &Path, round: u64) {
        write(root, "proc/self/mounts", "/dev/sda1 / ext4 rw 0 0\n");
        fs::create_dir_all(root.join("sys/block/sda")).unwrap();
        write(
            root,
            "proc/diskstats",
            &format!(
                "8 0 sda {} 0 {} {} {} 0 {} {} 0 {} {} 0 0 0 0 0 0\n",
                1000 + 100 * round,
                20_000 + 2000 * round,
                500 + 20 * round,
                2000 + 400 * round,
                80_000 + 8000 * round,
                1500 + 200 * round,
                900 + 1000 * round,
                2000 + 4000 * round
            ),
        );
        write(
            root,
            "proc/net/dev",
            &format!(
                "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n\
                 eth0: {} {} {} {} 0 0 0 0 {} {} {} {} 0 0 0 0\n",
                1000 + 1000 * round,
                10 + 10 * round,
                round,
                round,
                2000 + 2000 * round,
                20 + 20 * round,
                round,
                round
            ),
        );
        write(root, "sys/class/net/eth0/operstate", "up\n");
        write(
            root,
            "proc/net/snmp",
            &format!(
                "Tcp: RtoAlgorithm CurrEstab OutSegs RetransSegs InErrs OutRsts\n\
                 Tcp: 1 42 {} {} {} {}\n",
                90_000 + 10_000 * round,
                900 + 100 * round,
                5 + 10 * round,
                6 + 20 * round
            ),
        );
        write(
            root,
            "proc/net/netstat",
            &format!(
                "TcpExt: SyncookiesSent TCPOrigDataSent\nTcpExt: 0 {}\n",
                50_000 + 9_900 * round
            ),
        );
    }

    fn populate_cgroup_and_process(root: &Path, round: u64) {
        write(root, "sys/fs/cgroup/cgroup.controllers", "cpu memory pids\n");
        write(root, "proc/self/cgroup", "0::/system.slice/agent.service\n");
        let scope = "sys/fs/cgroup/system.slice/agent.service";
        let file = |name: &str| format!("{scope}/{name}");
        write(root, &file("memory.current"), "1073741824\n");
        write(root, &file("memory.max"), "2147483648\n");
        write(root, &file("memory.stat"), "inactive_file 273741824\n");
        write(root, &file("memory.events"), "max 7\noom_kill 1\n");
        write(
            root,
            &file("cpu.stat"),
            &format!(
                "usage_usec {}\nnr_periods {}\nnr_throttled {}\n",
                10_000_000 * (round + 1),
                100 * (round + 1),
                10 + 5 * round
            ),
        );
        write(root, &file("cpu.max"), "50000 100000\n");
        write(root, &file("pids.current"), "25\n");
        write(root, &file("pids.max"), "100\n");
        write(
            root,
            &file("memory.pressure"),
            "some avg10=1.00 avg60=0.50 avg300=0.10 total=1\nfull avg10=0.25 avg60=0.10 avg300=0.05 total=1\n",
        );
        write(root, "proc/self/statm", "5000 1000 200 50 0 800 0\n");
        write(
            root,
            "proc/self/stat",
            &format!(
                "1234 (agent) S 1 1234 1234 0 -1 4194560 500 0 0 0 {} 50 0 0 20 0 8 0 100\n",
                100 + 500 * round
            ),
        );
        write(root, "proc/self/status", "Name:\tagent\nThreads:\t6\n");
        write(root, "proc/self/fd/0", "");
    }

    pub(super) fn populate(root: &Path, round: u64) {
        populate_system(root, round);
        populate_io(root, round);
        populate_cgroup_and_process(root, round);
    }
}

#[test]
fn every_collector_runs_against_a_complete_host_and_the_catalog_is_exact() {
    let dir = tempfile::tempdir().unwrap();
    let paths = HostPaths::under(dir.path());
    let mut collectors = CollectorsSettings::default().build();
    let mut emitted = BTreeSet::new();
    for round in 0..2 {
        fixture::populate(dir.path(), round);
        let at = Timestamp::from_unix_millis(round * 10_000);
        let elapsed = Duration::from_secs(round * 10);
        let report = collectors.collect_with_elapsed(&paths, at, elapsed);
        assert!(report.failures.is_empty(), "round {round}: {:?}", report.failures);
        assert!(report.samples.iter().all(|sample| sample.value.is_finite()));
        assert!(report.samples.iter().all(|sample| sample.at == at));
        emitted.extend(report.samples.iter().map(|sample| sample.metric.name().to_owned()));
    }
    for status in collectors.status() {
        assert_eq!(status.health, CollectorHealth::Healthy, "{}", status.name);
        assert!(status.last_samples > 0, "{}", status.name);
    }
    let known: BTreeSet<String> = catalog().iter().map(|metric| metric.name().to_owned()).collect();
    let unknown: Vec<&String> = emitted.difference(&known).collect();
    assert!(unknown.is_empty(), "emitted but not in the catalog: {unknown:?}");
    let optional = BTreeSet::from(["fs.inodes_used_percent".to_owned()]);
    let silent: Vec<&String> =
        known.difference(&emitted).filter(|name| !optional.contains(*name)).collect();
    assert!(silent.is_empty(), "in the catalog but never emitted: {silent:?}");
}

#[test]
fn an_empty_host_makes_every_collector_unavailable_without_samples() {
    let dir = tempfile::tempdir().unwrap();
    let paths = HostPaths::under(dir.path());
    let mut collectors = CollectorsSettings::default().build();
    let report = collectors.collect(&paths, Timestamp::EPOCH);
    assert_eq!(report.samples, Vec::new());
    assert_eq!(report.failures.len(), collectors.len());
    assert!(report.failures.iter().all(|failure| failure.unavailable));
    assert!(collectors.status().iter().all(|status| status.health == CollectorHealth::Unavailable));
}
