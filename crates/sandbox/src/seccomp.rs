use crate::result::Enforcement;

#[cfg(target_arch = "x86_64")]
mod policy {
    use std::collections::BTreeMap;

    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch,
    };

    const NAMESPACE_FLAGS: u64 = (libc::CLONE_NEWNS
        | libc::CLONE_NEWCGROUP
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUSER
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWNET) as u64;
    const TIOCSTI: u64 = 0x5412;
    const TIOCLINUX: u64 = 0x541C;

    const PLAIN: &[i64] = &[
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_open,
        libc::SYS_openat,
        libc::SYS_close,
        libc::SYS_stat,
        libc::SYS_fstat,
        libc::SYS_lstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_poll,
        libc::SYS_ppoll,
        libc::SYS_select,
        libc::SYS_pselect6,
        libc::SYS_lseek,
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_munmap,
        libc::SYS_brk,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_msync,
        libc::SYS_mincore,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigpending,
        libc::SYS_rt_sigsuspend,
        libc::SYS_rt_sigtimedwait,
        libc::SYS_sigaltstack,
        libc::SYS_pread64,
        libc::SYS_pwrite64,
        libc::SYS_readv,
        libc::SYS_writev,
        libc::SYS_preadv,
        libc::SYS_pwritev,
        libc::SYS_preadv2,
        libc::SYS_pwritev2,
        libc::SYS_access,
        libc::SYS_faccessat,
        libc::SYS_faccessat2,
        libc::SYS_pipe,
        libc::SYS_pipe2,
        libc::SYS_sched_yield,
        libc::SYS_dup,
        libc::SYS_dup2,
        libc::SYS_dup3,
        libc::SYS_nanosleep,
        libc::SYS_clock_nanosleep,
        libc::SYS_clock_gettime,
        libc::SYS_clock_getres,
        libc::SYS_gettimeofday,
        libc::SYS_time,
        libc::SYS_getitimer,
        libc::SYS_setitimer,
        libc::SYS_alarm,
        libc::SYS_getpid,
        libc::SYS_getppid,
        libc::SYS_gettid,
        libc::SYS_getuid,
        libc::SYS_geteuid,
        libc::SYS_getgid,
        libc::SYS_getegid,
        libc::SYS_getgroups,
        libc::SYS_getpgid,
        libc::SYS_getpgrp,
        libc::SYS_getsid,
        libc::SYS_setsid,
        libc::SYS_setpgid,
        libc::SYS_getresuid,
        libc::SYS_getresgid,
        libc::SYS_getrlimit,
        libc::SYS_setrlimit,
        libc::SYS_prlimit64,
        libc::SYS_getrusage,
        libc::SYS_sysinfo,
        libc::SYS_times,
        libc::SYS_uname,
        libc::SYS_umask,
        libc::SYS_getcwd,
        libc::SYS_chdir,
        libc::SYS_fchdir,
        libc::SYS_rename,
        libc::SYS_renameat,
        libc::SYS_renameat2,
        libc::SYS_mkdir,
        libc::SYS_mkdirat,
        libc::SYS_rmdir,
        libc::SYS_unlink,
        libc::SYS_unlinkat,
        libc::SYS_link,
        libc::SYS_linkat,
        libc::SYS_symlink,
        libc::SYS_symlinkat,
        libc::SYS_readlink,
        libc::SYS_readlinkat,
        libc::SYS_chmod,
        libc::SYS_fchmod,
        libc::SYS_fchmodat,
        libc::SYS_chown,
        libc::SYS_fchown,
        libc::SYS_lchown,
        libc::SYS_fchownat,
        libc::SYS_truncate,
        libc::SYS_ftruncate,
        libc::SYS_fallocate,
        libc::SYS_fsync,
        libc::SYS_fdatasync,
        libc::SYS_getdents,
        libc::SYS_getdents64,
        libc::SYS_fcntl,
        libc::SYS_flock,
        libc::SYS_utimensat,
        libc::SYS_utime,
        libc::SYS_utimes,
        libc::SYS_futimesat,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_wait4,
        libc::SYS_waitid,
        libc::SYS_kill,
        libc::SYS_tkill,
        libc::SYS_tgkill,
        libc::SYS_fork,
        libc::SYS_vfork,
        libc::SYS_futex,
        libc::SYS_set_robust_list,
        libc::SYS_get_robust_list,
        libc::SYS_set_tid_address,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_setaffinity,
        libc::SYS_sched_getparam,
        libc::SYS_sched_getscheduler,
        libc::SYS_sched_get_priority_max,
        libc::SYS_sched_get_priority_min,
        libc::SYS_getpriority,
        libc::SYS_arch_prctl,
        libc::SYS_prctl,
        libc::SYS_getrandom,
        libc::SYS_epoll_create,
        libc::SYS_epoll_create1,
        libc::SYS_epoll_ctl,
        libc::SYS_epoll_wait,
        libc::SYS_epoll_pwait,
        libc::SYS_epoll_pwait2,
        libc::SYS_eventfd,
        libc::SYS_eventfd2,
        libc::SYS_timerfd_create,
        libc::SYS_timerfd_settime,
        libc::SYS_timerfd_gettime,
        libc::SYS_signalfd,
        libc::SYS_signalfd4,
        libc::SYS_inotify_init,
        libc::SYS_inotify_init1,
        libc::SYS_inotify_add_watch,
        libc::SYS_inotify_rm_watch,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_getsockname,
        libc::SYS_getpeername,
        libc::SYS_sendto,
        libc::SYS_recvfrom,
        libc::SYS_sendmsg,
        libc::SYS_recvmsg,
        libc::SYS_sendmmsg,
        libc::SYS_recvmmsg,
        libc::SYS_shutdown,
        libc::SYS_setsockopt,
        libc::SYS_getsockopt,
        libc::SYS_membarrier,
        libc::SYS_rseq,
        libc::SYS_mlock,
        libc::SYS_munlock,
        libc::SYS_memfd_create,
        libc::SYS_copy_file_range,
        libc::SYS_sendfile,
        libc::SYS_readahead,
        libc::SYS_fadvise64,
        libc::SYS_statfs,
        libc::SYS_fstatfs,
        libc::SYS_getxattr,
        libc::SYS_lgetxattr,
        libc::SYS_fgetxattr,
        libc::SYS_listxattr,
        libc::SYS_llistxattr,
        libc::SYS_flistxattr,
        libc::SYS_capget,
        libc::SYS_close_range,
        libc::SYS_getcpu,
        libc::SYS_pause,
        libc::SYS_restart_syscall,
        libc::SYS_sched_rr_get_interval,
        libc::SYS_mlock2,
        libc::SYS_set_thread_area,
        libc::SYS_get_thread_area,
        libc::SYS_sync,
        libc::SYS_syncfs,
        libc::SYS_pidfd_open,
        libc::SYS_pidfd_send_signal,
        libc::SYS_seccomp,
    ];

    fn condition(index: u8, op: SeccompCmpOp, value: u64) -> Result<SeccompCondition, String> {
        SeccompCondition::new(index, SeccompCmpArgLen::Qword, op, value)
            .map_err(|error| error.to_string())
    }

    fn rule(conditions: Vec<SeccompCondition>) -> Result<SeccompRule, String> {
        SeccompRule::new(conditions).map_err(|error| error.to_string())
    }

    fn unix_only(index: u8) -> Result<SeccompRule, String> {
        let family = u64::try_from(libc::AF_UNIX).unwrap_or(1);
        rule(vec![condition(index, SeccompCmpOp::MaskedEq(0xffff_ffff), family)?])
    }

    fn allow_list() -> Result<SeccompFilter, String> {
        let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        for syscall in PLAIN {
            rules.insert(*syscall, Vec::new());
        }
        rules.insert(libc::SYS_socket, vec![unix_only(0)?]);
        rules.insert(libc::SYS_socketpair, vec![unix_only(0)?]);
        rules.insert(
            libc::SYS_clone,
            vec![rule(vec![condition(0, SeccompCmpOp::MaskedEq(NAMESPACE_FLAGS), 0)?])?],
        );
        rules.insert(
            libc::SYS_ioctl,
            vec![rule(vec![
                condition(1, SeccompCmpOp::Ne, TIOCSTI)?,
                condition(1, SeccompCmpOp::Ne, TIOCLINUX)?,
            ])?],
        );
        SeccompFilter::new(
            rules,
            SeccompAction::Errno(libc::EPERM as u32),
            SeccompAction::Allow,
            TargetArch::x86_64,
        )
        .map_err(|error| error.to_string())
    }

    fn deny_clone3() -> Result<SeccompFilter, String> {
        let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
        rules.insert(libc::SYS_clone3, Vec::new());
        SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(libc::ENOSYS as u32),
            TargetArch::x86_64,
        )
        .map_err(|error| error.to_string())
    }

    pub(super) fn programs() -> Result<Vec<BpfProgram>, String> {
        let mut programs = Vec::new();
        for filter in [allow_list()?, deny_clone3()?] {
            programs.push(BpfProgram::try_from(filter).map_err(|error| error.to_string())?);
        }
        Ok(programs)
    }

    pub(super) fn bytes() -> Result<Vec<u8>, String> {
        let program = programs()?.remove(0);
        let mut out = Vec::with_capacity(program.len() * 8);
        for instruction in program {
            out.extend_from_slice(&instruction.code.to_ne_bytes());
            out.push(instruction.jt);
            out.push(instruction.jf);
            out.extend_from_slice(&instruction.k.to_ne_bytes());
        }
        Ok(out)
    }
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn apply() -> Enforcement {
    let programs = match policy::programs() {
        Ok(programs) => programs,
        Err(error) => return Enforcement::not_enforced("seccomp", error),
    };
    for program in &programs {
        if let Err(error) = seccompiler::apply_filter(program) {
            return Enforcement::not_enforced("seccomp", error.to_string());
        }
    }
    Enforcement::enforced("seccomp")
}

#[cfg(not(target_arch = "x86_64"))]
pub(crate) fn apply() -> Enforcement {
    Enforcement::not_enforced("seccomp", "the syscall allowlist is only defined for x86_64")
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn filter_bytes() -> Result<Vec<u8>, String> {
    policy::bytes()
}

#[cfg(not(target_arch = "x86_64"))]
pub(crate) fn filter_bytes() -> Result<Vec<u8>, String> {
    Err("the syscall allowlist is only defined for x86_64".to_owned())
}

pub(crate) fn supported() -> bool {
    cfg!(target_arch = "x86_64")
}
