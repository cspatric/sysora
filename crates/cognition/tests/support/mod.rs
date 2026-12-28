#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::path::Path;

use sysora_cognition::{Mechanism, Scope};
use sysora_fixtures::{FakeHost, FdTarget, ProcessSpec, Rng};
use sysora_graph::Unavailable;
use sysora_probes::{CgroupRef, HostFs, ProcessRef, Runner, Usage, UsageSource};

pub const CGROUP: &str = "system.slice/app.service";
pub const MOUNT: &str = "/data";

#[derive(Debug)]
pub struct FixedUsage(pub Usage);

impl UsageSource for FixedUsage {
    fn usage(&self, _: &Path) -> Result<Usage, Unavailable> {
        Ok(self.0)
    }
}

pub struct World {
    pub host: FakeHost,
    pub truth: Mechanism,
    pub scope: Scope,
    pub usage: Usage,
}

impl World {
    pub fn runner(&self) -> Runner {
        let fs = HostFs::with_usage(self.host.paths(), Box::new(FixedUsage(self.usage)));
        Runner::new(fs, Vec::new())
    }
}

pub const KINDS: [Mechanism; 12] = Mechanism::ALL;

fn pressure(some: f64) -> String {
    format!(
        "some avg10={some:.2} avg60=0.00 avg300=0.00 total=1\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=1\n"
    )
}

struct Knobs {
    mem_current: u64,
    mem_events: u64,
    mem_pressure: f64,
    host_avail_kib: u64,
    host_mem_pressure: f64,
    runnable: u64,
    host_cpu_pressure: f64,
    throttled: u64,
    cg_cpu_pressure: f64,
    in_flight: u64,
    host_io_pressure: f64,
    cg_io_pressure: f64,
    fds: usize,
    pids: u64,
    fs_used: f64,
    inode_used: f64,
    conntrack: u64,
}

impl Knobs {
    fn healthy(rng: &mut Rng) -> Self {
        let noise = |rng: &mut Rng, high: f64| {
            if rng.chance(0.25) { 10.0 + rng.unit() * 5.0 } else { rng.unit() * high }
        };
        Self {
            mem_current: 300_000_000 + rng.range(0, 100_000_000),
            mem_events: 0,
            mem_pressure: noise(rng, 3.0),
            host_avail_kib: 600_000 + rng.range(0, 100_000),
            host_mem_pressure: noise(rng, 3.0),
            runnable: rng.range(0, 3),
            host_cpu_pressure: noise(rng, 3.0),
            throttled: rng.range(0, 40),
            cg_cpu_pressure: noise(rng, 3.0),
            in_flight: rng.range(0, 3),
            host_io_pressure: noise(rng, 3.0),
            cg_io_pressure: noise(rng, 3.0),
            fds: 40 + usize::try_from(rng.range(0, 60)).unwrap(),
            pids: 10 + rng.range(0, 30),
            fs_used: 40.0 + rng.unit() * 20.0,
            inode_used: 10.0 + rng.unit() * 20.0,
            conntrack: 100 + rng.range(0, 1_000),
        }
    }

    fn fault(&mut self, kind: Mechanism, rng: &mut Rng) {
        let hit = |rng: &mut Rng| !rng.chance(0.12);
        match kind {
            Mechanism::MemoryCgroupLimit => {
                self.mem_current = 960_000_000 + rng.range(0, 30_000_000);
                if hit(rng) {
                    self.mem_events = 1 + rng.range(0, 50);
                }
                if hit(rng) {
                    self.mem_pressure = 20.0 + rng.unit() * 30.0;
                }
            }
            Mechanism::MemoryGlobalReclaim => {
                self.host_avail_kib = 20_000 + rng.range(0, 30_000);
                if hit(rng) {
                    self.host_mem_pressure = 20.0 + rng.unit() * 30.0;
                }
            }
            Mechanism::CpuRunQueueSaturation => {
                self.runnable = 12 + rng.range(0, 10);
                if hit(rng) {
                    self.host_cpu_pressure = 25.0 + rng.unit() * 30.0;
                }
            }
            Mechanism::CpuThrottling => {
                self.throttled = 500 + rng.range(0, 300);
                if hit(rng) {
                    self.cg_cpu_pressure = 25.0 + rng.unit() * 30.0;
                }
            }
            Mechanism::IoDeviceSaturation => {
                self.in_flight = 16 + rng.range(0, 16);
                if hit(rng) {
                    self.host_io_pressure = 30.0 + rng.unit() * 30.0;
                }
            }
            Mechanism::IoCgroupThrottling => {
                self.cg_io_pressure = 30.0 + rng.unit() * 30.0;
                if rng.chance(0.3) {
                    self.host_io_pressure = 12.0;
                }
            }
            Mechanism::FdExhaustion => self.fds = 950 + usize::try_from(rng.range(0, 60)).unwrap(),
            Mechanism::PidExhaustion => self.pids = 940 + rng.range(0, 55),
            Mechanism::DiskSpaceExhaustion => self.fs_used = 96.0 + rng.unit() * 3.9,
            Mechanism::InodeExhaustion => self.inode_used = 96.0 + rng.unit() * 3.9,
            Mechanism::ConntrackExhaustion => self.conntrack = 60_000 + rng.range(0, 5_000),
            Mechanism::Undetermined => {}
        }
    }
}

pub fn world(kind: Mechanism, seed: u64) -> World {
    let mut rng = Rng::new(seed.wrapping_mul(7_919).wrapping_add(kind as u64));
    let mut knobs = Knobs::healthy(&mut rng);
    knobs.fault(kind, &mut rng);
    let mut host = FakeHost::new().unwrap();
    let base = format!("sys/fs/cgroup/{CGROUP}");
    let mut put = |path: String, text: String| host.write(path, text).unwrap();
    put(format!("{base}/memory.current"), format!("{}\n", knobs.mem_current));
    put(format!("{base}/memory.max"), "1000000000\n".into());
    put(format!("{base}/memory.events"), format!("high 0\nmax {}\noom_kill 0\n", knobs.mem_events));
    put(format!("{base}/memory.pressure"), pressure(knobs.mem_pressure));
    put(format!("{base}/cpu.pressure"), pressure(knobs.cg_cpu_pressure));
    put(format!("{base}/io.pressure"), pressure(knobs.cg_io_pressure));
    put(
        format!("{base}/cpu.stat"),
        format!("usage_usec 1\nnr_periods 1000\nnr_throttled {}\n", knobs.throttled),
    );
    put(format!("{base}/pids.current"), format!("{}\n", knobs.pids));
    put(format!("{base}/pids.max"), "1000\n".into());
    put(
        "proc/meminfo".into(),
        format!("MemTotal: 1000000 kB\nMemAvailable: {} kB\n", knobs.host_avail_kib),
    );
    put("proc/pressure/memory".into(), pressure(knobs.host_mem_pressure));
    put("proc/pressure/cpu".into(), pressure(knobs.host_cpu_pressure));
    put("proc/pressure/io".into(), pressure(knobs.host_io_pressure));
    put("proc/loadavg".into(), format!("2.00 1.00 1.00 {}/300 99\n", knobs.runnable));
    put("sys/devices/system/cpu/online".into(), "0-3\n".into());
    put("proc/sys/fs/file-nr".into(), "1000\t0\t100000\n".into());
    put("proc/sys/net/netfilter/nf_conntrack_count".into(), format!("{}\n", knobs.conntrack));
    put("proc/sys/net/netfilter/nf_conntrack_max".into(), "65536\n".into());
    put(
        "proc/diskstats".into(),
        format!("8 0 sda 1 0 1 1 1 0 1 1 {} 500 1 0 0 0 0 0 0\n", knobs.in_flight),
    );
    let mut spec = ProcessSpec::new(500, 1, "worker");
    spec.fds = (0..knobs.fds).map(|n| FdTarget::File(format!("/var/lib/data/f{n}"))).collect();
    spec.write(&mut host).unwrap();
    let scope = Scope {
        process: Some(ProcessRef { pid: 500, start: spec.start_ticks }),
        cgroup: CgroupRef::new(CGROUP),
        mounts: vec![MOUNT.to_owned()],
    };
    let total = 1_000_000_u64;
    let avail = |used: f64| (total as f64 * (1.0 - used / 100.0)) as u64;
    let usage = Usage {
        total_bytes: total,
        available_bytes: avail(knobs.fs_used),
        total_inodes: total,
        available_inodes: avail(knobs.inode_used),
    };
    World { host, truth: kind, scope, usage }
}
