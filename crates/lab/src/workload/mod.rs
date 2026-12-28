mod cpu;
mod disk;
mod io;
mod limits;
mod memory;
mod net;
mod pace;

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

use crate::LabError;

pub use pace::Deadline;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Growth {
    Linear,
    Sawtooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Fill {
    Linear,
    Bursty,
    Rotating,
}

#[derive(Clone, Debug, Subcommand)]
pub enum Workload {
    Cpu {
        #[arg(long)]
        threads: u32,
        #[arg(long)]
        seconds: u64,
    },
    Victim {
        #[arg(long)]
        threads: u32,
        #[arg(long)]
        seconds: u64,
    },
    MemoryGrow {
        #[arg(long, value_enum)]
        pattern: Growth,
        #[arg(long)]
        mib: u64,
        #[arg(long)]
        period: u64,
        #[arg(long)]
        floor_mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    MemoryHold {
        #[arg(long)]
        mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    MemoryOom {
        #[arg(long)]
        mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    FileThrash {
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    DiskFill {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, value_enum)]
        pattern: Fill,
        #[arg(long)]
        mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    Writer {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        seconds: u64,
    },
    Inodes {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        count: u32,
        #[arg(long)]
        seconds: u64,
    },
    Purge {
        #[arg(long)]
        dir: PathBuf,
    },
    Io {
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        read_mib: u64,
        #[arg(long)]
        readers: u32,
        #[arg(long)]
        write_cap_mib: u64,
        #[arg(long)]
        seconds: u64,
    },
    Descriptors {
        #[arg(long)]
        limit: u32,
        #[arg(long)]
        seconds: u64,
    },
    Threads {
        #[arg(long)]
        seconds: u64,
    },
    Serve {
        #[arg(long)]
        port_file: PathBuf,
        #[arg(long)]
        seconds: u64,
    },
    Request {
        #[arg(long)]
        port_file: PathBuf,
        #[arg(long)]
        rate: u32,
        #[arg(long)]
        connections: u32,
        #[arg(long)]
        seconds: u64,
        #[arg(long)]
        report: Option<PathBuf>,
    },
}

pub fn run(workload: Workload) -> Result<(), LabError> {
    match workload {
        Workload::Cpu { threads, seconds } => cpu::burn(threads, Deadline::after(seconds)),
        Workload::Victim { threads, seconds } => cpu::victim(threads, Deadline::after(seconds)),
        Workload::MemoryGrow { pattern, mib, period, floor_mib, seconds } => {
            memory::grow(pattern, mib, period, floor_mib, Deadline::after(seconds))
        }
        Workload::MemoryHold { mib, seconds } => memory::hold(mib, Deadline::after(seconds)),
        Workload::MemoryOom { mib, seconds } => memory::oom(mib, Deadline::after(seconds)),
        Workload::FileThrash { path, mib, seconds } => {
            memory::thrash(&path, mib, Deadline::after(seconds))
        }
        Workload::DiskFill { dir, pattern, mib, seconds } => {
            disk::fill(&dir, pattern, mib, Deadline::after(seconds))
        }
        Workload::Writer { dir, seconds } => disk::writer(&dir, Deadline::after(seconds)),
        Workload::Inodes { dir, count, seconds } => {
            disk::inodes(&dir, count, Deadline::after(seconds))
        }
        Workload::Purge { dir } => disk::purge(&dir),
        Workload::Io { path, read_mib, readers, write_cap_mib, seconds } => {
            io::saturate(&path, read_mib, readers, write_cap_mib, Deadline::after(seconds))
        }
        Workload::Descriptors { limit, seconds } => {
            limits::descriptors(limit, Deadline::after(seconds))
        }
        Workload::Threads { seconds } => {
            limits::threads(Deadline::after(seconds));
            Ok(())
        }
        Workload::Serve { port_file, seconds } => net::serve(&port_file, Deadline::after(seconds)),
        Workload::Request { port_file, rate, connections, seconds, report } => {
            net::request(&port_file, rate, connections, Deadline::after(seconds), report.as_deref())
        }
    }
}
