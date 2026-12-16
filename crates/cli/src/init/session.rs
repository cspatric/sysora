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
use crate::context::with_bundled_pack;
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
        Self::for_executable(args, config_flag, std::env::current_exe().ok().as_deref())
    }

    pub(crate) fn for_executable(
        args: &InitArgs,
        config_flag: Option<&Path>,
        executable: Option<&Path>,
    ) -> Self {
        let defaults = Config::default();
        Self {
            locations: Locations::from_process(),
            paths: defaults.paths,
            models: with_bundled_pack(defaults.models, executable),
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
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use sysora_agent::ModelsConfig;

    use super::{Interrupts, Session};
    use crate::args::InitArgs;

    #[test]
    fn the_wizard_looks_for_the_pack_next_to_the_executable() {
        if ModelsConfig::default().dir.exists() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("share/sysora/models");
        fs::create_dir_all(&models).unwrap();
        fs::write(models.join("manifest.toml"), "schema = 1\n").unwrap();
        let executable = root.path().join("bin/sysora");
        let session = Session::for_executable(&InitArgs::default(), None, Some(&executable));
        assert_eq!(session.models.dir, models);
    }

    #[test]
    fn the_wizard_keeps_the_default_directory_when_nothing_is_bundled() {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("bin/sysora");
        let session = Session::for_executable(&InitArgs::default(), None, Some(&executable));
        assert_eq!(session.models.dir, ModelsConfig::default().dir);
        let unknown = Session::for_executable(&InitArgs::default(), None, None);
        assert_eq!(unknown.models.dir, ModelsConfig::default().dir);
    }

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
