use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sysora_audit::Digest;
use sysora_telemetry::Timestamp;

use crate::build::compile;
use crate::error::{MAX_POLICY_BYTES, MAX_SYNTAX_MESSAGE, PolicyError};
use crate::rate::RateLimit;
use crate::raw::RawPolicy;
use crate::resolve::PathResolver;
use crate::role::Role;
use crate::rule::{Effect, Rule};

pub const FORMAT_VERSION: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarningKind {
    RootNotFound(String),
    AlreadyExpired,
    ExpiresInOverAYear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub place: String,
    pub kind: WarningKind,
}

impl fmt::Display for Warning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            WarningKind::RootNotFound(root) => write!(
                formatter,
                "{}: the path {root} does not exist on this host, so nothing can match under it yet",
                self.place
            ),
            WarningKind::AlreadyExpired => {
                write!(formatter, "{}: the rule has expired, it grants nothing", self.place)
            }
            WarningKind::ExpiresInOverAYear => write!(
                formatter,
                "{}: the rule expires in more than 400 days, a grant should be renewed more often",
                self.place
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Policy {
    hash: Option<Digest>,
    roles: BTreeMap<String, Role>,
    rules: Vec<Rule>,
    warnings: Vec<Warning>,
    path_arguments: BTreeSet<String>,
}

impl Policy {
    pub fn deny_all() -> Self {
        Self {
            hash: None,
            roles: BTreeMap::new(),
            rules: Vec::new(),
            warnings: Vec::new(),
            path_arguments: BTreeSet::new(),
        }
    }

    pub fn parse(
        text: &str,
        now: Timestamp,
        resolver: &dyn PathResolver,
    ) -> Result<Self, PolicyError> {
        if u64::try_from(text.len()).unwrap_or(u64::MAX) > MAX_POLICY_BYTES {
            return Err(PolicyError::TooLarge);
        }
        let raw: RawPolicy = toml::from_str(text).map_err(|error| {
            let message = error.to_string();
            let trimmed = message.trim_end();
            let mut short: String = trimmed.chars().take(MAX_SYNTAX_MESSAGE).collect();
            if trimmed.chars().count() > MAX_SYNTAX_MESSAGE {
                short.push_str(" ...");
            }
            PolicyError::Syntax(short)
        })?;
        compile(raw, Digest::of(text.as_bytes()), now, resolver)
    }

    pub(crate) fn assemble(
        hash: Digest,
        role_table: BTreeMap<String, Role>,
        rule_list: Vec<Rule>,
        warnings: Vec<Warning>,
    ) -> Self {
        let path_arguments = rule_list
            .iter()
            .flat_map(|rule| {
                rule.arguments
                    .iter()
                    .filter(|(_, matcher)| matcher.is_path())
                    .map(|(name, _)| name.clone())
            })
            .collect();
        Self { hash: Some(hash), roles: role_table, rules: rule_list, warnings, path_arguments }
    }

    pub fn is_deny_all(&self) -> bool {
        self.hash.is_none()
    }

    pub fn hash(&self) -> Option<Digest> {
        self.hash
    }

    pub fn role(&self, name: &str) -> Option<&Role> {
        self.roles.get(name)
    }

    pub fn roles(&self) -> impl Iterator<Item = &Role> {
        self.roles.values()
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn allow_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(|rule| rule.effect == Effect::Allow)
    }

    pub fn deny_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(|rule| rule.effect == Effect::Deny)
    }

    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    pub fn path_arguments(&self) -> &BTreeSet<String> {
        &self.path_arguments
    }

    pub fn rate_limits(&self) -> impl Iterator<Item = (&str, &RateLimit)> {
        self.rules
            .iter()
            .filter_map(|rule| rule.rate.as_ref().map(|limit| (rule.id.as_str(), limit)))
    }
}
