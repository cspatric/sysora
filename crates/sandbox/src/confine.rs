use std::path::PathBuf;

use landlock::{
    ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, LandlockStatus, PathBeneath, PathFd,
    RestrictionStatus, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
};
use rustix::process::{Resource, Rlimit, setrlimit};
use rustix::thread::{CapabilitySet, CapabilitySets, remove_capability_from_bounding_set};

use crate::result::Enforcement;
use crate::settings::Limits;

pub(crate) const PROCESS_SLACK: u64 = 256;

#[derive(Clone, Debug, Default)]
pub(crate) struct FsRules {
    pub read_exec: Vec<PathBuf>,
    pub read_write: Vec<PathBuf>,
}

fn limit(value: u64) -> Rlimit {
    Rlimit { current: Some(value), maximum: Some(value) }
}

pub(crate) fn apply_rlimits(limits: &Limits, process_baseline: u64) -> Enforcement {
    let nproc = process_baseline.saturating_add(limits.max_processes).saturating_add(PROCESS_SLACK);
    let pairs = [
        (Resource::Cpu, limits.cpu_time_secs),
        (Resource::As, limits.memory_bytes),
        (Resource::Nproc, nproc),
        (Resource::Nofile, limits.max_open_files),
        (Resource::Fsize, limits.max_file_bytes),
        (Resource::Core, 0),
    ];
    let failed: Vec<String> = pairs
        .into_iter()
        .filter_map(|(resource, value)| {
            setrlimit(resource, limit(value)).err().map(|error| format!("{resource:?}: {error}"))
        })
        .collect();
    if failed.is_empty() {
        Enforcement::enforced("rlimits")
    } else {
        Enforcement::partial("rlimits", failed.join("; "))
    }
}

pub(crate) fn drop_capabilities() -> Enforcement {
    let last = std::fs::read_to_string("/proc/sys/kernel/cap_last_cap")
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(40)
        .min(63);
    let mut failures = 0;
    for number in 0..=last {
        let capability = CapabilitySet::from_bits_retain(1_u64 << number);
        if remove_capability_from_bounding_set(capability).is_err() {
            failures += 1;
        }
    }
    let _ = rustix::thread::clear_ambient_capability_set();
    let empty = CapabilitySet::empty();
    let cleared = rustix::thread::set_capabilities(
        None,
        CapabilitySets { effective: empty, permitted: empty, inheritable: empty },
    );
    match (failures, cleared) {
        (0, Ok(())) => Enforcement::enforced("capabilities_dropped"),
        (_, Ok(())) => Enforcement::partial(
            "capabilities_dropped",
            format!("{failures} bounding set entries could not be removed"),
        ),
        (_, Err(error)) => Enforcement::not_enforced("capabilities_dropped", error.to_string()),
    }
}

pub(crate) fn set_no_new_privs() -> Enforcement {
    match rustix::thread::set_no_new_privs(true) {
        Ok(()) => Enforcement::enforced("no_new_privs"),
        Err(error) => Enforcement::not_enforced("no_new_privs", error.to_string()),
    }
}

fn landlock_inner(rules: &FsRules) -> Result<RestrictionStatus, landlock::RulesetError> {
    let abi = ABI::V6;
    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_all(abi))?
        .handle_access(AccessNet::from_all(abi))?
        .scope(Scope::from_all(abi))?
        .create()?;
    for (paths, access) in
        [(&rules.read_exec, AccessFs::from_read(abi)), (&rules.read_write, AccessFs::from_all(abi))]
    {
        for path in paths {
            if let Ok(fd) = PathFd::new(path) {
                let granted =
                    if path.is_dir() { access } else { access & AccessFs::from_file(abi) };
                ruleset = ruleset.add_rule(PathBeneath::new(fd, granted))?;
            }
        }
    }
    ruleset.restrict_self()
}

pub(crate) fn apply_landlock(rules: &FsRules) -> Enforcement {
    match landlock_inner(rules) {
        Ok(status) => {
            let abi = match status.landlock {
                LandlockStatus::Available { effective_abi, .. } => format!("{effective_abi:?}"),
                other => format!("{other:?}"),
            };
            match status.ruleset {
                RulesetStatus::FullyEnforced => Enforcement::enforced("landlock"),
                RulesetStatus::PartiallyEnforced => {
                    Enforcement::partial("landlock", format!("older kernel interface, abi {abi}"))
                }
                RulesetStatus::NotEnforced => {
                    Enforcement::not_enforced("landlock", format!("kernel status {abi}"))
                }
            }
        }
        Err(error) => Enforcement::not_enforced("landlock", error.to_string()),
    }
}
