#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;

use sysora_collectors::{
    CollectorsSettings, GitRepository, GitSettings, HttpChecksSettings, HttpEndpoint,
    JournalSettings, OptionalKind, SystemdUnitsSettings,
};
use sysora_dbus::fake::{FakeBus, FakeUnit};

pub fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn populate_system(root: &Path, round: u64) {
    let faults = 100 + 500 * round;
    write(
        root,
        "proc/meminfo",
        "MemTotal: 16384000 kB\nMemAvailable: 8192000 kB\nSwapTotal: 2097152 kB\nSwapFree: 1572864 kB\n\
         Dirty: 400 kB\nWriteback: 20 kB\nSlab: 500000 kB\nSReclaimable: 300000 kB\n\
         SUnreclaim: 200000 kB\nPageTables: 40000 kB\nCommitLimit: 8192000 kB\n\
         Committed_AS: 12288000 kB\nHardwareCorrupted: 0 kB\n",
    );
    let scanned = 10_000 * (round + 1);
    write(
        root,
        "proc/vmstat",
        &format!(
            "pgmajfault {faults}\npswpin {faults}\npswpout {faults}\nallocstall_normal {faults}\noom_kill {round}\n\
             pgscan_kswapd {scanned}\npgscan_direct {scanned}\npgsteal_kswapd {}\npgsteal_direct {}\n\
             workingset_refault_anon {}\nworkingset_refault_file {}\ncompact_stall {}\n",
            scanned / 2,
            scanned / 4,
            100 * round,
            200 * round,
            3 * round
        ),
    );
    let pressure = "some avg10=1.00 avg60=0.50 avg300=0.10 total=1\nfull avg10=0.50 avg60=0.20 avg300=0.05 total=1\n";
    for resource in ["cpu", "memory", "io"] {
        write(root, &format!("proc/pressure/{resource}"), pressure);
    }
    write(root, "proc/loadavg", "1.00 0.50 0.25 3/400 1234\n");
    write(root, "proc/sys/kernel/random/boot_id", "0f0f0f0f-0000-4000-8000-000000000000\n");
    write(root, "dev/kmsg", "");
    write(root, "srv/app/.git/HEAD", "ref: refs/heads/main\n");
    write(
        root,
        "srv/app/.git/logs/HEAD",
        "1111111111111111111111111111111111111111 2222222222222222222222222222222222222222 A <a@example.com> 1 +0000\tcommit: x\n",
    );
    write(root, "sys/class/hwmon/hwmon0/name", "coretemp\n");
    write(root, "sys/class/hwmon/hwmon0/temp1_input", "45000\n");
    write(root, "sys/class/thermal/thermal_zone0/type", "acpitz\n");
    write(root, "sys/class/thermal/thermal_zone0/temp", "50000\n");
    write(root, "sys/devices/system/edac/mc/mc0/ce_count", &format!("{round}\n"));
    write(root, "sys/devices/system/edac/mc/mc0/ue_count", "0\n");
    write(root, "sys/devices/system/cpu/cpu0/thermal_throttle/core_throttle_count", "2\n");
    write(root, "sys/class/power_supply/BAT0/capacity", "90\n");
    write(root, "sys/class/power_supply/BAT0/online", "1\n");
    write(root, "sys/devices/system/cpu/online", "0-3\n");
    write(root, "proc/uptime", "5000.50 9000.00\n");
    write(
        root,
        "proc/stat",
        &format!(
            "cpu  {} 0 {} {} {} 0 0 {} 0 0\ncpu0 {} 0 {} {} 0 0 {} 0 0 0\ncpu1 {} 0 {} {} 5 0 0 0 0 0\n\
             ctxt {}\nprocs_running 2\nprocs_blocked 1\n",
            1000 + 400 * round,
            500 + 100 * round,
            8000 + 400 * round,
            100 + 50 * round,
            50 * round,
            100 + 300 * round,
            50 + 50 * round,
            400 + 100 * round,
            20 * round,
            200 + 100 * round,
            100 + 20 * round,
            800 + 300 * round,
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
            "8 0 sda {} 0 {} {} {} 0 {} {} 0 {} {} {} 0 {} {} {} {}\n",
            1000 + 100 * round,
            20_000 + 2000 * round,
            500 + 20 * round,
            2000 + 400 * round,
            80_000 + 8000 * round,
            1500 + 200 * round,
            900 + 1000 * round,
            2000 + 4000 * round,
            10 + 5 * round,
            1000 + 800 * round,
            20 + 10 * round,
            100 + 50 * round,
            200 + 150 * round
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
    write(
        root,
        "proc/mdstat",
        &format!(
            "Personalities : [raid1] [raid5]\nmd0 : active raid5 sdd1[3] sdc1[1] sdb2[0] sda2[2](F)\n      \
             3906762240 blocks super 1.2 level 5, 512k chunk, algorithm 2 [4/3] [UUU_]\n      \
             [>....................]  recovery = {}.5% (46143228/1953381120) finish=480.4min speed=66139K/sec\n\n\
             unused devices: <none>\n",
            2 + round
        ),
    );
    write(root, "sys/class/net/eth0/operstate", "up\n");
    write(
        root,
        "proc/net/snmp",
        &format!(
            "Tcp: RtoAlgorithm CurrEstab OutSegs RetransSegs InErrs OutRsts\n\
             Tcp: 1 42 {} {} {} {}\n\
             Udp: InErrors RcvbufErrors SndbufErrors\nUdp: {round} {round} {round}\n",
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
            "TcpExt: SyncookiesSent TCPOrigDataSent ListenOverflows ListenDrops TCPTimeouts TCPBacklogDrop TCPAbortOnMemory TCPMemoryPressures TCPRcvQDrop\n\
             TcpExt: 0 {} {round} {round} {round} {round} {round} {round} {round}\n\
             IpExt: InNoRoutes InCsumErrors\nIpExt: {round} {round}\n",
            50_000 + 9_900 * round
        ),
    );
}

fn populate_network_depth(root: &Path, round: u64) {
    write(
        root,
        "proc/net/softnet_stat",
        &format!(
            "{:08x} 00000000 {:08x} 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000003 00000000 00000000 00000000\n",
            100 * round,
            round
        ),
    );
    let socket = "   0: 0100007F:1F90 00000000:0000 0A 00000000:00000002 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0\n";
    write(
        root,
        "proc/net/tcp",
        &format!("  sl  local_address rem_address   st tx_queue rx_queue\n{socket}"),
    );
    write(
        root,
        "proc/net/udp",
        &format!("  sl  local_address rem_address   st tx_queue rx_queue\n{socket}"),
    );
    write(
        root,
        "proc/net/stat/nf_conntrack",
        &format!(
            "entries  clashres found new invalid ignore delete chainlength insert insert_failed drop early_drop icmp_error  expect_new expect_create expect_delete search_restart\n\
             00000064  00000000 00000000 00000000 {round:08x} 00000000 00000000 00000000 00000000 {round:08x} {round:08x} {round:08x} 00000000  00000000 00000000 00000000 00000000\n"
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
    write(root, &file("memory.events"), "high 3\nmax 7\noom_kill 1\n");
    write(root, &file("pids.events"), "max 2\n");
    write(
        root,
        &file("io.stat"),
        &format!(
            "8:0 rbytes={} wbytes={} rios=1 wios=1\n",
            1_000 + 4_000 * round,
            2_000 + 8_000 * round
        ),
    );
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

fn populate_processes(root: &Path, round: u64) {
    for (index, pid) in [100_u64, 101, 102].into_iter().enumerate() {
        let weight = u64::try_from(index).unwrap() + 1;
        let base = format!("proc/{pid}");
        write(
            root,
            &format!("{base}/stat"),
            &format!(
                "{pid} (worker) S 1 {pid} {pid} 0 -1 4194560 100 0 0 0 {} 20 0 0 20 0 {} 0 {} 1000000 {}\n",
                500 * weight * (round + 1),
                2 + weight,
                1_000 + pid,
                1_000 * weight + 400 * round * weight
            ),
        );
        write(root, &format!("{base}/cgroup"), "0::/system.slice/worker.service\n");
        write(
            root,
            &format!("{base}/io"),
            &format!(
                "rchar: 1\nwchar: 1\nsyscr: 1\nsyscw: 1\nread_bytes: {}\nwrite_bytes: {}\ncancelled_write_bytes: 0\n",
                10_000 * weight * (round + 1),
                5_000 * weight * (round + 1)
            ),
        );
        write(
            root,
            &format!("{base}/smaps_rollup"),
            &format!(
                "00400000-7ffd0000 ---p 00000000 00:00 0 [rollup]\nRss: 4000 kB\nPss: {} kB\n",
                900 * weight
            ),
        );
        for descriptor in 0..=index {
            write(root, &format!("{base}/fd/{descriptor}"), "");
        }
    }
    write(
        root,
        "proc/100/net/tcp",
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 9100 1 0000000000000000 100 0 0 10 0\n",
    );
    write(
        root,
        "proc/100/net/tcp6",
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
    );
    write(
        root,
        "proc/100/net/udp",
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
    );
    write(
        root,
        "proc/100/net/udp6",
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
    );
    write(root, "proc/100/mountinfo", "25 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n");
}

pub fn settings() -> CollectorsSettings {
    let mut settings = CollectorsSettings::default();
    settings.process.scan = true;
    settings.process.every = 1;
    settings.cgroup.discovery.enabled = true;
    settings.cgroup.discovery.every = 1;
    settings
}

pub fn populate(root: &Path, round: u64) {
    populate_system(root, round);
    populate_io(root, round);
    populate_network_depth(root, round);
    populate_cgroup_and_process(root, round);
    populate_processes(root, round);
}

pub fn start_bus(root: &Path) -> FakeBus {
    let units = vec![
        FakeUnit::service("ok.service", "active", "running"),
        FakeUnit::service("broken.service", "failed", "failed")
            .result("exit-code")
            .restarts(1)
            .entered_at(1_000_000),
        FakeUnit::service("loop.service", "activating", "auto-restart").restarts(3),
        FakeUnit::service("dbus.socket", "active", "listening"),
    ];
    FakeBus::systemd(&root.join("run/dbus/system_bus_socket"), units).unwrap()
}

const JOURNALCTL: &str = "#!/bin/sh
case \"$*\" in
  *--after-cursor=*)
    echo '{\"__CURSOR\":\"s=a;i=2\",\"PRIORITY\":\"3\",\"_SYSTEMD_UNIT\":\"ok.service\"}'
    echo '{\"__CURSOR\":\"s=a;i=3\",\"PRIORITY\":\"6\",\"_SYSTEMD_UNIT\":\"broken.service\",\"MESSAGE_ID\":\"d9b373ed55a64feb8242e02dbe79a49c\"}'
    ;;
  *) echo '{\"__CURSOR\":\"s=a;i=1\",\"PRIORITY\":\"6\"}' ;;
esac
";

pub fn start_journal(root: &Path) -> PathBuf {
    let program = root.join("bin/journalctl");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(&program, JOURNALCTL).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    program
}

pub fn everything() -> CollectorsSettings {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
        }
    });
    CollectorsSettings {
        optional: OptionalKind::ALL.into_iter().collect(),
        systemd_units: SystemdUnitsSettings { unit_names: true, ..SystemdUnitsSettings::default() },
        journal: JournalSettings {
            executables: vec![PathBuf::from("/nonexistent/journalctl")],
            unit_labels: true,
            ..JournalSettings::default()
        },
        http_checks: HttpChecksSettings {
            endpoints: vec![HttpEndpoint {
                name: "local".to_owned(),
                url: format!("http://127.0.0.1:{port}/health"),
                timeout: std::time::Duration::from_secs(2),
            }],
        },
        git: GitSettings {
            repositories: vec![GitRepository {
                name: "app".to_owned(),
                path: PathBuf::from("/srv/app"),
            }],
        },
        ..settings()
    }
}
