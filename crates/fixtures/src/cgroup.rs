use std::fmt::Write as _;
use std::io;

use crate::FakeHost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Unlimited,
    Bytes(u64),
}

impl Limit {
    fn text(self) -> String {
        match self {
            Self::Unlimited => "max".to_owned(),
            Self::Bytes(value) => value.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoDeviceStat {
    pub major: u32,
    pub minor: u32,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub read_ios: u64,
    pub write_ios: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pressure {
    pub some_avg10: f64,
    pub some_total_us: u64,
    pub full_avg10: f64,
    pub full_total_us: u64,
}

impl Pressure {
    fn text(self, with_full: bool) -> String {
        let mut text = format!(
            "some avg10={:.2} avg60=0.00 avg300=0.00 total={}\n",
            self.some_avg10, self.some_total_us
        );
        if with_full {
            let _ = writeln!(
                text,
                "full avg10={:.2} avg60=0.00 avg300=0.00 total={}",
                self.full_avg10, self.full_total_us
            );
        }
        text
    }
}

#[derive(Clone, Debug)]
pub struct CgroupSpec {
    pub path: String,
    pub memory_current: Option<u64>,
    pub memory_max: Limit,
    pub memory_high: Limit,
    pub memory_events: [u64; 5],
    pub anon_bytes: u64,
    pub file_bytes: u64,
    pub cpu_usage_usec: Option<u64>,
    pub throttled_periods: u64,
    pub periods: u64,
    pub throttled_usec: u64,
    pub cpu_quota: Option<(u64, u64)>,
    pub pids_current: Option<u64>,
    pub pids_max: Limit,
    pub pids_events_max: u64,
    pub io: Vec<IoDeviceStat>,
    pub memory_pressure: Option<Pressure>,
    pub cpu_pressure: Option<Pressure>,
    pub io_pressure: Option<Pressure>,
    pub processes: Vec<u32>,
}

impl CgroupSpec {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            memory_current: Some(0),
            memory_max: Limit::Unlimited,
            memory_high: Limit::Unlimited,
            memory_events: [0; 5],
            anon_bytes: 0,
            file_bytes: 0,
            cpu_usage_usec: Some(0),
            throttled_periods: 0,
            periods: 0,
            throttled_usec: 0,
            cpu_quota: None,
            pids_current: Some(0),
            pids_max: Limit::Unlimited,
            pids_events_max: 0,
            io: Vec::new(),
            memory_pressure: None,
            cpu_pressure: None,
            io_pressure: None,
            processes: Vec::new(),
        }
    }

    fn directory(&self) -> String {
        let trimmed = self.path.trim_matches('/');
        if trimmed.is_empty() {
            "sys/fs/cgroup".to_owned()
        } else {
            format!("sys/fs/cgroup/{trimmed}")
        }
    }

    pub fn write(&self, host: &mut FakeHost) -> io::Result<()> {
        let base = self.directory();
        host.write(format!("{base}/cgroup.controllers"), "cpu io memory pids\n")?;
        if let Some(current) = self.memory_current {
            host.write(format!("{base}/memory.current"), format!("{current}\n"))?;
        }
        host.write(format!("{base}/memory.max"), format!("{}\n", self.memory_max.text()))?;
        host.write(format!("{base}/memory.high"), format!("{}\n", self.memory_high.text()))?;
        let [low, high, max, oom, kill] = self.memory_events;
        host.write(
            format!("{base}/memory.events"),
            format!("low {low}\nhigh {high}\nmax {max}\noom {oom}\noom_kill {kill}\n"),
        )?;
        host.write(
            format!("{base}/memory.stat"),
            format!("anon {}\nfile {}\nkernel 0\nslab 0\n", self.anon_bytes, self.file_bytes),
        )?;
        if let Some(usage) = self.cpu_usage_usec {
            host.write(
                format!("{base}/cpu.stat"),
                format!(
                    "usage_usec {usage}\nuser_usec {usage}\nsystem_usec 0\nnr_periods {}\nnr_throttled {}\nthrottled_usec {}\n",
                    self.periods, self.throttled_periods, self.throttled_usec
                ),
            )?;
        }
        let quota = match self.cpu_quota {
            Some((quota, period)) => format!("{quota} {period}\n"),
            None => "max 100000\n".to_owned(),
        };
        host.write(format!("{base}/cpu.max"), quota)?;
        if let Some(current) = self.pids_current {
            host.write(format!("{base}/pids.current"), format!("{current}\n"))?;
        }
        host.write(format!("{base}/pids.max"), format!("{}\n", self.pids_max.text()))?;
        host.write(format!("{base}/pids.events"), format!("max {}\n", self.pids_events_max))?;
        let mut io = String::new();
        for device in &self.io {
            let _ = writeln!(
                io,
                "{}:{} rbytes={} wbytes={} rios={} wios={} dbytes=0 dios=0",
                device.major,
                device.minor,
                device.read_bytes,
                device.write_bytes,
                device.read_ios,
                device.write_ios
            );
        }
        host.write(format!("{base}/io.stat"), io)?;
        if let Some(pressure) = self.memory_pressure {
            host.write(format!("{base}/memory.pressure"), pressure.text(true))?;
        }
        if let Some(pressure) = self.cpu_pressure {
            host.write(format!("{base}/cpu.pressure"), pressure.text(true))?;
        }
        if let Some(pressure) = self.io_pressure {
            host.write(format!("{base}/io.pressure"), pressure.text(true))?;
        }
        let mut procs = String::new();
        for pid in &self.processes {
            let _ = writeln!(procs, "{pid}");
        }
        host.write(format!("{base}/cgroup.procs"), procs)
    }
}

#[cfg(test)]
mod tests {
    use super::{CgroupSpec, IoDeviceStat, Limit, Pressure};
    use crate::FakeHost;

    #[test]
    fn writing_a_cgroup_produces_the_v2_files() {
        let mut host = FakeHost::new().unwrap();
        let mut spec = CgroupSpec::new("/system.slice/svc.service");
        spec.memory_current = Some(4096);
        spec.memory_max = Limit::Bytes(8192);
        spec.memory_events = [0, 3, 2, 1, 1];
        spec.io = vec![IoDeviceStat {
            major: 8,
            minor: 0,
            read_bytes: 10,
            write_bytes: 20,
            read_ios: 1,
            write_ios: 2,
        }];
        spec.memory_pressure = Some(Pressure {
            some_avg10: 1.5,
            some_total_us: 99,
            full_avg10: 0.5,
            full_total_us: 11,
        });
        spec.processes = vec![5, 6];
        spec.write(&mut host).unwrap();
        let base = "sys/fs/cgroup/system.slice/svc.service";
        assert_eq!(host.read(format!("{base}/memory.current")).unwrap(), "4096\n");
        assert_eq!(host.read(format!("{base}/memory.max")).unwrap(), "8192\n");
        assert_eq!(host.read(format!("{base}/memory.high")).unwrap(), "max\n");
        assert!(host.read(format!("{base}/memory.events")).unwrap().contains("max 2\n"));
        assert!(
            host.read(format!("{base}/io.stat")).unwrap().starts_with("8:0 rbytes=10 wbytes=20")
        );
        assert!(host.read(format!("{base}/memory.pressure")).unwrap().contains("total=99"));
        assert_eq!(host.read(format!("{base}/cgroup.procs")).unwrap(), "5\n6\n");
    }

    #[test]
    fn the_root_cgroup_lives_directly_under_the_mount() {
        let mut host = FakeHost::new().unwrap();
        CgroupSpec::new("/").write(&mut host).unwrap();
        assert!(host.exists("sys/fs/cgroup/memory.current"));
    }

    #[test]
    fn absent_controllers_leave_their_files_out() {
        let mut host = FakeHost::new().unwrap();
        let mut spec = CgroupSpec::new("/a");
        spec.memory_current = None;
        spec.pids_current = None;
        spec.cpu_usage_usec = None;
        spec.write(&mut host).unwrap();
        assert!(!host.exists("sys/fs/cgroup/a/memory.current"));
        assert!(!host.exists("sys/fs/cgroup/a/pids.current"));
        assert!(!host.exists("sys/fs/cgroup/a/cpu.stat"));
        assert!(host.exists("sys/fs/cgroup/a/memory.max"));
    }
}
