use rustix::process::{self, DumpableBehavior, Resource, Rlimit};

use crate::error::HardenError;

pub fn harden_process() -> Result<(), HardenError> {
    process::setrlimit(Resource::Core, Rlimit { current: Some(0), maximum: Some(0) })
        .map_err(|error| HardenError::CoreLimit(error.into()))?;
    process::set_dumpable_behavior(DumpableBehavior::NotDumpable)
        .map_err(|error| HardenError::Dumpable(error.into()))?;
    Ok(())
}

pub fn is_hardened() -> bool {
    let limit = process::getrlimit(Resource::Core);
    let no_core = limit.current == Some(0);
    let not_dumpable = process::dumpable_behavior()
        .is_ok_and(|behavior| behavior == DumpableBehavior::NotDumpable);
    no_core && not_dumpable
}
