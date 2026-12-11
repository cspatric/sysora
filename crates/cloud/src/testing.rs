use std::fs;

use sysora_host::HostPaths;
use tempfile::TempDir;

use crate::Sources;

pub(crate) const VM_CPUINFO: &str = "processor\t: 0\nvendor_id\t: GenuineIntel\nflags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep hypervisor lahf_lm\n\nprocessor\t: 1\nvendor_id\t: GenuineIntel\nflags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep hypervisor lahf_lm\n";

pub(crate) const METAL_CPUINFO: &str = "processor\t: 0\nvendor_id\t: GenuineIntel\nflags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep lahf_lm\n";

pub(crate) const ARM_CPUINFO: &str =
    "processor\t: 0\nBogoMIPS\t: 243.75\nFeatures\t: fp asimd evtstrm aes pmull sha1 sha2\n";

pub(crate) struct FakeHost {
    dir: TempDir,
    env: Vec<(String, String)>,
}

impl FakeHost {
    pub(crate) fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), env: Vec::new() }
    }

    pub(crate) fn host_file(self, absolute: &str, content: &str) -> Self {
        self.host_bytes(absolute, content.as_bytes())
    }

    pub(crate) fn host_bytes(self, absolute: &str, content: &[u8]) -> Self {
        let path = self.dir.path().join(absolute.trim_start_matches('/'));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        self
    }

    pub(crate) fn proc(self, relative: &str, content: &str) -> Self {
        self.host_file(&format!("/proc/{relative}"), content)
    }

    pub(crate) fn proc_bytes(self, relative: &str, content: &[u8]) -> Self {
        self.host_bytes(&format!("/proc/{relative}"), content)
    }

    pub(crate) fn sys(self, relative: &str, content: &str) -> Self {
        self.host_file(&format!("/sys/{relative}"), content)
    }

    pub(crate) fn dmi(self, field: &str, value: &str) -> Self {
        self.sys(&format!("class/dmi/id/{field}"), value)
    }

    pub(crate) fn env(mut self, key: &str, value: &str) -> Self {
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }

    pub(crate) fn sources(&self) -> Sources {
        Sources::new(HostPaths::under(self.dir.path()), self.env.clone())
    }
}
