#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::Path;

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

pub fn populate(root: &Path, round: u64) {
    populate_system(root, round);
    populate_io(root, round);
    populate_cgroup_and_process(root, round);
}
