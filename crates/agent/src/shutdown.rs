use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::AgentError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Stop,
    Reload,
    Timeout,
}

#[derive(Debug, Default)]
struct Flags {
    stop: bool,
    reload: bool,
}

#[derive(Debug, Default)]
struct State {
    flags: Mutex<Flags>,
    changed: Condvar,
}

impl State {
    fn lock(&self) -> MutexGuard<'_, Flags> {
        self.flags.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).map_err(AgentError::Signals)?;
        let handle = shutdown.clone();
        thread::Builder::new()
            .name("sysora-signals".to_owned())
            .spawn(move || {
                for signal in signals.forever() {
                    if signal == SIGHUP {
                        handle.request_reload();
                    } else {
                        handle.request();
                    }
                }
            })
            .map_err(AgentError::Signals)?;
        Ok(shutdown)
    }

    pub fn request(&self) {
        self.state.lock().stop = true;
        self.state.changed.notify_all();
    }

    pub fn request_reload(&self) {
        self.state.lock().reload = true;
        self.state.changed.notify_all();
    }

    pub fn is_requested(&self) -> bool {
        self.state.lock().stop
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = self.state.lock();
        let (guard, _) = self
            .state
            .changed
            .wait_timeout_while(guard, timeout, |flags| !flags.stop)
            .unwrap_or_else(PoisonError::into_inner);
        guard.stop
    }

    pub fn wait_event(&self, timeout: Duration) -> Wake {
        let guard = self.state.lock();
        let (mut guard, _) = self
            .state
            .changed
            .wait_timeout_while(guard, timeout, |flags| !flags.stop && !flags.reload)
            .unwrap_or_else(PoisonError::into_inner);
        if guard.stop {
            Wake::Stop
        } else if guard.reload {
            guard.reload = false;
            Wake::Reload
        } else {
            Wake::Timeout
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use signal_hook::consts::{SIGHUP, SIGTERM};
    use signal_hook::low_level::raise;

    use super::{Shutdown, Wake};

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

    #[test]
    fn a_hangup_requests_a_reload_and_does_not_stop_the_process() {
        let shutdown = Shutdown::listen().unwrap();
        raise(SIGHUP).unwrap();
        assert_eq!(shutdown.wait_event(Duration::from_secs(10)), Wake::Reload);
        assert!(!shutdown.is_requested());
    }

    #[test]
    fn a_reload_is_reported_once_and_then_the_wait_times_out() {
        let shutdown = Shutdown::new();
        shutdown.request_reload();
        assert_eq!(shutdown.wait_event(Duration::from_secs(10)), Wake::Reload);
        assert_eq!(shutdown.wait_event(Duration::from_millis(20)), Wake::Timeout);
    }

    #[test]
    fn two_reload_requests_before_the_agent_looks_are_one_reload() {
        let shutdown = Shutdown::new();
        shutdown.request_reload();
        shutdown.request_reload();
        assert_eq!(shutdown.wait_event(Duration::from_secs(10)), Wake::Reload);
        assert_eq!(shutdown.wait_event(Duration::from_millis(20)), Wake::Timeout);
    }

    #[test]
    fn a_stop_wins_over_a_reload_that_is_waiting() {
        let shutdown = Shutdown::new();
        shutdown.request_reload();
        shutdown.request();
        assert_eq!(shutdown.wait_event(Duration::from_secs(10)), Wake::Stop);
    }

    #[test]
    fn the_plain_wait_ignores_reload_requests_and_keeps_waiting_for_a_stop() {
        let shutdown = Shutdown::new();
        let remote = shutdown.clone();
        let started = Instant::now();
        let waker = thread::spawn(move || {
            remote.request_reload();
            thread::sleep(Duration::from_millis(40));
            remote.request();
        });
        assert!(shutdown.wait(Duration::from_secs(30)));
        assert!(started.elapsed() >= Duration::from_millis(35));
        waker.join().unwrap();
    }

    #[test]
    fn a_reload_from_another_thread_wakes_the_waiter() {
        let shutdown = Shutdown::new();
        let remote = shutdown.clone();
        let started = Instant::now();
        let waker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            remote.request_reload();
        });
        assert_eq!(shutdown.wait_event(Duration::from_secs(30)), Wake::Reload);
        assert!(started.elapsed() < Duration::from_secs(5));
        waker.join().unwrap();
    }
}
