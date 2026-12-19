use std::fmt;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use sysora_cloud::{Environment, Sources};
use sysora_collectors::{CapabilityChange, CollectorSet, Discontinuity};
use sysora_event_engine::SeriesStore;
use sysora_observers::{
    Finding, Incident, IncidentChange, IncidentEvent, IncidentTracker, Observer, Pipeline, Update,
};
use sysora_telemetry::{CapabilityState, Sample, Timestamp};
use tracing::{debug, info, warn};

use crate::metric::{LastTick, Vitals};
use crate::privacy::Guard;
use crate::publisher::Publisher;
use crate::recorder::Recorder;
use crate::schedule::Schedule;
use crate::status::{CollectorReport, StoreReport};
use crate::{
    AgentError, Config, ConfigError, Header, ModelsStatus, Observation, Record, Resource, Shutdown,
    Sink, SinkConfig, StatusFile, StatusReport, TickReport, TraceHeader, models,
};
use sysora_redact::SharedSampling;

pub struct AgentBuilder {
    config: Config,
    environment: Option<Environment>,
    sinks: Vec<Box<dyn Sink>>,
    observers: Vec<Box<dyn Observer>>,
    replay: Option<TraceHeader>,
}

impl AgentBuilder {
    pub fn new(config: Config) -> Self {
        Self { config, environment: None, sinks: Vec::new(), observers: Vec::new(), replay: None }
    }

    #[must_use]
    pub fn environment(mut self, environment: Environment) -> Self {
        self.environment = Some(environment);
        self
    }

    #[must_use]
    pub fn sink(mut self, sink: impl Sink + 'static) -> Self {
        self.sinks.push(Box::new(sink));
        self
    }

    #[must_use]
    pub fn observer(mut self, observer: impl Observer + 'static) -> Self {
        self.observers.push(Box::new(observer));
        self
    }

    #[must_use]
    pub fn replaying(mut self, header: &TraceHeader) -> Self {
        self.replay = Some(header.clone());
        self
    }

    pub fn build(self) -> Result<Agent, AgentError> {
        let Self { mut config, environment, sinks: extra, observers: custom, replay } = self;
        if let Some(header) = &replay {
            config.agent.interval = header.interval();
            config.sinks.clear();
            config.status.enabled = false;
            config.recorder.enabled = false;
        }
        config.validate().map_err(ConfigError::Invalid)?;
        let environment = environment
            .unwrap_or_else(|| Environment::detect(&Sources::from_process(config.paths.clone())));
        let guard = Guard::new(&config.privacy, &config.sampling).map_err(ConfigError::Invalid)?;
        let models = models::load(&config.models, config.agent.interval, &config.trust);
        let mut pipeline = config.observers.pipeline(models.loaded)?;
        for observer in custom {
            pipeline.push(observer);
        }
        let mut sinks =
            config.sinks.iter().map(SinkConfig::build).collect::<Result<Vec<_>, _>>()?;
        sinks.extend(extra);
        let status_file = config.status.enabled.then(|| StatusFile::new(&config.status.path));
        let (started_at, boot_id, resource) = if let Some(header) = &replay {
            (header.started_at, header.boot_id.clone(), header.resource.clone())
        } else {
            let started_at = Timestamp::now();
            (started_at, boot_id(started_at), resource_of(&environment))
        };
        let recorder = config
            .recorder
            .enabled
            .then(|| {
                let header = TraceHeader::new(
                    env!("CARGO_PKG_VERSION"),
                    boot_id.clone(),
                    started_at,
                    config.agent.interval,
                    resource.clone(),
                );
                Recorder::open(&config.recorder, header)
            })
            .transpose()?;
        Ok(Agent {
            resource,
            collectors: config.collectors.build(),
            store: SeriesStore::new(config.store.limits()),
            incidents: IncidentTracker::new(config.observers.incidents.clone()),
            publisher: Publisher::new(sinks),
            guard,
            models: models.status,
            status_file,
            status_failing: false,
            recorder,
            started_at,
            boot_id,
            sequence: 0,
            ticks: 0,
            last_tick: None,
            pipeline,
            environment,
            config,
        })
    }
}

impl fmt::Debug for AgentBuilder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentBuilder")
            .field("extra_sinks", &self.sinks.len())
            .field("extra_observers", &self.observers.len())
            .field("replaying", &self.replay.is_some())
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}

pub struct Agent {
    config: Config,
    environment: Environment,
    resource: Resource,
    collectors: CollectorSet,
    store: SeriesStore,
    pipeline: Pipeline,
    incidents: IncidentTracker,
    publisher: Publisher,
    guard: Guard,
    models: ModelsStatus,
    status_file: Option<StatusFile>,
    status_failing: bool,
    recorder: Option<Recorder>,
    started_at: Timestamp,
    boot_id: String,
    sequence: u64,
    ticks: u64,
    last_tick: Option<TickReport>,
}

impl Agent {
    pub fn builder(config: Config) -> AgentBuilder {
        AgentBuilder::new(config)
    }

    pub fn new(config: Config) -> Result<Self, AgentError> {
        AgentBuilder::new(config).build()
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    pub fn resource(&self) -> &Resource {
        &self.resource
    }

    pub fn sampling(&self) -> &SharedSampling {
        self.guard.sampling()
    }

    pub fn models(&self) -> &ModelsStatus {
        &self.models
    }

    pub fn store(&self) -> &SeriesStore {
        &self.store
    }

    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    pub fn last_tick(&self) -> Option<&TickReport> {
        self.last_tick.as_ref()
    }

    pub fn open_incidents(&self) -> impl Iterator<Item = &Incident> {
        self.incidents.open_incidents()
    }

    pub fn status(&self, at: Timestamp) -> StatusReport {
        self.snapshot(at, true)
    }

    pub fn tick(&mut self, at: Timestamp) -> TickReport {
        let started = Instant::now();
        let collection = self.collectors.collect(&self.config.paths, at);
        let mut collector_errors = 0;
        for failure in collection.failures.iter().filter(|failure| !failure.unavailable) {
            collector_errors += 1;
            warn!(collector = failure.collector, message = %failure.message, "a collector failed");
        }
        collection.changes.iter().for_each(log_capability_change);
        let mut samples = collection.samples;
        samples.extend(self.vitals().samples(at));
        if let Some(recorder) = &mut self.recorder {
            recorder.record(at, &samples, &collection.discontinuities);
        }
        self.analyze(at, &samples, &collection.discontinuities, collector_errors, started)
    }

    pub fn replay(&mut self, observation: &Observation) -> TickReport {
        let started = Instant::now();
        self.analyze(observation.at, &observation.samples, &observation.discontinuities, 0, started)
    }

    fn analyze(
        &mut self,
        at: Timestamp,
        samples: &[Sample],
        interruptions: &[Discontinuity],
        collector_errors: usize,
        started: Instant,
    ) -> TickReport {
        for discontinuity in interruptions {
            self.store.interrupt(&discontinuity.key, at, discontinuity.reason);
        }
        let discontinuities = interruptions.len();
        self.store.ingest(samples);
        let interval = self.config.agent.interval;
        let update = Update::new(at, samples, &self.store).max_age(interval + interval / 2);
        let output = self.pipeline.observe(&update);
        self.store.ingest(&output.samples);
        for fault in &output.faults {
            warn!(observer = %fault.observer, message = %fault.message, "an observer failed");
        }
        let events = self.incidents.record(at, &output.findings);
        events.iter().for_each(log_incident);
        let observer_faults = output.faults.len();
        let findings = output.findings.len();
        let incident_events = events.len();
        let records = self.records(output.findings, events);
        let sink_errors = self.publisher.publish(&records);
        self.store.evict_stale(at, self.config.store.stale_after);
        self.ticks += 1;
        let report = TickReport {
            at,
            samples: samples.len(),
            findings,
            incident_events,
            collector_errors,
            discontinuities,
            observer_faults,
            sink_errors,
            duration: started.elapsed(),
        };
        self.last_tick = Some(report);
        self.write_status(at, true);
        debug!(
            samples = report.samples,
            findings = report.findings,
            incident_events = report.incident_events,
            duration_micros = u64::try_from(report.duration.as_micros()).unwrap_or(u64::MAX),
            "round complete"
        );
        report
    }

    pub fn run(&mut self, shutdown: &Shutdown) {
        info!(
            version = env!("CARGO_PKG_VERSION"),
            interval = ?self.config.agent.interval,
            environment = %self.environment.summary(),
            observers = self.pipeline.len(),
            sinks = self.publisher.len(),
            "the agent started"
        );
        self.write_status(Timestamp::now(), true);
        let mut schedule = Schedule::new(Instant::now(), self.config.agent.interval);
        while !shutdown.wait(schedule.due_in(Instant::now())) {
            self.tick(Timestamp::now());
            if schedule.advance(Instant::now()) {
                warn!(interval = ?self.config.agent.interval, "a round took longer than the interval, missed rounds were skipped");
            }
        }
        self.stop();
    }

    pub fn stop(&mut self) {
        self.publisher.flush();
        self.write_status(Timestamp::now(), false);
        info!(ticks = self.ticks, "the agent stopped");
    }

    fn vitals(&self) -> Vitals {
        let stats = self.pipeline.stats();
        let totals = self.store.totals();
        Vitals {
            last_tick: self.last_tick.map(|tick| LastTick {
                duration: tick.duration,
                collector_errors: tick.collector_errors,
            }),
            series: self.store.len(),
            samples_rejected: totals
                .rejected_by_series_limit
                .saturating_add(totals.rejected_not_finite)
                .saturating_add(totals.rejected_out_of_order),
            sink_errors: self.publisher.errors(),
            observer_faults: stats.iter().map(|observer| observer.faults).sum(),
            observers_disabled: stats.iter().filter(|observer| observer.disabled).count(),
            open_incidents: self.incidents.open_count(),
            models_loaded: self.models.loaded_count(),
            models_rejected: self.models.rejected_count(),
        }
    }

    fn header(&mut self) -> Header {
        self.sequence += 1;
        Header::new(self.boot_id.clone(), self.sequence)
    }

    fn records(&mut self, findings: Vec<Finding>, events: Vec<IncidentEvent>) -> Vec<Record> {
        let mut records = Vec::with_capacity(findings.len() + events.len());
        let now = Instant::now();
        for finding in findings {
            if !self.guard.admit(&finding, now) {
                continue;
            }
            let header = self.header();
            let record = Record::Finding { header, resource: self.resource.clone(), finding };
            records.push(self.guard.scrub(record));
        }
        for event in events {
            let header = self.header();
            let record = Record::Incident { header, resource: self.resource.clone(), event };
            records.push(self.guard.scrub(record));
        }
        records
    }

    fn snapshot(&self, at: Timestamp, running: bool) -> StatusReport {
        StatusReport {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            running,
            pid: Some(process::id()),
            started_at: self.started_at,
            updated_at: at,
            interval: self.config.agent.interval,
            ticks: self.ticks,
            environment: self.environment.clone(),
            last_tick: self.last_tick,
            collectors: self.collectors.status().iter().map(CollectorReport::from).collect(),
            capabilities: self.collectors.capabilities().reports(),
            observers: self.pipeline.stats(),
            models: self.models.clone(),
            sinks: self.publisher.statuses(),
            recorder: self.recorder.as_ref().map(Recorder::status),
            store: StoreReport::of(&self.store),
            incidents: self
                .incidents
                .open_incidents()
                .cloned()
                .map(|incident| self.guard.scrub_incident(incident))
                .collect(),
            privacy: self.guard.status(),
            sampling: self.guard.sampling().snapshot(),
        }
    }

    fn write_status(&mut self, at: Timestamp, running: bool) {
        let Some(file) = &self.status_file else {
            return;
        };
        let outcome = file.write(&self.snapshot(at, running));
        match outcome {
            Ok(()) if self.status_failing => {
                info!(path = %self.status_path(), "the status file is writable again");
                self.status_failing = false;
            }
            Err(error) if !self.status_failing => {
                warn!(%error, "the status file cannot be written, health probes will fail");
                self.status_failing = true;
            }
            _ => {}
        }
    }

    fn status_path(&self) -> String {
        self.status_file.as_ref().map(|file| file.path().display().to_string()).unwrap_or_default()
    }
}

impl fmt::Debug for Agent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Agent")
            .field("ticks", &self.ticks)
            .field("environment", &self.environment)
            .field("pipeline", &self.pipeline)
            .field("series", &self.store.len())
            .finish_non_exhaustive()
    }
}

fn resource_of(environment: &Environment) -> Resource {
    let mut resource: Resource = environment
        .labels()
        .iter()
        .map(|label| (label.key().to_owned(), label.value().to_owned()))
        .collect();
    resource.insert("service.name".to_owned(), "sysora-agent".to_owned());
    resource.insert("service.version".to_owned(), env!("CARGO_PKG_VERSION").to_owned());
    resource
}

fn boot_id(started_at: Timestamp) -> String {
    static BOOTS: AtomicU64 = AtomicU64::new(0);
    let boot = BOOTS.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}-{boot:x}", started_at.as_unix_millis(), process::id())
}

fn log_capability_change(change: &CapabilityChange) {
    let source = change.source.as_str();
    let signal = change.signal.as_ref().map(ToString::to_string);
    let from = change.from.as_ref().map(ToString::to_string);
    let reason = change.reason.as_ref().map(ToString::to_string);
    if signal.is_some() {
        debug!(source, signal, state = %change.state, from, reason, "a signal changed state");
        return;
    }
    match (change.from.as_ref(), change.state) {
        (None, CapabilityState::Available) => {
            debug!(source, signal, "a capability was registered");
        }
        (Some(_), CapabilityState::Available) => {
            info!(source, signal, from, "a capability recovered");
        }
        (_, CapabilityState::Unsupported | CapabilityState::Disabled) => {
            info!(source, signal, state = %change.state, reason, "a capability is not available");
        }
        _ => {
            warn!(source, signal, state = %change.state, from, reason, "a capability is impaired");
        }
    }
}

fn log_incident(event: &IncidentEvent) {
    let incident = &event.incident;
    let domain = incident.domain.as_str();
    match event.change {
        IncidentChange::Opened => {
            info!(incident = %incident.id, domain, severity = ?incident.severity, "incident opened");
        }
        IncidentChange::Updated => {
            debug!(incident = %incident.id, domain, severity = ?incident.severity, "incident updated");
        }
        IncidentChange::Resolved => {
            info!(incident = %incident.id, domain, peak = ?incident.peak_severity, "incident resolved");
        }
    }
}
