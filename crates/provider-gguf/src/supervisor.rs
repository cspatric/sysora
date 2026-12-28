use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sysora_provider::{Cancel, ErrorKind, ProviderError};
use sysora_provider_openai::OpenAiProvider;
use sysora_secret::Resolver;

use crate::binary;
use crate::config::GgufConfig;
use crate::model::{self, Stamp};
use crate::server::Server;

const PORT_ATTEMPTS: usize = 3;

#[derive(Debug)]
struct Running {
    server: Server,
    client: Arc<OpenAiProvider>,
}

#[derive(Debug, Default)]
struct State {
    running: Option<Running>,
    failures: u32,
    blocked_until: Option<Instant>,
    last_error: Option<String>,
    verified: Option<Stamp>,
    starts: u32,
}

#[derive(Debug)]
pub struct Supervisor {
    config: GgufConfig,
    resolver: Resolver,
    state: Mutex<State>,
}

impl Supervisor {
    pub fn new(config: GgufConfig, resolver: Resolver) -> Result<Self, ProviderError> {
        config.validate()?;
        Ok(Self { config, resolver, state: Mutex::new(State::default()) })
    }

    pub fn config(&self) -> &GgufConfig {
        &self.config
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn pid(&self) -> Option<u32> {
        let mut state = self.lock();
        let running = state.running.as_mut()?;
        running.server.alive().then(|| running.server.pid())
    }

    pub fn starts(&self) -> u32 {
        self.lock().starts
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        if let Some(mut running) = state.running.take() {
            running.server.terminate();
        }
    }

    pub fn acquire(&self, cancel: &Cancel) -> Result<Arc<OpenAiProvider>, ProviderError> {
        cancel.check()?;
        let mut state = self.lock();
        let now = Instant::now();
        let verdict = state
            .running
            .as_mut()
            .map(|running| (running.server.alive(), running.server.started()));
        match verdict {
            Some((true, started)) => {
                if now.saturating_duration_since(started) >= self.config.cooldown {
                    state.failures = 0;
                }
                if let Some(running) = &state.running {
                    return Ok(Arc::clone(&running.client));
                }
            }
            Some((false, started)) => {
                let mut tail = String::new();
                if let Some(mut gone) = state.running.take() {
                    gone.server.terminate();
                    tail = gone.server.tail_text();
                }
                let long_run = now.saturating_duration_since(started) >= self.config.cooldown;
                let reason = format!("the llama-server process died: {tail}");
                self.record_failure(&mut state, long_run, reason);
            }
            None => {}
        }
        if let Some(until) = state.blocked_until {
            if now < until {
                return Err(self.blocked(&state, until.saturating_duration_since(now)));
            }
            state.blocked_until = None;
        }
        match self.launch(&mut state, cancel) {
            Ok(client) => Ok(client),
            Err(error) => {
                self.record_failure(&mut state, false, error.message().to_owned());
                Err(error)
            }
        }
    }

    fn launch(
        &self,
        state: &mut State,
        cancel: &Cancel,
    ) -> Result<Arc<OpenAiProvider>, ProviderError> {
        binary::check(&self.config.binary, self.resolver.euid())?;
        let verified = match state.verified {
            Some(known) if model::stamp(&self.config.model_file).is_ok_and(|now| now == known) => {
                known
            }
            _ => model::verify(&self.config.model_file, &self.config.model_sha256)?,
        };
        state.verified = Some(verified);
        state.starts += 1;
        let mut last = None;
        for _ in 0..PORT_ATTEMPTS {
            let mut server = Server::start(&self.config)?;
            let client = Arc::new(server.client(&self.resolver)?);
            match server.wait_ready(
                &client,
                &self.config.alias,
                self.config.startup_timeout,
                cancel,
            ) {
                Ok(()) => {
                    state.running = Some(Running { server, client: Arc::clone(&client) });
                    return Ok(client);
                }
                Err(error) if lost_the_port(error.message()) => {
                    server.terminate();
                    last = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or_else(|| {
            ProviderError::new(ErrorKind::Unavailable, "no free port for the local model server")
        }))
    }

    fn record_failure(&self, state: &mut State, after_long_run: bool, reason: String) {
        state.failures = if after_long_run { 1 } else { state.failures + 1 };
        state.last_error = Some(reason);
        if state.failures >= self.config.max_failures {
            state.blocked_until = Some(Instant::now() + self.config.cooldown);
            state.failures = 0;
        }
    }

    fn blocked(&self, state: &State, wait: Duration) -> ProviderError {
        let last = state.last_error.as_deref().unwrap_or("no detail was kept");
        ProviderError::new(
            ErrorKind::Unavailable,
            format!(
                "the local model server failed {} times in a row and is not started again for {} more seconds: {last}",
                self.config.max_failures,
                wait.as_secs() + 1
            ),
        )
    }
}

fn lost_the_port(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("bind") || lower.contains("address already in use")
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}
