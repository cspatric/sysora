use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use sysora_transport::Identity;

use crate::connect::Target;
use crate::error::SdkError;
use crate::follow::{FollowStart, Follower};
use crate::limits::Limits;
use crate::model::{
    CaseFile, Host, HostPage, HostStatus, HubStatus, Incident, IncidentPage, Listing,
};
use crate::query::{
    MAX_CURSOR_BYTES, Params, check_cursor, check_id, check_progress, check_tenant,
};
use crate::wire::{Reply, error_message};
use sysora_protocol::MAX_ID_LEN;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IncidentQuery {
    pub open_only: bool,
    pub host: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Client {
    target: Target,
    tenant: Option<String>,
    limits: Limits,
}

#[derive(Deserialize)]
struct Tenants {
    tenants: Vec<String>,
}

#[derive(Deserialize)]
struct Hosts {
    hosts: Vec<Host>,
    #[serde(default)]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Incidents {
    incidents: Vec<Incident>,
    #[serde(default)]
    next: Option<String>,
}

impl Client {
    pub fn unix(socket: impl Into<PathBuf>, tenant: &str) -> Result<Self, SdkError> {
        check_tenant(tenant)?;
        Ok(Self {
            target: Target::Unix { socket: socket.into() },
            tenant: Some(tenant.to_owned()),
            limits: Limits::default(),
        })
    }

    pub fn remote(address: &str, server_name: &str, identity: Identity) -> Result<Self, SdkError> {
        if address.is_empty() || server_name.is_empty() {
            return Err(SdkError::Config(
                "a remote Hub needs an address and a server name".to_owned(),
            ));
        }
        Ok(Self {
            target: Target::Remote {
                address: address.to_owned(),
                server_name: server_name.to_owned(),
                identity: Arc::new(identity),
            },
            tenant: None,
            limits: Limits::default(),
        })
    }

    pub fn remote_from_file(
        address: &str,
        server_name: &str,
        identity: &Path,
    ) -> Result<Self, SdkError> {
        let identity = Identity::load(identity)?.ok_or_else(|| {
            SdkError::Config(format!("the identity file {} does not exist", identity.display()))
        })?;
        Self::remote(address, server_name, identity)
    }

    pub fn with_tenant(mut self, tenant: &str) -> Result<Self, SdkError> {
        check_tenant(tenant)?;
        self.tenant = Some(tenant.to_owned());
        Ok(self)
    }

    pub fn with_limits(mut self, limits: Limits) -> Result<Self, SdkError> {
        limits.validate()?;
        self.limits = limits;
        Ok(self)
    }

    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    #[must_use]
    pub fn tenant(&self) -> Option<&str> {
        self.tenant.as_deref()
    }

    #[must_use]
    pub fn credential_tenant(&self) -> Option<&str> {
        match &self.target {
            Target::Remote { identity, .. } => Some(identity.info().tenant.as_str()),
            Target::Unix { .. } => None,
        }
    }

    #[must_use]
    pub fn target(&self) -> &Target {
        &self.target
    }

    fn scoped(&self) -> Result<Params, SdkError> {
        match (&self.target, &self.tenant) {
            (Target::Unix { .. }, None) => Err(SdkError::Config(
                "the local socket serves every tenant, so the client needs one".to_owned(),
            )),
            (_, tenant) => Ok(Params::new().maybe("tenant", tenant.as_deref())),
        }
    }

    fn call(&self, target: &str) -> Result<Reply, SdkError> {
        self.target.get(target, &self.limits)
    }

    fn decode<T: DeserializeOwned>(reply: &Reply) -> Result<T, SdkError> {
        serde_json::from_slice(&reply.body).map_err(|error| SdkError::Json(error.to_string()))
    }

    fn refuse(reply: &Reply) -> SdkError {
        let message = error_message(&reply.body);
        if reply.status == 403 {
            SdkError::Forbidden { message }
        } else {
            SdkError::Status { status: reply.status, message }
        }
    }

    fn fetch<T: DeserializeOwned>(&self, target: &str) -> Result<T, SdkError> {
        let reply = self.call(target)?;
        if reply.status == 200 { Self::decode(&reply) } else { Err(Self::refuse(&reply)) }
    }

    fn fetch_optional<T: DeserializeOwned>(&self, target: &str) -> Result<Option<T>, SdkError> {
        let reply = self.call(target)?;
        match reply.status {
            200 => Self::decode(&reply).map(Some),
            404 => Ok(None),
            _ => Err(Self::refuse(&reply)),
        }
    }

    pub fn status(&self) -> Result<HubStatus, SdkError> {
        self.fetch(&Params::new().target("/v1/status"))
    }

    pub fn tenants(&self) -> Result<Vec<String>, SdkError> {
        Ok(self.fetch::<Tenants>(&Params::new().target("/v1/tenants"))?.tenants)
    }

    pub fn hosts_page(&self, after: Option<&str>) -> Result<HostPage, SdkError> {
        if let Some(after) = after {
            check_id("a host cursor", after)?;
        }
        let target = self
            .scoped()?
            .add("limit", self.limits.page_size.to_string())
            .maybe("after", after)
            .target("/v1/hosts");
        let page: Hosts = self.fetch(&target)?;
        Ok(HostPage { hosts: page.hosts, next: page.next })
    }

    pub fn hosts(&self) -> Result<Listing<Host>, SdkError> {
        let mut items = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = self.hosts_page(after.as_deref())?;
            let empty = page.hosts.is_empty();
            items.extend(page.hosts);
            let Some(next) = page.next else {
                return Ok(Listing { items, truncated: false });
            };
            check_progress(&next, after.as_deref(), empty, MAX_ID_LEN)?;
            if items.len() >= self.limits.max_items {
                items.truncate(self.limits.max_items);
                return Ok(Listing { items, truncated: true });
            }
            after = Some(next);
        }
    }

    pub fn host(&self, host: &str) -> Result<Option<Host>, SdkError> {
        check_id("a host id", host)?;
        let target = self.scoped()?.add("host", host).add("limit", "1").target("/v1/hosts");
        let page: Hosts = self.fetch(&target)?;
        Ok(page.hosts.into_iter().next())
    }

    pub fn host_status(&self, host: &str) -> Result<Option<HostStatus>, SdkError> {
        check_id("a host id", host)?;
        let target = self.scoped()?.add("host", host).target("/v1/hosts/status");
        self.fetch_optional(&target)
    }

    pub fn incidents_page(
        &self,
        query: &IncidentQuery,
        before: Option<&str>,
    ) -> Result<IncidentPage, SdkError> {
        if let Some(before) = before {
            check_cursor(before)?;
        }
        if let Some(host) = &query.host {
            check_id("a host id", host)?;
        }
        let mut params = self.scoped()?;
        if query.open_only {
            params = params.add("open", "true");
        }
        let target = params
            .maybe("host", query.host.as_deref())
            .add("limit", self.limits.page_size.to_string())
            .maybe("before", before)
            .target("/v1/incidents");
        let page: Incidents = self.fetch(&target)?;
        Ok(IncidentPage { incidents: page.incidents, next: page.next })
    }

    pub fn incidents(&self, query: &IncidentQuery) -> Result<Listing<Incident>, SdkError> {
        let mut items = Vec::new();
        let mut before: Option<String> = None;
        loop {
            let page = self.incidents_page(query, before.as_deref())?;
            let empty = page.incidents.is_empty();
            items.extend(page.incidents);
            let Some(next) = page.next else {
                return Ok(Listing { items, truncated: false });
            };
            check_progress(&next, before.as_deref(), empty, MAX_CURSOR_BYTES)?;
            if items.len() >= self.limits.max_items {
                items.truncate(self.limits.max_items);
                return Ok(Listing { items, truncated: true });
            }
            before = Some(next);
        }
    }

    pub fn incident(&self, host: &str, id: &str) -> Result<Option<Incident>, SdkError> {
        check_id("a host id", host)?;
        check_id("an incident id", id)?;
        let target = self
            .scoped()?
            .add("host", host)
            .add("id", id)
            .add("limit", "1")
            .target("/v1/incidents");
        let page: Incidents = self.fetch(&target)?;
        Ok(page.incidents.into_iter().next())
    }

    pub fn case_file(&self, host: &str, id: &str) -> Result<Option<CaseFile>, SdkError> {
        check_id("a host id", host)?;
        check_id("an incident id", id)?;
        let target = self.scoped()?.add("host", host).add("id", id).target("/v1/cases");
        self.fetch_optional(&target)
    }

    pub(crate) fn feed(
        &self,
        query: &IncidentQuery,
        since: &str,
    ) -> Result<IncidentPage, SdkError> {
        check_cursor(since)?;
        if let Some(host) = &query.host {
            check_id("a host id", host)?;
        }
        let target = self
            .scoped()?
            .maybe("host", query.host.as_deref())
            .add("limit", self.limits.page_size.to_string())
            .add("since", since)
            .target("/v1/incidents");
        let page: Incidents = self.fetch(&target)?;
        Ok(IncidentPage { incidents: page.incidents, next: page.next })
    }

    pub fn follow(&self, query: IncidentQuery, start: FollowStart) -> Result<Follower, SdkError> {
        if let FollowStart::Cursor(cursor) = &start {
            check_cursor(cursor)?;
        }
        if let Some(host) = &query.host {
            check_id("a host id", host)?;
        }
        Ok(Follower::new(self.clone(), query, start))
    }
}
