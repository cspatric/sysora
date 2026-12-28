use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sysora_agent::{HubConfig, Redaction};
use sysora_redact::PrivacySettings;
use sysora_spool::Spool;

use crate::clock::{Clock, SystemClock};
use crate::dialer::{Dialer, TlsDialer};
use crate::error::UplinkError;
use crate::feed::HubOutbound;
use crate::metric::HubVitals;
use crate::queue::Queue;
use crate::redact::{Passthrough, Redactor, Strict};
use crate::settings::UplinkSettings;
use crate::sink::HubSink;
use crate::stats::{Description, Shared, UplinkStats};
use crate::worker::Worker;

const STOP_WAIT: Duration = Duration::from_secs(3);
const THREAD_NAME: &str = "sysora-uplink";
const THREAD_STACK: usize = 1024 * 1024;

pub struct Uplink {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

pub struct Parts {
    pub sink: HubSink,
    pub vitals: HubVitals,
    pub outbound: HubOutbound,
    pub uplink: Uplink,
}

impl fmt::Debug for Parts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Parts").finish_non_exhaustive()
    }
}

impl fmt::Debug for Uplink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Uplink")
            .field("running", &self.thread.is_some())
            .finish_non_exhaustive()
    }
}

pub fn start(
    settings: UplinkSettings,
    dialer: Box<dyn Dialer>,
    clock: Arc<dyn Clock>,
    redactor: Box<dyn Redactor>,
) -> Result<Parts, UplinkError> {
    settings.validate()?;
    let spool = Spool::open(settings.spool.clone())?;
    let shared =
        Arc::new(Shared::new(Queue::new(settings.queue_max_records, settings.queue_max_bytes)));
    let redactor: Arc<dyn Redactor> = Arc::from(redactor);
    let sink =
        HubSink::new(Arc::clone(&shared), Arc::clone(&redactor), settings.max_record_bytes());
    let vitals = HubVitals::new(Arc::clone(&shared));
    let outbound = HubOutbound::new(Arc::clone(&shared), redactor, settings.feed.clone());
    let worker = Worker::new(settings, Arc::clone(&shared), spool, dialer, clock);
    let thread = thread::Builder::new()
        .name(THREAD_NAME.to_owned())
        .stack_size(THREAD_STACK)
        .spawn(move || worker.run())
        .map_err(UplinkError::Spawn)?;
    Ok(Parts { sink, vitals, outbound, uplink: Uplink { shared, thread: Some(thread) } })
}

pub fn start_from_config(
    config: &HubConfig,
    privacy: &PrivacySettings,
    agent_version: &str,
) -> Result<Parts, UplinkError> {
    let settings = UplinkSettings::from_config_with(config, privacy, agent_version);
    let dialer = TlsDialer::new(
        &config.address,
        config.tls_name(),
        config.connect_timeout,
        config.io_timeout,
        settings.ceiling,
    );
    let redactor: Box<dyn Redactor> = match config.redaction {
        Redaction::Strict => Box::new(Strict),
        Redaction::None => Box::new(Passthrough),
    };
    start(settings, Box::new(dialer), Arc::new(SystemClock), redactor)
}

impl Uplink {
    #[must_use]
    pub fn stats(&self) -> UplinkStats {
        self.shared.snapshot()
    }

    pub fn describe(&self, boot_id: &str, resource: &BTreeMap<String, String>) {
        self.shared
            .describe(Description { boot_id: boot_id.to_owned(), resource: resource.clone() });
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.shared.queue.close();
        let Some(handle) = self.thread.take() else {
            return;
        };
        let deadline = Instant::now() + STOP_WAIT;
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

impl Drop for Uplink {
    fn drop(&mut self) {
        self.shutdown();
    }
}
