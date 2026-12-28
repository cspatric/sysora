use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sysora_protocol::{
    Ack, Batch, ErrorCode, Goodbye, Heartbeat, Hello, Limits, MIN_PROTOCOL_VERSION, Message,
    Outcome, PROTOCOL_VERSION, SpoolStats, Welcome,
};
use sysora_spool::{Spool, SpoolError};
use sysora_transport::{Identity, Link, TransportError, renew};
use tracing::{debug, info, warn};

use crate::backoff::Backoff;
use crate::clock::Clock;
use crate::dialer::Dialer;
use crate::envelope;
use crate::settings::UplinkSettings;
use crate::stats::{LinkState, Shared};

const IDLE_SLICE: Duration = Duration::from_millis(500);
const RECEIVE_SLICE: Duration = Duration::from_millis(250);
const DEFAULT_KEEPALIVE: Duration = Duration::from_secs(30);
const MIN_RETRY_AFTER: Duration = Duration::from_millis(100);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);
const FRAME_SLACK: usize = 8 * 1024;
const ABSORB_CHUNK: usize = 1024;
const GOODBYE_REASON: &str = "agent stopping";
const MAX_RESOURCE_ENTRIES: usize = 32;
const MAX_RESOURCE_KEY: usize = 64;
const MAX_RESOURCE_VALUE: usize = 256;

pub(crate) struct Session {
    link: Box<dyn Link>,
    limits: Limits,
    keepalive: Duration,
    last_traffic: Instant,
}

enum Progress {
    Sent,
    Idle,
}

pub(crate) struct Worker {
    pub(crate) settings: UplinkSettings,
    pub(crate) shared: Arc<Shared>,
    pub(crate) spool: Spool,
    pub(crate) dialer: Box<dyn Dialer>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) backoff: Backoff,
    pub(crate) session: Option<Session>,
    pub(crate) retry_at: Instant,
    pub(crate) hold_until: Option<Instant>,
    pub(crate) next_batch: u64,
    pub(crate) nonce: u64,
    pub(crate) spool_failing: bool,
}

fn sanitize(resource: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    resource
        .iter()
        .take(MAX_RESOURCE_ENTRIES)
        .map(|(key, value)| {
            (
                key.chars().take(MAX_RESOURCE_KEY).collect(),
                truncate_bytes(value, MAX_RESOURCE_VALUE),
            )
        })
        .collect()
}

fn truncate_bytes(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn refusal_code(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::Revoked
            | ErrorCode::Unauthenticated
            | ErrorCode::Expired
            | ErrorCode::InvalidToken
            | ErrorCode::VersionUnsupported
    )
}

impl Worker {
    pub(crate) fn new(
        settings: UplinkSettings,
        shared: Arc<Shared>,
        spool: Spool,
        dialer: Box<dyn Dialer>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let backoff = Backoff::new(settings.backoff_min, settings.backoff_max);
        Self {
            settings,
            shared,
            spool,
            dialer,
            clock,
            backoff,
            session: None,
            retry_at: Instant::now(),
            hold_until: None,
            next_batch: 1,
            nonce: 0,
            spool_failing: false,
        }
    }

    pub(crate) fn run(mut self) {
        self.refresh_spool();
        loop {
            self.absorb();
            if self.shared.queue.is_closed() && self.shared.queue.is_empty() {
                break;
            }
            if self.shared.description().is_none() {
                self.shared.queue.wait(IDLE_SLICE);
                continue;
            }
            if self.session.is_none() {
                if let Some(wait) = self.retry_at.checked_duration_since(Instant::now()) {
                    self.shared.queue.wait(wait.min(IDLE_SLICE));
                    continue;
                }
                if !self.connect() {
                    continue;
                }
            }
            match self.exchange() {
                Ok(Progress::Sent) => {}
                Ok(Progress::Idle) => self.idle(),
                Err(error) => self.lost(&error),
            }
        }
        self.finish();
    }

    fn absorb(&mut self) {
        loop {
            let items = self.shared.queue.take(ABSORB_CHUNK);
            if items.is_empty() {
                break;
            }
            let count = u64::try_from(items.len()).unwrap_or(u64::MAX);
            for item in items {
                match self.spool.append(item.at_ms, &item.envelope) {
                    Ok(_) => {}
                    Err(SpoolError::TooLarge { .. }) => {
                        self.shared.update(|stats| stats.oversized_records += 1);
                    }
                    Err(error) => self.spool_error(&error),
                }
            }
            if let Err(error) = self.spool.flush() {
                self.spool_error(&error);
            }
            self.shared.queue.settle(count);
        }
        self.refresh_spool();
    }

    fn spool_error(&mut self, error: &SpoolError) {
        self.shared.update(|stats| stats.spool_errors += 1);
        self.shared.fail(&format!("spool: {error}"));
        if !self.spool_failing {
            warn!(%error, "the Hub spool is failing, records are being dropped");
            self.spool_failing = true;
        }
    }

    fn refresh_spool(&self) {
        let snapshot = self.spool.stats().into();
        self.shared.update(|stats| stats.spool = snapshot);
    }

    fn wire_stats(&self) -> SpoolStats {
        let stats = self.shared.snapshot();
        SpoolStats {
            pending_records: stats.spool.pending_records,
            pending_bytes: stats.spool.pending_bytes,
            dropped_records: stats.dropped_records(),
            dropped_bytes: stats.dropped_bytes(),
            oldest_pending_ms: stats.spool.oldest_pending_ms,
            rejected_records: stats.rejected_records,
        }
    }

    fn schedule(&mut self, error: &TransportError, attempt: bool) {
        let refused = match error {
            TransportError::Peer(frame) => refusal_code(frame.code),
            TransportError::Refused(_) | TransportError::Credential(_) => true,
            _ => false,
        };
        let mut delay = if refused { self.backoff.maximum() } else { self.backoff.failure() };
        if let TransportError::Peer(frame) = error
            && matches!(
                frame.code,
                ErrorCode::RateLimited | ErrorCode::Busy | ErrorCode::QuotaExceeded
            )
        {
            let asked = Duration::from_millis(u64::from(frame.retry_after_ms));
            delay = delay.max(asked.clamp(MIN_RETRY_AFTER, MAX_RETRY_AFTER));
        }
        self.retry_at = Instant::now() + delay;
        let message = error.to_string();
        self.shared.update(|stats| {
            stats.state = if refused { LinkState::Refused } else { LinkState::Backoff };
            if attempt {
                stats.failed_attempts += 1;
            } else {
                stats.connection_losses += 1;
            }
        });
        self.shared.fail(&message);
        debug!(error = %message, delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX), "the Hub link is down");
    }

    fn connect(&mut self) -> bool {
        let now = self.clock.now_ms();
        let identity = match Identity::load(&self.settings.identity_path) {
            Ok(Some(identity)) => identity,
            Ok(None) => {
                self.shared.set_state(LinkState::NotEnrolled);
                self.shared.fail("the Hub identity file does not exist, run `sysora hub join`");
                self.retry_at = Instant::now() + self.backoff.failure();
                return false;
            }
            Err(error) => {
                self.schedule(&TransportError::Credential(error.to_string()), true);
                return false;
            }
        };
        if identity.is_expired(now) {
            self.schedule(
                &TransportError::Credential("the Hub credential expired, enroll again".to_owned()),
                true,
            );
            return false;
        }
        self.shared.set_state(LinkState::Connecting);
        let mut link = match self.dialer.dial(&identity) {
            Ok(link) => link,
            Err(error) => {
                self.schedule(&error, true);
                return false;
            }
        };
        let Some(description) = self.shared.description() else {
            return false;
        };
        self.refresh_spool();
        let hello = Hello {
            protocol_min: MIN_PROTOCOL_VERSION,
            protocol_max: PROTOCOL_VERSION,
            agent_version: self.settings.agent_version.clone(),
            boot_id: description.boot_id.chars().take(sysora_protocol::MAX_BOOT_ID_LEN).collect(),
            sent_at_ms: now,
            resource: sanitize(&description.resource),
            capabilities: Vec::new(),
            spool: self.wire_stats(),
        };
        let welcome = match sysora_transport::open_session(
            &mut *link,
            hello,
            self.settings.io_timeout,
            &self.settings.ceiling,
        ) {
            Ok(welcome) => welcome,
            Err(error) => {
                link.close();
                self.schedule(&error, true);
                return false;
            }
        };
        self.renew_if_due(&mut *link, &identity, &welcome, now);
        self.open(link, &welcome, now);
        true
    }

    fn renew_if_due(&self, link: &mut dyn Link, identity: &Identity, welcome: &Welcome, now: u64) {
        if !(identity.needs_renewal(now) || welcome.renew_recommended) {
            return;
        }
        match renew(link, identity, welcome.session_id, self.settings.io_timeout) {
            Ok(renewed) => match renewed.save(&self.settings.identity_path) {
                Ok(()) => {
                    info!("the Hub credential was renewed");
                    self.shared.update(|stats| stats.renewals += 1);
                }
                Err(error) => {
                    warn!(%error, "the renewed Hub credential could not be saved");
                    self.shared.fail(&format!("saving the renewed credential: {error}"));
                }
            },
            Err(error) => {
                warn!(%error, "the Hub credential could not be renewed");
                self.shared.fail(&format!("renewal: {error}"));
            }
        }
    }

    fn open(&mut self, link: Box<dyn Link>, welcome: &Welcome, now: u64) {
        let keepalive = if welcome.keepalive_ms == 0 {
            DEFAULT_KEEPALIVE
        } else {
            Duration::from_millis(u64::from(welcome.keepalive_ms))
        };
        let skew = i64::try_from(welcome.server_time_ms)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::try_from(now).unwrap_or(i64::MAX));
        self.session =
            Some(Session { link, limits: welcome.limits, keepalive, last_traffic: Instant::now() });
        self.hold_until = None;
        self.shared.update(|stats| {
            stats.state = LinkState::Connected;
            stats.sessions += 1;
            stats.protocol = welcome.protocol;
            stats.clock_skew_ms = skew;
            stats.last_error = None;
        });
        info!(protocol = welcome.protocol, session = welcome.session_id, "connected to the Hub");
    }

    fn lost(&mut self, error: &TransportError) {
        if let Some(mut session) = self.session.take() {
            session.link.close();
        }
        self.schedule(error, false);
    }

    fn idle(&mut self) {
        let now = Instant::now();
        let mut wait = IDLE_SLICE * 10;
        if let Some(hold) = self.hold_until {
            wait = wait.min(hold.saturating_duration_since(now));
        }
        if let Some(session) = &self.session {
            let due = session.keepalive / 2;
            let since = now.saturating_duration_since(session.last_traffic);
            if since >= due {
                if let Err(error) = self.ping() {
                    self.lost(&error);
                }
                return;
            }
            wait = wait.min(due.saturating_sub(since));
        }
        self.shared.queue.wait(wait.max(Duration::from_millis(1)));
    }

    fn ping(&mut self) -> Result<(), TransportError> {
        self.nonce += 1;
        let nonce = self.nonce;
        let timeout = self.settings.io_timeout;
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        session.link.send(&Message::Ping(Heartbeat { nonce }))?;
        loop {
            match receive(&mut *session.link, timeout, &self.shared)? {
                Message::Pong(pong) if pong.nonce == nonce => break,
                Message::Pong(_) => {}
                other => return Err(unexpected("pong", &other)),
            }
        }
        session.last_traffic = Instant::now();
        self.backoff.reset();
        Ok(())
    }

    fn exchange(&mut self) -> Result<Progress, TransportError> {
        if self.hold_until.is_some_and(|until| until > Instant::now()) {
            return Ok(Progress::Idle);
        }
        self.hold_until = None;
        let Some(mut session) = self.session.take() else {
            return Ok(Progress::Idle);
        };
        let outcome = self.send_next(&mut session);
        match outcome {
            Ok(progress) => {
                self.session = Some(session);
                Ok(progress)
            }
            Err(error) => {
                session.link.close();
                Err(error)
            }
        }
    }

    fn send_next(&mut self, session: &mut Session) -> Result<Progress, TransportError> {
        let limits = session.limits;
        let batch_limit = self
            .settings
            .batch_max_records
            .min(usize::try_from(limits.max_batch_records).unwrap_or(usize::MAX))
            .max(1);
        let budget = usize::try_from(limits.max_frame_bytes)
            .unwrap_or(usize::MAX)
            .saturating_sub(FRAME_SLACK)
            .max(1);
        let entries = match self.spool.peek(batch_limit, budget) {
            Ok(entries) => entries,
            Err(error) => {
                self.spool_error(&error);
                return Ok(Progress::Idle);
            }
        };
        let Some(first) = entries.first() else {
            return Ok(Progress::Idle);
        };
        let mut last_id = first.id;
        let mut used = 0_usize;
        let mut records = Vec::with_capacity(entries.len());
        let (mut oversized, mut undecodable) = (0_u64, 0_u64);
        for entry in &entries {
            match envelope::decode(&entry.payload, entry.at_ms) {
                Some(record) if record.payload.len() <= record.kind.max_payload(&limits) => {
                    let size = record.encoded_size_bound();
                    if !records.is_empty() && used + size > budget {
                        break;
                    }
                    used += size;
                    records.push(record);
                }
                Some(_) => oversized += 1,
                None => undecodable += 1,
            }
            last_id = entry.id;
        }
        if oversized + undecodable > 0 {
            self.shared.update(|stats| {
                stats.oversized_records += oversized;
                stats.undecodable_records += undecodable;
            });
        }
        if records.is_empty() {
            return Ok(if self.commit(last_id) { Progress::Sent } else { Progress::Idle });
        }
        let count = records.len();
        let batch_id = self.next_batch;
        self.next_batch += 1;
        self.refresh_spool();
        let batch = Batch { batch_id, records, spool: self.wire_stats() };
        session.link.send(&Message::Batch(batch))?;
        let ack = self.await_ack(session, batch_id)?;
        session.last_traffic = Instant::now();
        self.settle(&ack, count, last_id);
        Ok(Progress::Sent)
    }

    fn await_ack(&self, session: &mut Session, batch_id: u64) -> Result<Ack, TransportError> {
        loop {
            match receive(&mut *session.link, self.settings.io_timeout, &self.shared)? {
                Message::Ack(ack) if ack.batch_id == batch_id => return Ok(ack),
                Message::Ack(_) => {
                    return Err(TransportError::Protocol(
                        "an acknowledgement for a batch that is not in flight".to_owned(),
                    ));
                }
                Message::Pong(_) => {}
                other => return Err(unexpected("ack", &other)),
            }
        }
    }

    fn settle(&mut self, ack: &Ack, count: usize, last_id: u64) {
        let sent = u64::try_from(count).unwrap_or(u64::MAX);
        self.shared.update(|stats| stats.batches_sent += 1);
        match ack.outcome {
            Outcome::Accepted => {
                let rejected = u64::try_from(ack.rejected.len()).unwrap_or(u64::MAX).min(sent);
                let _ = self.commit(last_id);
                self.backoff.reset();
                let now = self.clock.now_ms();
                self.shared.update(|stats| {
                    stats.records_acked += u64::from(ack.accepted);
                    stats.duplicates += u64::from(ack.duplicates);
                    stats.rejected_records += rejected;
                    stats.last_ack_ms = now;
                    stats.last_error = None;
                });
            }
            Outcome::Rejected => {
                let _ = self.commit(last_id);
                self.shared.update(|stats| stats.rejected_records += sent);
                self.shared.fail("the Hub rejected a batch, its records were dropped");
                warn!(records = sent, "the Hub rejected a batch, its records were dropped");
            }
            _ => {
                let delay = Duration::from_millis(u64::from(ack.retry_after_ms))
                    .clamp(MIN_RETRY_AFTER, MAX_RETRY_AFTER);
                let jittered = self.backoff.spread(delay);
                self.hold_until = Some(Instant::now() + jittered);
                self.shared.update(|stats| stats.deferred_batches += 1);
            }
        }
    }

    fn commit(&mut self, id: u64) -> bool {
        let committed = match self.spool.commit_through(id) {
            Ok(()) => {
                self.spool_failing = false;
                true
            }
            Err(error) => {
                self.spool_error(&error);
                self.hold_until = Some(Instant::now() + IDLE_SLICE * 2);
                false
            }
        };
        self.refresh_spool();
        committed
    }

    fn finish(mut self) {
        if let Some(mut session) = self.session.take() {
            let goodbye = Goodbye { reason: GOODBYE_REASON.to_owned() };
            let _ = session.link.send(&Message::Goodbye(goodbye));
            session.link.close();
        }
        if let Err(error) = self.spool.flush() {
            warn!(%error, "the Hub spool could not be flushed on stop");
        }
        self.refresh_spool();
        self.shared.set_state(LinkState::Stopped);
    }
}

fn unexpected(expected: &'static str, message: &Message) -> TransportError {
    match message {
        Message::Error(frame) => TransportError::Peer(frame.clone()),
        Message::Goodbye(_) => TransportError::Closed,
        other => TransportError::Unexpected { expected, received: other.frame_type().name() },
    }
}

fn receive(
    link: &mut dyn Link,
    timeout: Duration,
    shared: &Shared,
) -> Result<Message, TransportError> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(TransportError::Timeout);
        }
        match link.receive(Some(left.min(RECEIVE_SLICE))) {
            Err(TransportError::Timeout) => {
                if shared.queue.is_closed() {
                    return Err(TransportError::Closed);
                }
            }
            other => return other,
        }
    }
}
