use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_provider_http::HttpClient;
use sysora_redact::Redactor;
use sysora_secret::Resolver;

use crate::channel::{Channel, ChannelStats, Outcome, now_ms};
use crate::error::NotifyError;
use crate::event::{Event, Level, Transition};
use crate::render::{View, preview, render};
use crate::sender::Context;
use crate::settings::{ChannelKind, NotifySettings};

const STOP_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Offered {
    pub channel: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TestReport {
    pub channel: String,
    pub kind: ChannelKind,
    pub dry_run: bool,
    pub delivered: bool,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub rendered: String,
}

pub struct Notifier {
    channels: Vec<Channel>,
}

fn test_event(now_ms: u64) -> Event {
    Event {
        tenant: "test".to_owned(),
        host_id: "sysora-test".to_owned(),
        host_name: "sysora-test".to_owned(),
        incident_id: format!("test-{now_ms:x}"),
        domain: "test".to_owned(),
        level: Level::Warning,
        resolved: false,
        opened_ms: now_ms,
        updated_ms: now_ms,
        resolved_ms: None,
        summary: "Test notification from the Sysora Hub: this is not a real incident.".to_owned(),
    }
}

impl Notifier {
    pub fn start(settings: &NotifySettings, resolver: Resolver) -> Result<Self, NotifyError> {
        settings.validate(&resolver)?;
        let context = Arc::new(Context {
            client: HttpClient::new(),
            resolver,
            redactor: Redactor::default(),
        });
        let mut notifier = Self { channels: Vec::with_capacity(settings.channels.len()) };
        for channel in &settings.channels {
            let started = Channel::start(channel.clone(), settings.queue, Arc::clone(&context))?;
            notifier.channels.push(started);
        }
        Ok(notifier)
    }

    #[must_use]
    pub fn channel_names(&self) -> Vec<String> {
        self.channels.iter().map(|channel| channel.name().to_owned()).collect()
    }

    pub fn offer(&self, event: &Event) -> Vec<Offered> {
        let at = Instant::now();
        let wall = now_ms();
        self.channels
            .iter()
            .map(|channel| Offered {
                channel: channel.name().to_owned(),
                outcome: channel.offer(event, at, wall),
            })
            .collect()
    }

    #[must_use]
    pub fn stats(&self) -> Vec<ChannelStats> {
        self.channels.iter().map(Channel::stats).collect()
    }

    pub fn test(&self, name: &str, dry_run: bool) -> Result<TestReport, NotifyError> {
        let channel = self
            .channels
            .iter()
            .find(|channel| channel.name() == name)
            .ok_or_else(|| NotifyError::UnknownChannel(name.to_owned()))?;
        let sender = channel.sender();
        let kind = sender.settings().kind;
        let rehearse = dry_run || sender.settings().dry_run;
        let sent_ms = now_ms();
        let view = View::new(&test_event(sent_ms), sender.redactor());
        let steps: &[Transition] = if kind == ChannelKind::Pagerduty {
            &[Transition::Test, Transition::TestResolved]
        } else {
            &[Transition::Test]
        };
        let mut report = TestReport {
            channel: name.to_owned(),
            kind,
            dry_run: rehearse,
            delivered: !rehearse,
            status: None,
            error: None,
            rendered: String::new(),
        };
        for (index, transition) in steps.iter().enumerate() {
            let body = render(kind, &view, *transition, sent_ms);
            if index == 0 {
                report.rendered = preview(kind, &body);
            }
            if rehearse {
                continue;
            }
            match sender.send(&body) {
                Ok(status) => report.status = Some(status),
                Err(error) => {
                    report.delivered = false;
                    report.error = Some(sender.describe(&error));
                    break;
                }
            }
        }
        Ok(report)
    }

    pub fn stop(&self) {
        for channel in &self.channels {
            channel.stop();
        }
        let deadline = Instant::now() + STOP_WAIT;
        for channel in &self.channels {
            channel.join(deadline);
        }
    }
}

impl fmt::Debug for Notifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Notifier").field("channels", &self.channel_names()).finish()
    }
}

impl Drop for Notifier {
    fn drop(&mut self) {
        self.stop();
    }
}
