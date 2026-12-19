#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use sysora_collectors::CollectorsSettings;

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
        &format!("TcpExt: SyncookiesSent TCPOrigDataSent\nTcpExt: 0 {}\n", 50_000 + 9_900 * round),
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
    populate_cgroup_and_process(root, round);
    populate_processes(root, round);
}
