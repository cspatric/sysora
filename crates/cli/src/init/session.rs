use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::flag;
use sysora_agent::{Config, ModelsConfig};
use sysora_host::HostPaths;
use sysora_prompt::{PromptError, SystemTerminal};
use sysora_telemetry::Timestamp;

use crate::args::InitArgs;
use crate::locations::Locations;

#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub locations: Locations,
    pub paths: HostPaths,
    pub models: ModelsConfig,
    pub socket: PathBuf,
    pub output: Option<PathBuf>,
    pub force: bool,
    pub dry_run: bool,
    pub now: Timestamp,
}

impl Session {
    pub(crate) fn for_process(args: &InitArgs, config_flag: Option<&Path>) -> Self {
        let defaults = Config::default();
        Self {
            locations: Locations::from_process(),
            paths: defaults.paths,
            models: defaults.models,
            socket: defaults.collectors.cgroup.names.socket,
            output: args.output.clone().or_else(|| config_flag.map(Path::to_path_buf)),
            force: args.force,
            dry_run: args.dry_run,
            now: Timestamp::now(),
        }
    }
}

pub(crate) fn open_terminal(animate: bool) -> Result<SystemTerminal, PromptError> {
    let interrupt = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        let _ = flag::register(signal, Arc::clone(&interrupt));
    }
    Ok(SystemTerminal::open(animate)?.with_interrupt(interrupt))
}
