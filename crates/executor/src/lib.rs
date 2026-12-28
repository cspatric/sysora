#![doc = include_str!("../README.md")]

mod action;
mod authority;
mod cpu;
mod error;
mod executor;
mod io;
mod memory;
mod process;
mod record;
mod roots;
mod store;

pub use action::{
    Action, ActionInfo, Catalog, Change, MAX_CHANGES, Plan, Restoration, Restored, Verification,
};
pub use authority::{Answer, AuthRequest, Authority, AuthorityError, PolicyAuthority, Verdict};
pub use cpu::CpuMax;
pub use error::{ActionError, ExecutorError, Refusal};
pub use executor::{ActionRequest, Applied, Executor, ExecutorConfig, Outcome, RolledBack};
pub use io::IoMax;
pub use memory::MemoryHigh;
pub use process::Terminate;
pub use record::Record;
pub use roots::{CgroupPath, Roots};
pub use store::StoreError;
