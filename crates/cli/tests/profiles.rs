#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn deploy(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy").join(name)
}

const OBSERVED: &[&str] = &[
    "access",
    "arch_prctl",
    "brk",
    "clone3",
    "close",
    "execve",
    "exit",
    "exit_group",
    "fstat",
    "futex",
    "getdents64",
    "geteuid",
    "getpid",
    "getrandom",
    "gettid",
    "ioctl",
    "madvise",
    "mkdir",
    "mmap",
    "mprotect",
    "munmap",
    "openat",
    "poll",
    "prctl",
    "pread64",
    "prlimit64",
    "read",
    "readlink",
    "recvfrom",
    "rename",
    "rseq",
    "rt_sigaction",
    "rt_sigprocmask",
    "rt_sigreturn",
    "sched_getaffinity",
    "sendto",
    "set_robust_list",
    "set_tid_address",
    "sigaltstack",
    "socketpair",
    "statfs",
    "statx",
    "write",
];

const NEVER: &[&str] = &[
    "ptrace",
    "mount",
    "umount2",
    "bpf",
    "perf_event_open",
    "keyctl",
    "unshare",
    "setns",
    "init_module",
    "finit_module",
    "kexec_load",
    "reboot",
    "chroot",
    "pivot_root",
    "process_vm_readv",
    "process_vm_writev",
    "open_by_handle_at",
    "userfaultfd",
    "personality",
    "setuid",
    "setgid",
    "capset",
    "mknod",
    "swapon",
    "settimeofday",
    "clock_settime",
    "kill",
    "setsid",
    "setpgid",
    "symlink",
    "link",
    "chmod",
    "chown",
];

fn allowed() -> (serde_json::Value, BTreeSet<String>) {
    let profile: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(deploy("seccomp/sysora.json")).unwrap()).unwrap();
    let names = profile["syscalls"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|rule| rule["names"].as_array().unwrap().iter())
        .map(|name| name.as_str().unwrap().to_owned())
        .collect();
    (profile, names)
}

#[test]
fn the_seccomp_profile_denies_by_default_and_allows_what_the_agent_was_seen_to_use() {
    let (profile, names) = allowed();
    assert_eq!(profile["defaultAction"], "SCMP_ACT_ERRNO");
    assert_eq!(profile["syscalls"].as_array().unwrap().len(), 1);
    assert_eq!(profile["syscalls"][0]["action"], "SCMP_ACT_ALLOW");
    for name in OBSERVED {
        assert!(names.contains(*name), "{name} was observed and is not allowed");
    }
}

#[test]
fn the_seccomp_profile_has_no_duplicates_and_none_of_the_dangerous_calls() {
    let (_, names) = allowed();
    let listed = fs::read_to_string(deploy("seccomp/sysora.json")).unwrap();
    let count = listed.matches("\"SCMP_ACT_ALLOW\"").count();
    assert_eq!(count, 1);
    let total: usize =
        serde_json::from_str::<serde_json::Value>(&listed).unwrap()["syscalls"][0]["names"]
            .as_array()
            .unwrap()
            .len();
    assert_eq!(total, names.len());
    for name in NEVER {
        assert!(!names.contains(*name), "{name} must not be allowed");
    }
}

#[test]
fn the_apparmor_profile_denies_the_network_and_privileges() {
    let text = fs::read_to_string(deploy("apparmor/usr.bin.sysora")).unwrap();
    for rule in [
        "deny capability,",
        "deny network inet,",
        "deny network inet6,",
        "deny ptrace,",
        "deny mount,",
        "deny /sys/** w,",
    ] {
        assert!(text.contains(rule), "{rule}");
    }
    assert!(!text.lines().any(|line| line.trim_start().starts_with("/ rw")));
}

#[test]
fn the_apparmor_profile_parses_when_the_parser_is_installed() {
    let Ok(output) = Command::new("apparmor_parser")
        .args(["-Q", "-K", "-T"])
        .arg(deploy("apparmor/usr.bin.sysora"))
        .output()
    else {
        return;
    };
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn the_systemd_unit_keeps_its_hardening() {
    let unit = fs::read_to_string(deploy("systemd/sysora.service")).unwrap();
    for setting in [
        "NoNewPrivileges=yes",
        "CapabilityBoundingSet=\n",
        "ProtectSystem=strict",
        "PrivateDevices=yes",
        "RestrictAddressFamilies=AF_UNIX",
        "IPAddressDeny=any",
        "MemoryDenyWriteExecute=yes",
        "SystemCallArchitectures=native",
        "SystemCallFilter=~@privileged @resources",
        "DynamicUser=yes",
    ] {
        assert!(unit.contains(setting), "{setting}");
    }
}
