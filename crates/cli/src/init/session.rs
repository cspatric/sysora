use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

const SIGNALS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];

#[derive(Debug)]
pub(crate) struct Interrupts {
    raised: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
}

impl Interrupts {
    pub(crate) fn watch() -> Self {
        let raised = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        for signal in SIGNALS {
            let _ = flag::register_conditional_default(signal, Arc::clone(&released));
            let _ = flag::register(signal, Arc::clone(&raised));
        }
        Self { raised, released }
    }

    fn raised(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.raised)
    }
}

impl Drop for Interrupts {
    fn drop(&mut self) {
        self.released.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn open_terminal(animate: bool) -> Result<(SystemTerminal, Interrupts), PromptError> {
    let interrupts = Interrupts::watch();
    let terminal = SystemTerminal::open(animate)?.with_interrupt(interrupts.raised());
    Ok((terminal, interrupts))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use super::Interrupts;

    #[test]
    fn the_signals_have_their_default_effect_again_once_the_session_is_over() {
        let interrupts = Interrupts::watch();
        let released = Arc::clone(&interrupts.released);
        assert!(!released.load(Ordering::SeqCst));
        assert!(!interrupts.raised().load(Ordering::SeqCst));
        drop(interrupts);
        assert!(released.load(Ordering::SeqCst));
    }
}
