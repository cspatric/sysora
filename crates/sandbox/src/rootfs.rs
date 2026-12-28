use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use rustix::fs::{StatVfsMountFlags, statvfs};
use rustix::mount::{
    MountFlags, MountPropagationFlags, UnmountFlags, mount, mount_bind_recursive, mount_change,
    mount_remount, unmount,
};
use rustix::process::pivot_root;

use crate::settings::Settings;

const SYSTEM_DIRECTORIES: &[&str] =
    &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32"];
const DEVICES: &[&str] = &["null", "zero", "full", "random", "urandom"];
const MASKED_FILES: &[&str] = &["kcore", "keys", "timer_list", "sched_debug", "kmsg"];
const READ_ONLY_PROC: &[&str] = &["sys", "irq", "bus", "sysrq-trigger", "fs"];
const ETC_FILES: &[(&str, &str)] = &[
    (
        "passwd",
        "root:x:0:0:root:/work:/bin/sh\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n",
    ),
    ("group", "root:x:0:\nnogroup:x:65534:\n"),
    ("nsswitch.conf", "passwd: files\ngroup: files\nhosts: files\n"),
    ("hosts", "127.0.0.1 localhost\n"),
];
const HOST_ETC_FILES: &[&str] = &["ld.so.cache", "ld.so.conf", "localtime", "alternatives"];

fn context<T>(what: &str, result: Result<T, impl std::fmt::Display>) -> Result<T, String> {
    result.map_err(|error| format!("{what}: {error}"))
}

fn inherited_flags(source: &Path) -> MountFlags {
    let Ok(stat) = statvfs(source) else {
        return MountFlags::empty();
    };
    let mut flags = MountFlags::empty();
    for (host, target) in [
        (StatVfsMountFlags::NOSUID, MountFlags::NOSUID),
        (StatVfsMountFlags::NODEV, MountFlags::NODEV),
        (StatVfsMountFlags::NOEXEC, MountFlags::NOEXEC),
        (StatVfsMountFlags::NOATIME, MountFlags::NOATIME),
        (StatVfsMountFlags::NODIRATIME, MountFlags::NODIRATIME),
        (StatVfsMountFlags::RELATIME, MountFlags::RELATIME),
    ] {
        if stat.f_flag.contains(host) {
            flags |= target;
        }
    }
    flags
}

fn bind(source: &Path, target: &Path, read_only: bool) -> Result<(), String> {
    let metadata = context(&format!("stat {}", source.display()), fs::metadata(source))?;
    if metadata.is_dir() {
        context("create mount point", fs::create_dir_all(target))?;
    } else {
        if let Some(parent) = target.parent() {
            context("create mount point", fs::create_dir_all(parent))?;
        }
        context("create mount point", fs::File::create(target))?;
    }
    context(&format!("bind {}", source.display()), mount_bind_recursive(source, target))?;
    let mut flags = MountFlags::BIND | MountFlags::NOSUID | inherited_flags(source);
    if read_only {
        flags |= MountFlags::RDONLY;
    }
    context(&format!("remount {}", target.display()), mount_remount(target, flags, ""))
}

fn tmpfs(target: &Path, options: &str, flags: MountFlags) -> Result<(), String> {
    context("create mount point", fs::create_dir_all(target))?;
    let data = std::ffi::CString::new(options).map_err(|error| error.to_string())?;
    context(
        &format!("mount tmpfs at {}", target.display()),
        mount("tmpfs", target, "tmpfs", flags | MountFlags::NOSUID, Some(data.as_c_str())),
    )
}

fn inside(root: &Path, path: &Path) -> PathBuf {
    root.join(path.strip_prefix("/").unwrap_or(path))
}

fn system_directories(root: &Path) -> Result<(), String> {
    for name in SYSTEM_DIRECTORIES {
        let source = Path::new(name);
        let Ok(metadata) = fs::symlink_metadata(source) else {
            continue;
        };
        let target = inside(root, source);
        if metadata.file_type().is_symlink() {
            let link = context("read link", fs::read_link(source))?;
            context("create link", symlink(link, &target))?;
        } else if metadata.is_dir() {
            bind(source, &target, true)?;
        }
    }
    Ok(())
}

fn etc(root: &Path) -> Result<(), String> {
    let directory = root.join("etc");
    context("create /etc", fs::create_dir_all(&directory))?;
    for (name, content) in ETC_FILES {
        context("write /etc file", fs::write(directory.join(name), content))?;
    }
    context("write /etc/hostname", fs::write(directory.join("hostname"), "sandbox\n"))?;
    for name in HOST_ETC_FILES {
        let source = Path::new("/etc").join(name);
        if source.exists() {
            bind(&source, &directory.join(name), true)?;
        }
    }
    Ok(())
}

fn devices(root: &Path) -> Result<(), String> {
    let directory = root.join("dev");
    tmpfs(&directory, "mode=0755,size=1m", MountFlags::NOEXEC)?;
    for name in DEVICES {
        let source = Path::new("/dev").join(name);
        if source.exists() {
            bind(&source, &directory.join(name), false)?;
        }
    }
    tmpfs(&directory.join("shm"), "mode=1777,size=16m", MountFlags::NODEV | MountFlags::NOEXEC)?;
    for (name, target) in [
        ("fd", "/proc/self/fd"),
        ("stdin", "/proc/self/fd/0"),
        ("stdout", "/proc/self/fd/1"),
        ("stderr", "/proc/self/fd/2"),
    ] {
        context("create /dev link", symlink(target, directory.join(name)))?;
    }
    Ok(())
}

fn proc(root: &Path) -> Result<(), String> {
    let directory = root.join("proc");
    context("create /proc", fs::create_dir_all(&directory))?;
    context(
        "mount /proc",
        mount(
            "proc",
            &directory,
            "proc",
            MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC,
            None,
        ),
    )?;
    let null = root.join("dev/null");
    for name in MASKED_FILES {
        let target = directory.join(name);
        if target.exists() {
            context("mask /proc file", mount_bind_recursive(&null, &target))?;
        }
    }
    for name in READ_ONLY_PROC {
        let target = directory.join(name);
        if target.exists() {
            context("protect /proc path", mount_bind_recursive(&target, &target))?;
            let flags = MountFlags::BIND
                | MountFlags::RDONLY
                | MountFlags::NOSUID
                | MountFlags::NODEV
                | MountFlags::NOEXEC;
            context("protect /proc path", mount_remount(&target, flags, ""))?;
        }
    }
    Ok(())
}

pub(crate) fn build(root: &Path, workspace: &Path, settings: &Settings) -> Result<(), String> {
    context(
        "make mounts private",
        mount_change("/", MountPropagationFlags::PRIVATE | MountPropagationFlags::REC),
    )?;
    tmpfs(root, "mode=0755,size=4m", MountFlags::empty())?;
    system_directories(root)?;
    etc(root)?;
    devices(root)?;
    proc(root)?;
    tmpfs(
        &root.join("tmp"),
        &format!("mode=1777,size={}", settings.limits.tmp_bytes),
        MountFlags::NODEV,
    )?;
    bind(workspace, &root.join("work"), false)?;
    for path in &settings.extra_read_only {
        bind(path, &inside(root, path), true)?;
    }
    context("set hostname", rustix::system::sethostname(settings.hostname.as_bytes()))?;
    context(
        "make the root read-only",
        mount_remount(root, MountFlags::BIND | MountFlags::RDONLY | MountFlags::NOSUID, ""),
    )?;
    Ok(())
}

pub(crate) fn pivot(root: &Path) -> Result<(), String> {
    context("enter the new root", std::env::set_current_dir(root))?;
    context("pivot_root", pivot_root(".", "."))?;
    context("detach the old root", unmount(".", UnmountFlags::DETACH))?;
    context("enter /work", std::env::set_current_dir("/work"))?;
    Ok(())
}
