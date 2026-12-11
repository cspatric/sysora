use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::AgentError;

#[derive(Debug, Default)]
struct State {
    requested: Mutex<bool>,
    changed: Condvar,
}

impl State {
    fn lock(&self) -> MutexGuard<'_, bool> {
        self.requested.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Shutdown {
    state: Arc<State>,
}

impl Shutdown {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn listen() -> Result<Self, AgentError> {
        let shutdown = Self::new();
        let mut signals = Signals::new([SIGINT, SIGTERM]).map_err(AgentError::Signals)?;
        let handle = shutdown.clone();
        thread::Builder::new()
            .name("sysora-signals".to_owned())
            .spawn(move || {
                for _ in signals.forever() {
                    handle.request();
                }
            })
            .map_err(AgentError::Signals)?;
        Ok(shutdown)
    }

    pub fn request(&self) {
        *self.state.lock() = true;
        self.state.changed.notify_all();
    }

    pub fn is_requested(&self) -> bool {
        *self.state.lock()
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.state.lock();
        let (guard, _) = self
            .state
            .changed
            .wait_timeout_while(guard, timeout, |requested| !*requested)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use signal_hook::consts::SIGTERM;
    use signal_hook::low_level::raise;

    use super::Shutdown;

    #[test]
    fn a_new_handle_has_not_been_asked_to_stop() {
        assert!(!Shutdown::new().is_requested());
    }

    #[test]
    fn requests_are_visible_to_every_clone() {
        let shutdown = Shutdown::new();
        let other = shutdown.clone();
        shutdown.request();
        assert!(other.is_requested());
    }

    #[test]
    fn waiting_times_out_when_nothing_happens() {
        let shutdown = Shutdown::new();
        let started = Instant::now();
        assert!(!shutdown.wait(Duration::from_millis(30)));
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn waiting_returns_at_once_when_a_request_was_already_made() {
        let shutdown = Shutdown::new();
        shutdown.request();
        let started = Instant::now();
        assert!(shutdown.wait(Duration::from_secs(30)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_request_from_another_thread_wakes_the_waiter() {
        let shutdown = Shutdown::new();
        let remote = shutdown.clone();
        let started = Instant::now();
        let waker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            remote.request();
        });
        assert!(shutdown.wait(Duration::from_secs(30)));
        assert!(started.elapsed() < Duration::from_secs(5));
        waker.join().unwrap();
    }

    #[test]
    fn a_termination_signal_requests_a_shutdown() {
        let shutdown = Shutdown::listen().unwrap();
        raise(SIGTERM).unwrap();
        assert!(shutdown.wait(Duration::from_secs(10)));
    }
}
