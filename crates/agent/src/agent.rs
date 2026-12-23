use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use sysora_cloud::{Environment, Sources};
use sysora_collectors::{CapabilityChange, CollectorSet, Discontinuity, HostEvent};
use sysora_event_engine::{Quotas, SeriesStore, TierStore};
use sysora_models::ModelEntry;
use sysora_observers::{
    Finding, Incident, IncidentChange, IncidentEvent, IncidentTracker, Observer, ObserverStats,
    Pipeline, SHADOW_OBSERVER, Update,
};
use sysora_telemetry::{CapabilityState, Sample, Timestamp, count_as_f64, lossy_f64};
use tracing::{debug, info, warn};

use crate::announce::finding_of;
use crate::caps::{self, Caps};
use crate::history::{self, Baselines};
use crate::investigation::Investigations;
use crate::learned::Persistence;
use crate::meter::SelfMeter;
use crate::metric::{
    BUDGET_RATIO, GovernorVitals, Labeled, LastTick, MODEL_INFERENCES_TOTAL, MODEL_LATENCY_SECONDS,
    SINK_DROPPED_TOTAL, SINK_LATENCY_SECONDS, SINK_QUEUE_DEPTH, TierVitals, Vitals,
};
use crate::models::MODEL_PREFIX;
use crate::outbound::Outbound;
use crate::planner::Planner;
use crate::privacy::Guard;
use crate::profile::{Profile, Stage, Stopwatch};
use crate::publisher::Publisher;
use crate::recorder::Recorder;
use crate::reload::{ReloadSource, ReloadState, Retired};
use crate::schedule::Schedule;
use crate::shutdown::Wake;
use crate::status::{CollectorReport, GovernorStatus, Measured, Shed, SourceSchedule, StoreReport};
use crate::{
    AgentError, Change, Config, ConfigError, ExitRequest, Governor, Header, Level, ModelsStatus,
    Observation, Reading, Record, Resource, Shutdown, Sink, SinkConfig, StatusFile, StatusReport,
    TickReport, TraceHeader, models,
};
use sysora_redact::SharedSampling;

mod reload;

const AGENT_OWNER: &str = "agent";
const OBSERVERS_OWNER: &str = "observers";
pub(crate) const RECENT_CHANGES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exit {
    Signal,
    Governor(ExitRequest),
}

pub struct AgentBuilder {
    config: Config,
    environment: Option<Environment>,
    sinks: Vec<Box<dyn Sink>>,
    observers: Vec<Box<dyn Observer>>,
    replay: Option<TraceHeader>,
    reloader: Option<ReloadSource>,
    outbound: Option<Box<dyn Outbound>>,
}

impl AgentBuilder {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            environment: None,
            sinks: Vec::new(),
            observers: Vec::new(),
            replay: None,
            reloader: None,
            outbound: None,
        }
    }

    #[must_use]
    pub fn outbound(mut self, outbound: impl Outbound + 'static) -> Self {
        self.outbound = Some(Box::new(outbound));
        self
    }

    #[must_use]
    pub fn reloader(
        mut self,
        source: impl FnMut() -> Result<Config, String> + Send + 'static,
    ) -> Self {
        self.reloader = Some(Box::new(source));
        self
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
        let Self {
            mut config,
            environment,
            sinks: extra,
            observers: custom,
            replay,
            reloader,
            mut outbound,
        } = self;
        if let Some(header) = &replay {
            config.agent.interval = header.interval();
            config.sinks.clear();
            config.store.baselines.enabled = false;
            config.status.enabled = false;
            config.recorder.enabled = false;
            config.budget.governor = false;
        }
        config.validate().map_err(ConfigError::Invalid)?;
        let environment = environment
            .unwrap_or_else(|| Environment::detect(&Sources::from_process(config.paths.clone())));
        let guard = Guard::new(&config.privacy, &config.sampling).map_err(ConfigError::Invalid)?;
        let models = models::load(&config.models, config.agent.interval, &config.trust);
        let (mut learned, entries) = Persistence::start(&config.models, replay.is_some());
        let policy = config.models.policy(config.agent.interval, entries);
        let (mut pipeline, restored) = config.observers.pipeline_with(models.loaded, policy)?;
        learned.note(restored);
        let configured_observers = pipeline.len();
        for observer in custom {
            pipeline.push(observer);
        }
        let mut sinks =
            config.sinks.iter().map(SinkConfig::build).collect::<Result<Vec<_>, _>>()?;
        let configured_sinks = sinks.len();
        sinks.extend(extra);
        let publisher = Publisher::new(sinks, &config.flow).map_err(AgentError::Workers)?;
        let status_file = config.status.enabled.then(|| StatusFile::new(&config.status.path));
        let (started_at, boot_id, resource) = if let Some(header) = &replay {
            (header.started_at, header.boot_id.clone(), header.resource.clone())
        } else {
            let started_at = Timestamp::now();
            (started_at, boot_id(started_at), resource_of(&environment))
        };
        let recorder = open_recorder(&config, &boot_id, started_at, &resource)?;
        if let Some(outbound) = &mut outbound {
            outbound.attach(&boot_id, &resource);
        }
        let mut collectors = config.collectors.build();
        let (mut store, tiers, baselines) = history_of(&config)?;
        let mut planner =
            Planner::new(collectors.sources(), &config.schedule, config.agent.interval);
        planner.apply(Level::Normal, &mut collectors, &mut store);
        let governor =
            Governor::new(&config.budget, config.agent.interval, models.status.used_bytes());
        let mut caps = Caps::default();
        declare_caps(&mut caps, &config);
        Ok(Agent {
            resource,
            collectors,
            store,
            incidents: IncidentTracker::new(config.observers.incidents.clone()),
            publisher,
            guard,
            models: models.status,
            status_file,
            status_failing: false,
            recorder,
            investigations: if replay.is_some() { None } else { Investigations::new(&config) },
            outbound,
            started_at,
            boot_id,
            sequence: 0,
            ticks: 0,
            last_tick: None,
            pipeline,
            environment,
            meter: SelfMeter::new(config.paths.clone()),
            planner,
            governor,
            profile: Profile::default(),
            caps,
            models_seen: BTreeMap::new(),
            changes: VecDeque::new(),
            models_paused: false,
            sink_errors_seen: 0,
            stopped_reason: None,
            reloader,
            reload: ReloadState::default(),
            tiers,
            baselines,
            retired: Retired::default(),
            model_entries: models.entries,
            learned,
            configured_observers,
            configured_sinks,
            replaying: replay.is_some(),
            config,
        })
    }
}

fn open_recorder(
    config: &Config,
    boot_id: &str,
    started_at: Timestamp,
    resource: &Resource,
) -> Result<Option<Recorder>, AgentError> {
    let recorder = config
        .recorder
        .enabled
        .then(|| {
            let header = TraceHeader::new(
                env!("CARGO_PKG_VERSION"),
                boot_id.to_owned(),
                started_at,
                config.agent.interval,
                resource.clone(),
            );
            Recorder::open(&config.recorder, header)
        })
        .transpose()?;
    Ok(recorder)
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
    investigations: Option<Investigations>,
    outbound: Option<Box<dyn Outbound>>,
    started_at: Timestamp,
    boot_id: String,
    sequence: u64,
    ticks: u64,
    last_tick: Option<TickReport>,
    meter: SelfMeter,
    planner: Planner,
    governor: Governor,
    profile: Profile,
    caps: Caps,
    models_seen: BTreeMap<String, u64>,
    changes: VecDeque<Change>,
    models_paused: bool,
    sink_errors_seen: u64,
    stopped_reason: Option<String>,
    reloader: Option<ReloadSource>,
    reload: ReloadState,
    tiers: Option<TierStore>,
    baselines: Baselines,
    retired: Retired,
    model_entries: Vec<ModelEntry>,
    learned: Persistence,
    configured_observers: usize,
    configured_sinks: usize,
    replaying: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Emitted {
    findings: usize,
    incident_events: usize,
    sink_errors: usize,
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

    pub fn boot_id(&self) -> &str {
        &self.boot_id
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

    pub fn governor(&self) -> &Governor {
        &self.governor
    }

    pub fn level(&self) -> Level {
        self.governor.level()
    }

    pub fn request_collection(&mut self, collector: &str) -> bool {
        self.collectors.request(collector)
    }

    pub fn tick(&mut self, at: Timestamp) -> TickReport {
        let started = Instant::now();
        let interval = self.config.agent.interval;
        let collecting = Stopwatch::start();
        let collection = self.collectors.collect(&self.config.paths, at);
        self.profile.record(Stage::Collect, collecting.lap(), interval);
        let mut collector_errors = 0;
        for failure in collection.failures.iter().filter(|failure| !failure.unavailable) {
            collector_errors += 1;
            warn!(collector = failure.collector, message = %failure.message, "a collector failed");
        }
        collection.changes.iter().for_each(log_capability_change);
        collection.events.iter().for_each(log_host_event);
        for capped in &collection.capped {
            if let Some(cap) = collector_cap(capped.collector) {
                self.caps.add(cap, u64::try_from(capped.not_measured).unwrap_or(u64::MAX));
            }
        }
        if let Some(investigations) = &mut self.investigations {
            investigations.feed(&collection.scans, at);
        }
        let mut owners: Vec<(&'static str, usize)> = collection
            .runs
            .iter()
            .filter(|run| run.samples > 0)
            .map(|run| (run.collector, run.samples))
            .collect();
        let discontinuities = collection.discontinuities;
        let mut samples = collection.samples;
        let vitals = self.vitals().samples(at);
        owners.push((AGENT_OWNER, vitals.len()));
        samples.extend(vitals);
        if let Some(recorder) = &mut self.recorder {
            recorder.record(at, &samples, &discontinuities);
        }
        let mut report =
            self.analyze(at, &samples, &owners, &discontinuities, collector_errors, started);
        self.settle(at, &mut report);
        if let Some(investigations) = &mut self.investigations {
            let finished = investigations.advance(at, self.incidents.open_incidents(), &samples);
            if let Some(outbound) = &mut self.outbound {
                for case in &finished {
                    outbound.case_file(case, at);
                }
            }
        }
        report
    }

    pub fn replay(&mut self, observation: &Observation) -> TickReport {
        let started = Instant::now();
        let report = self.analyze(
            observation.at,
            &observation.samples,
            &[],
            &observation.discontinuities,
            0,
            started,
        );
        self.last_tick = Some(report);
        self.write_status(observation.at, true);
        report
    }

    fn analyze(
        &mut self,
        at: Timestamp,
        samples: &[Sample],
        owners: &[(&str, usize)],
        interruptions: &[Discontinuity],
        collector_errors: usize,
        started: Instant,
    ) -> TickReport {
        let interval = self.config.agent.interval;
        let storing = Stopwatch::start();
        for discontinuity in interruptions {
            self.store.interrupt(&discontinuity.key, at, discontinuity.reason);
        }
        let discontinuities = interruptions.len();
        self.ingest(samples, owners);
        if let Some(tiers) = &mut self.tiers {
            history::record(tiers, samples);
        }
        let mut store_lap = storing.lap();
        let evaluating = Stopwatch::start();
        let update = Update::new(at, samples, &self.store).max_age(interval + interval / 2);
        let output = self.pipeline.observe(&update);
        self.store.ingest_owned(OBSERVERS_OWNER, &output.samples);
        for fault in &output.faults {
            warn!(observer = %fault.observer, message = %fault.message, "an observer failed");
        }
        let (shadows, live): (Vec<Finding>, Vec<Finding>) =
            output.findings.into_iter().partition(|finding| finding.observer == SHADOW_OBSERVER);
        let events = self.incidents.record(at, &live);
        events.iter().for_each(log_incident);
        let observer_faults = output.faults.len();
        let findings = live.len();
        let incident_events = events.len();
        self.profile.record(Stage::Evaluate, evaluating.lap(), interval);
        let delivering = Stopwatch::start();
        let records = self.records(live, shadows, events);
        self.publisher.publish(&records);
        let workers = self.publisher.take_worker_cpu();
        self.profile.record_with(Stage::Deliver, delivering.lap(), workers, interval);
        let sink_errors = self.take_sink_errors();
        let evicting = Stopwatch::start();
        self.store.evict_stale(at, self.config.store.stale_after);
        store_lap = store_lap.plus(evicting.lap());
        self.profile.record(Stage::Store, store_lap, interval);
        self.count_caps();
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
        debug!(
            samples = report.samples,
            findings = report.findings,
            incident_events = report.incident_events,
            duration_micros = u64::try_from(report.duration.as_micros()).unwrap_or(u64::MAX),
            "round complete"
        );
        report
    }

    fn ingest(&mut self, samples: &[Sample], owners: &[(&str, usize)]) {
        let mut rest = samples;
        for (owner, count) in owners {
            let (batch, tail) = rest.split_at(rest.len().min(*count));
            self.store.ingest_owned(owner, batch);
            rest = tail;
        }
        self.store.ingest(rest);
    }

    fn take_sink_errors(&mut self) -> usize {
        let errors = self.publisher.errors();
        let fresh = errors.saturating_sub(self.sink_errors_seen);
        self.sink_errors_seen = errors;
        usize::try_from(fresh).unwrap_or(usize::MAX)
    }

    fn count_caps(&mut self) {
        let totals = self.store.totals();
        self.caps.raise_to(caps::STORE_SERIES, totals.rejected_by_series_limit);
        self.caps.raise_to(caps::STORE_OWNER_QUOTA, totals.rejected_by_owner_quota);
        self.caps.raise_to(caps::SINK_QUEUE, self.publisher.dropped());
        if let Some(tiers) = &self.tiers {
            self.caps.raise_to(caps::TIER_SERIES, tiers.totals().rejected_series);
        }
    }

    fn settle(&mut self, at: Timestamp, report: &mut TickReport) {
        let usage = self.meter.read(at);
        let reading = Reading {
            cpu_seconds: usage.cpu_seconds,
            wall: usage.wall,
            rss_bytes: usage.rss_bytes,
            round: report.duration,
            queue_fill: self.publisher.fullest(),
        };
        if let Some(change) = self.governor.observe(&reading, at) {
            let emitted = self.announce(change, at);
            report.findings += emitted.findings;
            report.incident_events += emitted.incident_events;
            report.sink_errors += emitted.sink_errors;
        }
        if let Some(tiers) = &self.tiers {
            self.baselines.save_if_due(tiers, at);
        }
        let pipeline = &self.pipeline;
        self.learned.save_if_due(at, || pipeline.learned());
        self.last_tick = Some(*report);
        let writing = Stopwatch::start();
        self.write_status(at, true);
        self.publish_status(at);
        self.profile.record(Stage::Status, writing.lap(), self.config.agent.interval);
    }

    fn publish_status(&mut self, at: Timestamp) {
        let due =
            self.outbound.as_mut().is_some_and(|outbound| outbound.status_due(Instant::now()));
        if !due {
            return;
        }
        let report = self.snapshot(at, true);
        if let Some(outbound) = &mut self.outbound {
            outbound.status(&report, at);
        }
    }

    fn announce(&mut self, change: Change, at: Timestamp) -> Emitted {
        log_level_change(&change);
        self.apply_level(change.to);
        let finding = finding_of(&change);
        if self.changes.len() >= RECENT_CHANGES {
            self.changes.pop_front();
        }
        self.changes.push_back(change);
        self.emit(at, vec![finding])
    }

    fn emit(&mut self, at: Timestamp, findings: Vec<Finding>) -> Emitted {
        let events = self.incidents.record(at, &findings);
        events.iter().for_each(log_incident);
        let emitted =
            Emitted { findings: findings.len(), incident_events: events.len(), sink_errors: 0 };
        let records = self.records(findings, Vec::new(), events);
        self.publisher.publish(&records);
        Emitted { sink_errors: self.take_sink_errors(), ..emitted }
    }

    fn apply_level(&mut self, level: Level) {
        let applied = self.planner.apply(level, &mut self.collectors, &mut self.store);
        if let Some(tiers) = &mut self.tiers {
            if level.keeps_tiers() {
                tiers.resume();
            } else {
                tiers.suspend();
            }
        }
        let pause_models = !level.runs_models();
        if pause_models != self.models_paused {
            self.pipeline.set_paused(MODEL_PREFIX, pause_models);
            self.models_paused = pause_models;
        }
        debug!(level = %level, changed = applied.changed, paused = applied.paused, "the plan was applied");
    }

    pub fn run(&mut self, shutdown: &Shutdown) -> Exit {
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
        let exit = loop {
            match shutdown.wait_event(schedule.due_in(Instant::now())) {
                Wake::Stop => break Exit::Signal,
                Wake::Reload => {
                    self.reload_from_source(Timestamp::now());
                    continue;
                }
                Wake::Timeout => {}
            }
            self.tick(Timestamp::now());
            if let Some(request) = self.governor.exit_request() {
                warn!(reason = %request.reason, "the governor asked the agent to stop");
                break Exit::Governor(request.clone());
            }
            if schedule.advance(Instant::now()) {
                warn!(interval = ?self.config.agent.interval, "a round took longer than the interval, missed rounds were skipped");
            }
        };
        if let Exit::Governor(request) = &exit {
            self.stopped_reason = Some(request.reason.clone());
        }
        self.stop();
        exit
    }

    pub fn stop(&mut self) {
        self.publisher.flush();
        if let Some(tiers) = &self.tiers {
            self.baselines.save(tiers, Timestamp::now());
        }
        self.learned.save(Timestamp::now(), self.pipeline.learned());
        self.write_status(Timestamp::now(), false);
        info!(ticks = self.ticks, "the agent stopped");
    }

    fn vitals(&mut self) -> Vitals {
        let stats = self.pipeline.stats();
        let totals = self.store.totals();
        let mut labeled = self.profile.labeled();
        labeled.extend(self.caps.labeled());
        labeled.extend(self.flow_labeled());
        labeled.extend(self.model_labeled(&stats));
        labeled.extend(self.budget_labeled());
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
            observer_faults: stats
                .iter()
                .map(|observer| observer.faults)
                .fold(self.retired.faults(), u64::saturating_add),
            observers_disabled: stats.iter().filter(|observer| observer.disabled).count(),
            open_incidents: self.incidents.open_count(),
            models_loaded: self.models.loaded_count(),
            models_rejected: self.models.rejected_count(),
            governor: Some(GovernorVitals {
                level: self.governor.level().number(),
                transitions: self.governor.transitions(),
            }),
            sources_paused: self.paused_sources(),
            reloads: self.reload.status.attempts,
            reload_failures: self.reload.status.failures,
            tiers: self.tiers.as_ref().map(|tiers| TierVitals {
                series: tiers.series_count(),
                bytes: tiers.used_bytes(),
            }),
            baseline_saves: self.baselines.saves(),
            labeled,
        }
    }

    fn paused_sources(&self) -> usize {
        self.collectors.status().iter().filter(|status| status.pause.is_some()).count()
    }

    fn flow_labeled(&self) -> Vec<Labeled> {
        let mut labeled = Vec::new();
        for flow in self.publisher.flows() {
            labeled.push(Labeled::new(
                &SINK_QUEUE_DEPTH,
                "sink",
                flow.name.clone(),
                count_as_f64(flow.depth),
            ));
            labeled.push(Labeled::new(
                &SINK_DROPPED_TOTAL,
                "sink",
                flow.name.clone(),
                lossy_f64(flow.dropped),
            ));
            if let Some(micros) = flow.last_latency_micros {
                labeled.push(Labeled::new(
                    &SINK_LATENCY_SECONDS,
                    "sink",
                    flow.name,
                    lossy_f64(micros) / 1_000_000.0,
                ));
            }
        }
        labeled
    }

    fn model_labeled(&mut self, stats: &[ObserverStats]) -> Vec<Labeled> {
        let mut labeled = Vec::new();
        for observer in stats {
            let Some(id) = observer.name.strip_prefix(MODEL_PREFIX) else {
                continue;
            };
            let inferences = self.retired.inferences_of(id).saturating_add(observer.evaluated);
            labeled.push(Labeled::new(&MODEL_INFERENCES_TOTAL, "model", id, lossy_f64(inferences)));
            let before = self.models_seen.insert(observer.name.clone(), observer.evaluated);
            if before.is_some_and(|seen| observer.evaluated > seen) {
                labeled.push(Labeled::new(
                    &MODEL_LATENCY_SECONDS,
                    "model",
                    id,
                    lossy_f64(observer.last_duration_micros) / 1_000_000.0,
                ));
            }
        }
        labeled
    }

    fn budget_labeled(&self) -> Vec<Labeled> {
        let Some(window) = self.governor.last_window() else {
            return Vec::new();
        };
        let limits = self.governor.limits();
        let queue = window.queue_fill / limits.queue_fill.max(f64::MIN_POSITIVE);
        [
            ("cpu", window.cpu_ratio),
            ("memory", window.memory_ratio),
            ("round", Some(window.round_ratio)),
            ("queue", Some(queue)),
        ]
        .into_iter()
        .filter_map(|(resource, ratio)| {
            ratio.map(|ratio| Labeled::new(&BUDGET_RATIO, "resource", resource, ratio))
        })
        .collect()
    }

    fn header(&mut self) -> Header {
        self.sequence += 1;
        Header::new(self.boot_id.clone(), self.sequence)
    }

    fn records(
        &mut self,
        findings: Vec<Finding>,
        shadows: Vec<Finding>,
        events: Vec<IncidentEvent>,
    ) -> Vec<Record> {
        let mut records = Vec::with_capacity(findings.len() + shadows.len() + events.len());
        let now = Instant::now();
        for finding in shadows {
            let header = self.header();
            let record = Record::Shadow { header, resource: self.resource.clone(), finding };
            records.push(self.guard.scrub(record));
        }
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
        let interval = self.config.agent.interval;
        let collectors = self.collectors.status();
        StatusReport {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            running,
            pid: Some(process::id()),
            started_at: self.started_at,
            updated_at: at,
            interval,
            ticks: self.ticks,
            environment: self.environment.clone(),
            last_tick: self.last_tick,
            collectors: collectors.iter().map(CollectorReport::from).collect(),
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
            governor: Some(self.governor_status()),
            schedule: collectors
                .iter()
                .map(|status| SourceSchedule::of(status, interval))
                .collect(),
            flow: self.publisher.flows(),
            stages: self.profile.reports(),
            caps: self.caps.reports(),
            stopped_reason: self.stopped_reason.clone(),
            reload: (self.reload.status.attempts > 0).then(|| self.reload.status.clone()),
            history: self.tiers.as_ref().map(|tiers| self.baselines.report(tiers)),
            calibration: self.learned.status(self.pipeline.calibration()),
            privacy: self.guard.status(),
            sampling: self.guard.sampling().snapshot(),
        }
    }

    fn governor_status(&self) -> GovernorStatus {
        GovernorStatus {
            report: self.governor.report(),
            measured: Measured {
                cpu: self.meter.measures_cpu(),
                memory: self.meter.measures_memory(),
            },
            shed: Shed {
                models: self.models_paused,
                tiers: self.tiers.as_ref().is_some_and(TierStore::is_suspended),
            },
            recent: self.changes.iter().cloned().collect(),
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

fn history_of(config: &Config) -> Result<(SeriesStore, Option<TierStore>, Baselines), AgentError> {
    let mut store = SeriesStore::new(config.store.limits());
    if config.store.owner_quota > 0 {
        store.set_quotas(Quotas::per_owner(config.store.owner_quota));
    }
    let mut tiers = config
        .store
        .tiers
        .enabled
        .then(|| TierStore::new(config.store.tiers.tier_config()))
        .transpose()
        .map_err(|error| ConfigError::Invalid(crate::ConfigProblem::Tiers(error.to_string())))?;
    let baselines = Baselines::start(&config.store.baselines, tiers.as_mut(), Timestamp::now());
    Ok((store, tiers, baselines))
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

fn declare_caps(caps: &mut Caps, config: &Config) {
    let limit = |value: usize| u64::try_from(value).unwrap_or(u64::MAX);
    caps.declare(caps::STORE_SERIES, limit(config.store.max_series));
    caps.declare(caps::SINK_QUEUE, limit(config.flow.sink_queue_records));
    if config.store.owner_quota > 0 {
        caps.declare(caps::STORE_OWNER_QUOTA, limit(config.store.owner_quota));
    }
    if config.store.tiers.enabled {
        caps.declare(caps::TIER_SERIES, limit(config.store.tiers.max_series));
    }
    let collectors = &config.collectors;
    caps.declare(caps::FILESYSTEM_MOUNTS, limit(collectors.filesystem.max_mounts));
    caps.declare(caps::CGROUP_CGROUPS, limit(collectors.cgroup.max_cgroups));
    caps.declare(caps::DISK_DEVICES, limit(collectors.disk.max_devices));
    caps.declare(caps::NETWORK_INTERFACES, limit(collectors.network.max_interfaces));
}

fn collector_cap(collector: &str) -> Option<&'static str> {
    match collector {
        "filesystem" => Some(caps::FILESYSTEM_MOUNTS),
        "cgroup" => Some(caps::CGROUP_CGROUPS),
        "disk" => Some(caps::DISK_DEVICES),
        "network" => Some(caps::NETWORK_INTERFACES),
        _ => None,
    }
}

fn log_level_change(change: &Change) {
    if change.to > change.from {
        warn!(from = %change.from, to = %change.to, reason = %change.reason, "the governor degraded the agent");
    } else {
        info!(from = %change.from, to = %change.to, reason = %change.reason, "the governor restored the agent");
    }
}

fn log_host_event(event: &HostEvent) {
    let fields = event
        .fields()
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join(" ");
    info!(source = event.source(), kind = event.kind(), fields = %fields, "a host event was read");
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
