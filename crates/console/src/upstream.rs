use std::sync::Arc;
use std::time::{Duration, Instant};

use sysora_sdk::{Client, Limits as SdkLimits, SdkError};

use crate::error::ConsoleError;
use crate::gate::Slots;
use crate::settings::Limits;

#[derive(Debug)]
pub(crate) struct Upstream {
    pub(crate) hosts: Client,
    pub(crate) incidents: Client,
    slots: Arc<Slots>,
    wait: Duration,
}

#[derive(Debug)]
pub(crate) enum Failure {
    Busy,
    Hub(SdkError),
}

impl Upstream {
    pub(crate) fn new(client: &Client, limits: &Limits) -> Result<Self, ConsoleError> {
        let base = *client.limits();
        let derive = |page_size: u32| -> Result<Client, ConsoleError> {
            client
                .clone()
                .with_limits(SdkLimits {
                    page_size,
                    connect_timeout: limits.upstream_timeout,
                    request_timeout: limits.upstream_timeout,
                    body_timeout: limits.upstream_timeout.saturating_mul(2),
                    ..base
                })
                .map_err(|error| ConsoleError::Config(error.to_string()))
        };
        Ok(Self {
            hosts: derive(limits.hosts_per_page)?,
            incidents: derive(limits.incidents_per_page)?,
            slots: Slots::new(limits.max_upstream),
            wait: limits.upstream_timeout,
        })
    }

    pub(crate) fn tenant(&self) -> Option<&str> {
        self.hosts.tenant().or_else(|| self.hosts.credential_tenant())
    }
}

#[derive(Debug)]
pub(crate) struct Fetch<'a> {
    upstream: &'a Upstream,
    spent: Duration,
}

impl<'a> Fetch<'a> {
    pub(crate) fn new(upstream: &'a Upstream) -> Self {
        Self { upstream, spent: Duration::ZERO }
    }

    pub(crate) fn spent(&self) -> Duration {
        self.spent
    }

    pub(crate) fn tenant(&self) -> Option<&'a str> {
        self.upstream.tenant()
    }

    pub(crate) fn run<T>(
        &mut self,
        work: impl FnOnce(&Upstream) -> Result<T, SdkError>,
    ) -> Result<T, Failure> {
        let Some(_slot) = self.upstream.slots.acquire(self.upstream.wait) else {
            return Err(Failure::Busy);
        };
        let started = Instant::now();
        let result = work(self.upstream);
        self.spent += started.elapsed();
        result.map_err(Failure::Hub)
    }
}
