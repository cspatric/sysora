use std::fmt::Write as _;
use std::io;

use crate::FakeHost;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FdTarget {
    Socket(u64),
    File(String),
    Pipe(u64),
    Anonymous(String),
}

impl FdTarget {
    pub fn link(&self) -> String {
        match self {
            Self::Socket(inode) => format!("socket:[{inode}]"),
            Self::File(path) => path.clone(),
            Self::Pipe(inode) => format!("pipe:[{inode}]"),
            Self::Anonymous(kind) => format!("anon_inode:[{kind}]"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcessSpec {
    pub pid: u32,
    pub parent: u32,
    pub comm: String,
    pub state: char,
    pub start_ticks: u64,
    pub user_ticks: u64,
    pub system_ticks: u64,
    pub threads: u32,
    pub rss_pages: u64,
    pub cgroup: String,
    pub net_namespace: Option<u64>,
    pub mount_namespace: Option<u64>,
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
    pub fds: Vec<FdTarget>,
    pub pss_kib: Option<u64>,
    pub open_files_limit: (u64, u64),
    pub stack: Option<String>,
    pub mountinfo: Option<String>,
    pub voluntary_switches: u64,
    pub involuntary_switches: u64,
}

impl ProcessSpec {
    pub fn new(pid: u32, parent: u32, comm: &str) -> Self {
        Self {
            pid,
            parent,
            comm: comm.to_owned(),
            state: 'S',
            start_ticks: 1_000 + u64::from(pid),
            user_ticks: 0,
            system_ticks: 0,
            threads: 1,
            rss_pages: 100,
            cgroup: "/".to_owned(),
            net_namespace: Some(4_026_531_840),
            mount_namespace: Some(4_026_531_841),
            read_bytes: Some(0),
            write_bytes: Some(0),
            fds: Vec::new(),
            pss_kib: None,
            open_files_limit: (1_024, 1_048_576),
            stack: None,
            mountinfo: None,
            voluntary_switches: 0,
            involuntary_switches: 0,
        }
    }

    pub fn stat_line(&self) -> String {
        let mut line = format!(
            "{} ({}) {} {} {} {} 0 -1 4194560 100 0 0 0 {} {} 0 0 20 0 {} 0 {} 1000000 {}",
            self.pid,
            self.comm,
            self.state,
            self.parent,
            self.pid,
            self.pid,
            self.user_ticks,
            self.system_ticks,
            self.threads,
            self.start_ticks,
            self.rss_pages,
        );
        line.push_str(
            " 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
        );
        line
    }

    pub fn status_text(&self) -> String {
        let rss_kib = self.rss_pages * 4;
        let state_word = match self.state {
            'R' => "running",
            'D' => "disk sleep",
            'Z' => "zombie",
            'T' => "stopped",
            _ => "sleeping",
        };
        let mut text = String::new();
        let _ = writeln!(text, "Name:\t{}", self.comm);
        let _ = writeln!(text, "State:\t{} ({state_word})", self.state);
        let _ = writeln!(text, "Tgid:\t{}", self.pid);
        let _ = writeln!(text, "Pid:\t{}", self.pid);
        let _ = writeln!(text, "PPid:\t{}", self.parent);
        let _ = writeln!(text, "Uid:\t1000\t1000\t1000\t1000");
        let _ = writeln!(text, "FDSize:\t{}", (self.fds.len() + 1).next_power_of_two().max(64));
        let _ = writeln!(text, "VmSize:\t{} kB", rss_kib * 3);
        let _ = writeln!(text, "VmRSS:\t{rss_kib} kB");
        let _ = writeln!(text, "RssAnon:\t{} kB", rss_kib * 3 / 4);
        let _ = writeln!(text, "RssFile:\t{} kB", rss_kib / 4);
        let _ = writeln!(text, "VmSwap:\t0 kB");
        let _ = writeln!(text, "Threads:\t{}", self.threads);
        let _ = writeln!(text, "voluntary_ctxt_switches:\t{}", self.voluntary_switches);
        let _ = writeln!(text, "nonvoluntary_ctxt_switches:\t{}", self.involuntary_switches);
        text
    }

    pub fn io_text(&self) -> Option<String> {
        let read = self.read_bytes?;
        let write = self.write_bytes?;
        Some(format!(
            "rchar: {read}\nwchar: {write}\nsyscr: 10\nsyscw: 10\nread_bytes: {read}\nwrite_bytes: {write}\ncancelled_write_bytes: 0\n"
        ))
    }

    pub fn smaps_rollup_text(&self) -> Option<String> {
        let pss = self.pss_kib?;
        let rss = self.rss_pages * 4;
        Some(format!(
            "00400000-7ffd0000 ---p 00000000 00:00 0                          [rollup]\nRss:             {rss} kB\nPss:             {pss} kB\nPss_Anon:        {} kB\nPss_File:        {} kB\nPss_Shmem:       0 kB\nShared_Clean:    0 kB\nPrivate_Dirty:   {pss} kB\nSwap:            0 kB\nSwapPss:         0 kB\n",
            pss * 3 / 4,
            pss / 4
        ))
    }

    pub fn limits_text(&self) -> String {
        let (soft, hard) = self.open_files_limit;
        format!(
            "Limit                     Soft Limit           Hard Limit           Units     \nMax cpu time              unlimited            unlimited            seconds   \nMax open files            {soft:<20} {hard:<20} files     \nMax processes             unlimited            unlimited            processes \n"
        )
    }

    pub fn write(&self, host: &mut FakeHost) -> io::Result<()> {
        let base = format!("proc/{}", self.pid);
        host.write(format!("{base}/stat"), self.stat_line())?;
        host.write(format!("{base}/status"), self.status_text())?;
        host.write(format!("{base}/cgroup"), format!("0::{}\n", self.cgroup))?;
        host.write(format!("{base}/limits"), self.limits_text())?;
        if let Some(io_text) = self.io_text() {
            host.write(format!("{base}/io"), io_text)?;
        }
        if let Some(rollup) = self.smaps_rollup_text() {
            host.write(format!("{base}/smaps_rollup"), rollup)?;
        }
        if let Some(stack) = &self.stack {
            host.write(format!("{base}/stack"), stack)?;
        }
        if let Some(mountinfo) = &self.mountinfo {
            host.write(format!("{base}/mountinfo"), mountinfo)?;
        }
        if let Some(namespace) = self.net_namespace {
            host.link(format!("{base}/ns/net"), &format!("net:[{namespace}]"))?;
        }
        if let Some(namespace) = self.mount_namespace {
            host.link(format!("{base}/ns/mnt"), &format!("mnt:[{namespace}]"))?;
        }
        for (descriptor, target) in self.fds.iter().enumerate() {
            host.link(format!("{base}/fd/{descriptor}"), &target.link())?;
        }
        let mut stale = self.fds.len();
        while host.exists(format!("{base}/fd/{stale}")) {
            host.remove(format!("{base}/fd/{stale}"))?;
            stale += 1;
        }
        if self.fds.is_empty() {
            host.create_dir(format!("{base}/fd"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{FdTarget, ProcessSpec};
    use crate::FakeHost;

    #[test]
    fn the_stat_line_places_the_fields_where_the_kernel_does() {
        let mut spec = ProcessSpec::new(42, 7, "worker");
        spec.user_ticks = 11;
        spec.system_ticks = 22;
        spec.threads = 5;
        spec.start_ticks = 9_999;
        spec.rss_pages = 321;
        let line = spec.stat_line();
        let after = line.rsplit_once(") ").unwrap().1;
        let fields: Vec<&str> = after.split_whitespace().collect();
        assert_eq!(fields[0], "S");
        assert_eq!(fields[1], "7");
        assert_eq!(fields[11], "11");
        assert_eq!(fields[12], "22");
        assert_eq!(fields[17], "5");
        assert_eq!(fields[19], "9999");
        assert_eq!(fields[21], "321");
        assert_eq!(fields.len(), 50);
    }

    #[test]
    fn a_command_name_with_spaces_and_parentheses_survives() {
        let spec = ProcessSpec::new(5, 1, "a b) c");
        let line = spec.stat_line();
        assert!(line.starts_with("5 (a b) c) S 1 "));
    }

    #[test]
    fn writing_creates_the_files_and_the_dangling_descriptor_links() {
        let mut host = FakeHost::new().unwrap();
        let mut spec = ProcessSpec::new(10, 1, "svc");
        spec.cgroup = "/system.slice/svc.service".to_owned();
        spec.fds = vec![FdTarget::File("/dev/null".into()), FdTarget::Socket(777)];
        spec.pss_kib = Some(900);
        spec.write(&mut host).unwrap();
        assert_eq!(host.read("proc/10/cgroup").unwrap(), "0::/system.slice/svc.service\n");
        let link = std::fs::read_link(host.path("proc/10/fd/1")).unwrap();
        assert_eq!(link.to_str(), Some("socket:[777]"));
        assert!(host.read("proc/10/smaps_rollup").unwrap().contains("Pss:             900 kB"));
        assert!(host.read("proc/10/io").unwrap().contains("read_bytes: 0"));
    }

    #[test]
    fn shrinking_the_descriptor_list_removes_the_stale_links() {
        let mut host = FakeHost::new().unwrap();
        let mut spec = ProcessSpec::new(10, 1, "svc");
        spec.fds = vec![FdTarget::Pipe(1), FdTarget::Pipe(2), FdTarget::Pipe(3)];
        spec.write(&mut host).unwrap();
        spec.fds.truncate(1);
        spec.write(&mut host).unwrap();
        assert!(host.exists("proc/10/fd/0"));
        assert!(!host.exists("proc/10/fd/1"));
        assert!(!host.exists("proc/10/fd/2"));
    }

    #[test]
    fn optional_files_are_only_written_when_present() {
        let mut host = FakeHost::new().unwrap();
        let mut spec = ProcessSpec::new(3, 1, "x");
        spec.read_bytes = None;
        spec.net_namespace = None;
        spec.mount_namespace = None;
        spec.write(&mut host).unwrap();
        assert!(!host.exists("proc/3/ns/mnt"));
        assert!(!host.exists("proc/3/io"));
        assert!(!host.exists("proc/3/smaps_rollup"));
        assert!(!host.exists("proc/3/ns/net"));
        assert!(host.exists("proc/3/stat"));
    }

    #[test]
    fn descriptor_targets_render_like_proc() {
        assert_eq!(FdTarget::Anonymous("eventfd".into()).link(), "anon_inode:[eventfd]");
        assert_eq!(FdTarget::Pipe(9).link(), "pipe:[9]");
    }
}
