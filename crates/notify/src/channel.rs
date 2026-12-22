use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sysora_provider::{ErrorKind, ProviderError};

use crate::error::NotifyError;
use crate::event::{Event, Transition};
use crate::limiter::{RateWindow, WINDOW};
use crate::render::{View, preview, render};
use crate::retry::{backoff, unit_random};
use crate::sender::{Context, Sender};
use crate::settings::{ChannelKind, ChannelSettings};
use crate::tracker::{MAX_TRACKED, Tracker};

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Queued,
    Filtered,
    Deduplicated,
    RateLimited,
    Dropped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counters {
    pub queued: u64,
    pub sent: u64,
    pub failed: u64,
    pub retried: u64,
    pub dropped: u64,
    pub rate_limited: u64,
    pub deduplicated: u64,
    pub filtered: u64,
    pub rehearsed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChannelStats {
    pub name: String,
    pub kind: ChannelKind,
    pub dry_run: bool,
    pub queue_depth: usize,
    pub tracked: usize,
    pub evicted: u64,
    #[serde(flatten)]
    pub counters: Counters,
    pub last_error: Option<String>,
    pub last_sent_ms: Option<u64>,
    pub last_rehearsal: Option<String>,
}

struct Job {
    event: Event,
    transition: Transition,
}

struct State {
    queue: VecDeque<Job>,
    tracker: Tracker,
    window: RateWindow,
    counters: Counters,
    last_error: Option<String>,
    last_sent_ms: Option<u64>,
    last_rehearsal: Option<String>,
    stopped: bool,
}

struct Shared {
    sender: Sender,
    capacity: usize,
    state: Mutex<State>,
    wake: Condvar,
}

pub(crate) struct Channel {
    shared: Arc<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

fn tenant_allowed(tenants: &[String], tenant: &str) -> bool {
    tenants.is_empty() || tenants.iter().any(|name| name == tenant)
}

impl Channel {
    pub(crate) fn start(
        settings: ChannelSettings,
        capacity: usize,
        context: Arc<Context>,
    ) -> Result<Self, NotifyError> {
        let name = format!("sysora-notify-{}", settings.name);
        let window = RateWindow::new(settings.rate_per_minute, WINDOW);
        let sender = Sender::new(settings, context)?;
        let shared = Arc::new(Shared {
            sender,
            capacity,
            state: Mutex::new(State {
                queue: VecDeque::new(),
                tracker: Tracker::new(MAX_TRACKED),
                window,
                counters: Counters::default(),
                last_error: None,
                last_sent_ms: None,
                last_rehearsal: None,
                stopped: false,
            }),
            wake: Condvar::new(),
        });
        let worker = Arc::clone(&shared);
        let handle = std::thread::Builder::new().name(name).spawn(move || worker.run())?;
        Ok(Self { shared, handle: Mutex::new(Some(handle)) })
    }

    pub(crate) fn name(&self) -> &str {
        &self.shared.sender.settings().name
    }

    pub(crate) fn sender(&self) -> &Sender {
        &self.shared.sender
    }

    pub(crate) fn offer(&self, event: &Event, at: Instant, now_ms: u64) -> Outcome {
        let settings = self.shared.sender.settings();
        let mut state = self.shared.lock();
        if event.level < settings.min_severity || !tenant_allowed(&settings.tenants, &event.tenant)
        {
            state.counters.filtered += 1;
            return Outcome::Filtered;
        }
        let Some(transition) = state.tracker.decide(event) else {
            state.counters.deduplicated += 1;
            return Outcome::Deduplicated;
        };
        if state.queue.len() >= self.shared.capacity {
            state.counters.dropped += 1;
            return Outcome::Dropped;
        }
        if !state.window.admit(at) {
            state.counters.rate_limited += 1;
            return Outcome::RateLimited;
        }
        state.tracker.commit(event, transition, now_ms);
        state.queue.push_back(Job { event: event.clone(), transition });
        state.counters.queued += 1;
        drop(state);
        self.shared.wake.notify_all();
        Outcome::Queued
    }

    pub(crate) fn stats(&self) -> ChannelStats {
        let settings = self.shared.sender.settings();
        let state = self.shared.lock();
        ChannelStats {
            name: settings.name.clone(),
            kind: settings.kind,
            dry_run: settings.dry_run,
            queue_depth: state.queue.len(),
            tracked: state.tracker.len(),
            evicted: state.tracker.evicted(),
            counters: state.counters,
            last_error: state.last_error.clone(),
            last_sent_ms: state.last_sent_ms,
            last_rehearsal: state.last_rehearsal.clone(),
        }
    }

    pub(crate) fn stop(&self) {
        self.shared.lock().stopped = true;
        self.shared.wake.notify_all();
        self.shared.sender.cancel();
    }

    pub(crate) fn join(&self, deadline: Instant) {
        let handle = self.handle.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(handle) = handle else { return };
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        loop {
            let job = {
                let mut state = self.lock();
                loop {
                    if state.stopped {
                        return;
                    }
                    if let Some(job) = state.queue.pop_front() {
                        break job;
                    }
                    state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                }
            };
            self.deliver(&job);
        }
    }

    fn pause(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut state = self.lock();
        loop {
            if state.stopped {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            state = self.wake.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn deliver(&self, job: &Job) {
        let settings = self.sender.settings();
        let view = View::new(&job.event, self.sender.redactor());
        let body = render(settings.kind, &view, job.transition, now_ms());
        if settings.dry_run {
            self.rehearse(&view, job.transition, &body);
            return;
        }
        let mut attempt = 0;
        loop {
            match self.sender.send(&body) {
                Ok(_) => {
                    let mut state = self.lock();
                    state.counters.sent += 1;
                    state.last_sent_ms = Some(now_ms());
                    return;
                }
                Err(error) if error.kind() == ErrorKind::Cancelled => return,
                Err(error) => {
                    if !(error.kind().retryable() && attempt < settings.retries) {
                        self.fail(&error);
                        return;
                    }
                    self.lock().counters.retried += 1;
                    let wait = backoff(
                        settings.retry_backoff,
                        attempt,
                        unit_random(),
                        error.retry_after(),
                    );
                    if !self.pause(wait) {
                        return;
                    }
                    attempt += 1;
                }
            }
        }
    }

    fn rehearse(&self, view: &View, transition: Transition, body: &[u8]) {
        let settings = self.sender.settings();
        tracing::info!(
            channel = %settings.name,
            event = transition.name(),
            host = %view.host_id,
            incident = %view.incident_id,
            "dry run: the notification was rendered and not sent"
        );
        let mut state = self.lock();
        state.counters.rehearsed += 1;
        state.last_rehearsal = Some(preview(settings.kind, body));
    }

    fn fail(&self, error: &ProviderError) {
        let line = self.sender.describe(error);
        tracing::warn!(
            channel = %self.sender.settings().name,
            error = %line,
            "a notification was not delivered"
        );
        let mut state = self.lock();
        state.counters.failed += 1;
        state.last_error = Some(line);
    }
}
