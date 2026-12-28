#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use sysora_fixtures::{FakeHost, FdTarget, ProcessSpec};
use sysora_probes::{
    ALLOWED_OPERATIONS, CgroupRef, CostClass, Family, HostFs, ProbeState, ProcessRef, Request,
    RiskClass, Runner, Top,
};
use sysora_telemetry::Timestamp;

fn runner(host: &FakeHost, logs: Vec<std::path::PathBuf>) -> Runner {
    Runner::new(HostFs::new(host.paths()), logs)
}

fn at() -> Timestamp {
    Timestamp::from_unix_millis(1_000)
}

fn process(host: &mut FakeHost, pid: u32) -> ProcessRef {
    let mut spec = ProcessSpec::new(pid, 1, "worker");
    spec.rss_pages = 500;
    spec.pss_kib = Some(1_000);
    spec.read_bytes = Some(4_096);
    spec.write_bytes = Some(8_192);
    spec.fds = vec![
        FdTarget::Socket(77),
        FdTarget::File("/var/data/a.db".to_owned()),
        FdTarget::File("/var/data/a.db".to_owned()),
        FdTarget::Pipe(5),
    ];
    spec.stack = Some("[<0>] do_epoll_wait+0x1/0x2\n".to_owned());
    spec.write(host).unwrap();
    ProcessRef { pid, start: spec.start_ticks }
}

fn snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, path: &Path, out: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(path).unwrap().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(base).unwrap().display().to_string();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                out.insert(name, "dir".to_owned());
                walk(base, &path, out);
            } else if meta.file_type().is_symlink() {
                out.insert(name, format!("link {}", fs::read_link(&path).unwrap().display()));
            } else {
                out.insert(name, fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn process_probes_read_what_the_kernel_files_say_and_cite_them() {
    let mut host = FakeHost::new().unwrap();
    let target = process(&mut host, 300);
    let runner = runner(&host, Vec::new());
    let status = runner.run(&Request::Status { target }, at());
    assert_eq!(status.state, ProbeState::Observed);
    assert_eq!(status.value["name"], "worker");
    assert_eq!(status.provenance.sources, ["/proc/300/status"]);
    assert_eq!(status.provenance.entity.as_deref(), Some("process:300:1300"));
    let io = runner.run(&Request::Io { target }, at());
    assert_eq!(io.value["read_bytes"], 4_096);
    let smaps = runner.run(&Request::SmapsRollup { target }, at());
    assert_eq!(smaps.value["pss_bytes"], 1_000 * 1_024);
    let fds = runner.run(&Request::FdSummary { target }, at());
    assert_eq!(fds.value["total"], 4);
    assert_eq!(fds.value["sockets"], 1);
    assert_eq!(fds.value["top_files"][0][0], "/var/data/a.db");
    assert_eq!(fds.value["top_files"][0][1], 2);
    let limits = runner.run(&Request::Limits { target }, at());
    assert_eq!(limits.state, ProbeState::Observed);
    assert_eq!(limits.value["open_files_soft"]["value"], 1_024);
    let stack = runner.run(&Request::Stack { target }, at());
    assert_eq!(stack.value["frames"][0], "[<0>] do_epoll_wait+0x1/0x2");
}

#[test]
fn a_reused_pid_is_raced_and_a_missing_one_is_absent() {
    let mut host = FakeHost::new().unwrap();
    let target = process(&mut host, 300);
    let runner = runner(&host, Vec::new());
    let stale = ProcessRef { pid: 300, start: target.start + 1 };
    let raced = runner.run(&Request::Io { target: stale }, at());
    assert_eq!(raced.state, ProbeState::Raced);
    assert!(raced.value.is_null());
    let gone = runner.run(&Request::Io { target: ProcessRef { pid: 9_999, start: 1 } }, at());
    assert_eq!(gone.state, ProbeState::Absent);
}

#[test]
fn a_file_the_kernel_refuses_is_denied_and_never_a_zero() {
    let mut host = FakeHost::new().unwrap();
    let target = process(&mut host, 300);
    host.deny("proc/300/io").unwrap();
    let runner = runner(&host, Vec::new());
    let result = runner.run(&Request::Io { target }, at());
    if host.denial_is_effective() {
        assert_eq!(result.state, ProbeState::Denied);
        assert!(result.value.is_null());
    }
}

#[test]
fn a_probe_whose_output_would_exceed_its_bound_says_truncated() {
    let mut host = FakeHost::new().unwrap();
    let mut spec = ProcessSpec::new(301, 1, "many");
    spec.fds = (0..2_000).map(|n| FdTarget::File(format!("/var/data/f{n}"))).collect();
    spec.write(&mut host).unwrap();
    let target = ProcessRef { pid: 301, start: spec.start_ticks };
    let result = runner(&host, Vec::new()).run(&Request::FdSummary { target }, at());
    assert_eq!(result.state, ProbeState::Truncated);
    assert!(result.output_bytes <= 8_192);
    assert_eq!(result.value["total"], 2_000);
}

#[test]
fn cgroup_and_host_probes_report_the_values_that_were_written() {
    let host = FakeHost::new().unwrap();
    let mut host = host;
    let base = "sys/fs/cgroup/system.slice/a.service";
    host.write(format!("{base}/memory.current"), "900\n").unwrap();
    host.write(format!("{base}/memory.max"), "1000\n").unwrap();
    host.write(format!("{base}/memory.events"), "high 0\nmax 9\noom_kill 2\n").unwrap();
    host.write(format!("{base}/pids.max"), "max\n").unwrap();
    host.write(
        format!("{base}/memory.pressure"),
        "some avg10=40.00 avg60=0 avg300=0 total=1\nfull avg10=30.00 avg60=0 avg300=0 total=1\n",
    )
    .unwrap();
    host.write("proc/meminfo", "MemTotal: 1000 kB\nMemAvailable: 100 kB\n").unwrap();
    host.write("proc/loadavg", "9.00 5.00 2.00 7/300 99\n").unwrap();
    host.write("sys/devices/system/cpu/online", "0-3\n").unwrap();
    host.write("proc/diskstats", "8 0 sda 1 0 1 1 1 0 1 1 6 500 1 0 0 0 0 0 0\n").unwrap();
    let runner = runner(&host, Vec::new());
    let cgroup = runner.run(
        &Request::CgroupStats { cgroup: CgroupRef::new("/system.slice/a.service").unwrap() },
        at(),
    );
    assert_eq!(cgroup.value["memory_current"], 900);
    assert_eq!(cgroup.value["memory_max"], 1_000);
    assert!(cgroup.value["pids_max"].is_null());
    assert_eq!(cgroup.value["memory_oom_kills"], 2);
    assert_eq!(cgroup.value["memory_pressure"]["some_avg10"], 40.0);
    let limits = runner.run(&Request::HostLimits, at());
    assert_eq!(limits.value["cpus"], 4);
    assert_eq!(limits.value["runnable"], 7);
    let memory = runner.run(&Request::HostMemory, at());
    assert_eq!(memory.value["available_bytes"], 100 * 1_024);
    let disks = runner.run(&Request::DiskActivity, at());
    assert_eq!(disks.value["devices"][0]["in_flight"], 6);
    assert_eq!(runner.run(&Request::HostPressure, at()).state, ProbeState::Absent);
}

#[test]
fn a_cgroup_reference_cannot_leave_the_cgroup_tree() {
    assert!(CgroupRef::new("../etc").is_none());
    assert!(CgroupRef::new("a/../b").is_none());
    assert!(CgroupRef::new("a\0b").is_none());
    assert_eq!(CgroupRef::new("/a/b").unwrap().path(), "a/b");
}

#[test]
fn log_tails_come_only_from_configured_sources_and_are_cleaned() {
    let mut host = FakeHost::new().unwrap();
    let mut text: String = (0..100).map(|n| "line ".to_owned() + &n.to_string() + "\n").collect();
    text.push_str("bad \u{1b}[31mred\n");
    host.write("var/log/app.log", text).unwrap();
    let runner = runner(&host, vec!["/var/log/app.log".into(), "relative.log".into()]);
    assert_eq!(runner.log_sources(), 1);
    let tail = runner.run(&Request::LogTail { source: 0 }, at());
    assert_eq!(tail.state, ProbeState::Observed);
    let lines = tail.value["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 20);
    assert_eq!(lines[19], "bad ?[31mred");
    assert_eq!(runner.run(&Request::LogTail { source: 1 }, at()).state, ProbeState::Absent);
}

#[test]
fn top_entities_and_socket_owners_rank_and_find_processes() {
    let mut host = FakeHost::new().unwrap();
    for (pid, rss) in [(400_u32, 10_u64), (401, 900), (402, 50)] {
        let mut spec = ProcessSpec::new(pid, 1, "p");
        spec.rss_pages = rss;
        if pid == 402 {
            spec.fds = vec![FdTarget::Socket(4_242)];
        }
        spec.write(&mut host).unwrap();
    }
    let runner = runner(&host, Vec::new());
    let top =
        runner.run(&Request::TopEntities { top: Top { family: Family::Memory, limit: 2 } }, at());
    assert_eq!(top.value[0]["pid"], 401);
    assert_eq!(top.value.as_array().unwrap().len(), 2);
    let owners = runner.run(&Request::SocketOwners { inode: 4_242 }, at());
    assert_eq!(owners.value["owners"][0], 402);
}

#[test]
fn every_probe_declares_a_bounded_budget_and_a_read_only_risk_class() {
    let specs = Runner::catalog();
    assert_eq!(specs.len(), 16);
    for spec in &specs {
        assert!(spec.time_budget.as_millis() <= 250, "{}", spec.name);
        assert!(spec.max_output_bytes <= 16_384, "{}", spec.name);
        assert!(matches!(spec.risk, RiskClass::ReadOnly | RiskClass::ReadOnlySensitive));
    }
    let expensive: Vec<&str> =
        specs.iter().filter(|s| s.cost == CostClass::C3).map(|s| s.name).collect();
    assert_eq!(expensive, ["smaps_rollup", "socket_owners"]);
}

#[test]
fn running_every_probe_changes_nothing_on_the_host_and_uses_only_allowed_operations() {
    let mut host = FakeHost::new().unwrap();
    let target = process(&mut host, 300);
    host.write("var/log/app.log", "x\n").unwrap();
    host.write("proc/loadavg", "1 1 1 1/1 1\n").unwrap();
    let before = snapshot(host.root());
    let runner = runner(&host, vec!["/var/log/app.log".into()]);
    let requests = [
        Request::Status { target },
        Request::Io { target },
        Request::Limits { target },
        Request::FdSummary { target },
        Request::SmapsRollup { target },
        Request::Stack { target },
        Request::Mountinfo { target },
        Request::CgroupStats { cgroup: CgroupRef::new("").unwrap() },
        Request::SocketOwners { inode: 1 },
        Request::TopEntities { top: Top { family: Family::Cpu, limit: 3 } },
        Request::Filesystem { mount: "/".to_owned() },
        Request::LogTail { source: 0 },
        Request::HostPressure,
        Request::HostMemory,
        Request::HostLimits,
        Request::DiskActivity,
    ];
    for request in &requests {
        let _ = runner.run(request, at());
    }
    assert_eq!(snapshot(host.root()), before);
    let used = runner.fs().operations();
    assert_ne!(used.len(), 0);
    assert!(used.iter().all(|operation| ALLOWED_OPERATIONS.contains(&operation.name())));
}

#[test]
fn requests_round_trip_through_json() {
    let request = Request::Status { target: ProcessRef { pid: 1, start: 2 } };
    let text = serde_json::to_string(&request).unwrap();
    assert_eq!(text, r#"{"probe":"status","target":{"pid":1,"start":2}}"#);
    assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), request);
}
