use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use sysora_audit::Digest;
use sysora_telemetry::Timestamp;
use sysora_tool::{
    MAX_PATH_BYTES, Provenance, Sensitivity, check_identifier, check_path, valid_property_name,
    valid_tool_name,
};

use crate::autonomy::Autonomy;
use crate::calendar::timestamp_from_toml;
use crate::error::{
    MAX_ARGUMENTS, MAX_NAME_BYTES, MAX_NOTE_BYTES, MAX_ROLES, MAX_RULES, MAX_WINDOWS, PolicyError,
    Problem,
};
use crate::matcher::{Matcher, MatcherError};
use crate::policy::{FORMAT_VERSION, Policy, Warning, WarningKind};
use crate::rate::RateLimit;
use crate::raw::{RawAllow, RawDeny, RawMatcher, RawPolicy, RawRate, RawRole, RawWindow};
use crate::resolve::PathResolver;
use crate::role::Role;
use crate::rule::{ApprovalMode, Effect, Roles, Rule, ToolPattern, Unlisted};
use crate::window::Window;

const FAR_EXPIRY: Duration = Duration::from_secs(400 * 86_400);

fn name_ok(text: &str) -> bool {
    text.len() <= MAX_NAME_BYTES && check_identifier(text).is_ok()
}

fn bad_name(text: &str) -> Problem {
    Problem::Name(text.chars().take(40).collect())
}

pub(crate) fn compile(
    raw: RawPolicy,
    hash: Digest,
    now: Timestamp,
    resolver: &dyn PathResolver,
) -> Result<Policy, PolicyError> {
    if raw.version != FORMAT_VERSION {
        return Err(PolicyError::invalid("version", Problem::Version(raw.version)));
    }
    if raw.roles.len() > MAX_ROLES {
        return Err(PolicyError::invalid("roles", Problem::TooManyRoles));
    }
    if raw.allow.len() + raw.deny.len() > MAX_RULES {
        return Err(PolicyError::invalid("rules", Problem::TooManyRules));
    }
    let mut roles = BTreeMap::new();
    for (name, role) in raw.roles {
        let place = format!("roles.{name}");
        if !name_ok(&name) {
            return Err(PolicyError::invalid(place, bad_name(&name)));
        }
        roles.insert(name.clone(), role_from(name, &role));
    }
    let mut context =
        Context { roles: &roles, now, resolver, ids: BTreeSet::new(), warnings: Vec::new() };
    let mut compiled = Vec::new();
    for entry in raw.deny {
        compiled.push(context.deny(entry)?);
    }
    for entry in raw.allow {
        compiled.push(context.allow(entry)?);
    }
    let warnings = context.warnings;
    Ok(Policy::assemble(hash, roles, compiled, warnings))
}

fn role_from(name: String, raw: &RawRole) -> Role {
    Role {
        name,
        ceiling: raw.ceiling,
        autonomy: raw.autonomy,
        max_sensitivity: raw.max_sensitivity.unwrap_or(Sensitivity::Aggregate),
    }
}

struct Context<'a> {
    roles: &'a BTreeMap<String, Role>,
    now: Timestamp,
    resolver: &'a dyn PathResolver,
    ids: BTreeSet<String>,
    warnings: Vec<Warning>,
}

impl Context<'_> {
    fn claim_id(&mut self, kind: &str, id: &str) -> Result<String, PolicyError> {
        let place = format!("{kind} \"{}\"", id.chars().take(40).collect::<String>());
        if !name_ok(id) {
            return Err(PolicyError::invalid(place, bad_name(id)));
        }
        if !self.ids.insert(id.to_owned()) {
            return Err(PolicyError::invalid(place, Problem::DuplicateId(id.to_owned())));
        }
        Ok(place)
    }

    fn role_set(&self, place: &str, names: &[String]) -> Result<Roles, PolicyError> {
        let unique: BTreeSet<&String> = names.iter().collect();
        if names.is_empty() || names.len() > MAX_ROLES || unique.len() != names.len() {
            return Err(PolicyError::invalid(place, Problem::RoleList));
        }
        for name in names {
            if !self.roles.contains_key(name) {
                return Err(PolicyError::invalid(
                    place,
                    Problem::UnknownRole(name.chars().take(40).collect()),
                ));
            }
        }
        Ok(Roles::Only(names.iter().cloned().collect()))
    }

    fn expiry(
        &mut self,
        place: &str,
        text: &toml::value::Datetime,
    ) -> Result<Timestamp, PolicyError> {
        let end = timestamp_from_toml(text)
            .map_err(|error| PolicyError::invalid(place, Problem::Expiry(error)))?;
        if end <= self.now {
            self.warn(place, WarningKind::AlreadyExpired);
        } else if end > self.now.saturating_add(FAR_EXPIRY) {
            self.warn(place, WarningKind::ExpiresInOverAYear);
        }
        Ok(end)
    }

    fn warn(&mut self, place: &str, kind: WarningKind) {
        self.warnings.push(Warning { place: place.to_owned(), kind });
    }

    fn matchers(
        &mut self,
        place: &str,
        raw: BTreeMap<String, RawMatcher>,
    ) -> Result<BTreeMap<String, Matcher>, PolicyError> {
        if raw.len() > MAX_ARGUMENTS {
            return Err(PolicyError::invalid(place, Problem::TooManyArguments));
        }
        let mut matchers = BTreeMap::new();
        for (name, matcher) in raw {
            if !valid_property_name(&name) {
                return Err(PolicyError::invalid(
                    place,
                    Problem::ArgumentName(name.chars().take(40).collect()),
                ));
            }
            let built = self.matcher(place, matcher).map_err(|error| {
                PolicyError::invalid(place, Problem::Matcher { name: name.clone(), error })
            })?;
            matchers.insert(name, built);
        }
        Ok(matchers)
    }

    fn matcher(&mut self, place: &str, raw: RawMatcher) -> Result<Matcher, MatcherError> {
        let ranged = raw.min.is_some() || raw.max.is_some();
        let families = usize::from(raw.one_of.is_some())
            + usize::from(raw.equals.is_some())
            + usize::from(ranged)
            + usize::from(raw.path_prefix.is_some());
        if families != 1 {
            return Err(MatcherError::Family);
        }
        if let Some(values) = raw.one_of {
            return Matcher::one_of(&values);
        }
        if let Some(value) = raw.equals {
            return Matcher::equals(value);
        }
        if ranged {
            return Matcher::range(raw.min, raw.max);
        }
        let roots = raw.path_prefix.unwrap_or_default();
        let distinct: BTreeSet<&String> = roots.iter().collect();
        let sound = distinct.len() == roots.len()
            && roots.iter().all(|root| root.len() <= MAX_PATH_BYTES && check_path(root).is_ok());
        if !sound {
            return Err(MatcherError::Roots);
        }
        let mut canonical = Vec::new();
        for root in &roots {
            if let Some(real) = self.resolver.canonicalize(root) {
                canonical.push(real);
            } else {
                self.warn(place, WarningKind::RootNotFound(root.clone()));
                canonical.push(root.clone());
            }
        }
        canonical.sort();
        canonical.dedup();
        Matcher::path_prefix(canonical)
    }

    fn deny(&mut self, raw: RawDeny) -> Result<Rule, PolicyError> {
        let place = self.claim_id("deny", &raw.id)?;
        let roles = match &raw.roles {
            None => Roles::Any,
            Some(names) => self.role_set(&place, names)?,
        };
        let tool = tool_pattern(&place, &raw.tool, true)?;
        let expires = match &raw.expires {
            Some(text) => Some(self.expiry(&place, text)?),
            None => None,
        };
        let arguments = self.matchers(&place, raw.arguments)?;
        let windows = windows_from(&place, &raw.windows)?;
        let note = note_from(&place, raw.note)?;
        Ok(Rule {
            id: raw.id,
            effect: Effect::Deny,
            roles,
            tool,
            expires,
            arguments,
            unlisted: Unlisted::Deny,
            min_provenance: Provenance::Untrusted,
            max_sensitivity: None,
            approval: ApprovalMode::Inherit,
            rate: None,
            windows,
            note,
        })
    }

    fn allow(&mut self, raw: RawAllow) -> Result<Rule, PolicyError> {
        let place = self.claim_id("allow", &raw.id)?;
        let roles = self.role_set(&place, &raw.roles)?;
        let tool = tool_pattern(&place, &raw.tool, false)?;
        let expires = self.expiry(&place, &raw.expires)?;
        let arguments = self.matchers(&place, raw.arguments)?;
        let windows = windows_from(&place, &raw.windows)?;
        let rate = rate_from(&place, raw.rate)?;
        let note = note_from(&place, raw.note)?;
        self.check_data_class(&place, &roles, raw.max_sensitivity)?;
        self.check_never(&place, &roles, &tool, &windows, raw.approval)?;
        Ok(Rule {
            id: raw.id,
            effect: Effect::Allow,
            roles,
            tool,
            expires: Some(expires),
            arguments,
            unlisted: raw.unlisted_arguments,
            min_provenance: raw.min_provenance.unwrap_or(Provenance::ModelGenerated),
            max_sensitivity: raw.max_sensitivity,
            approval: raw.approval,
            rate,
            windows,
            note,
        })
    }

    fn check_data_class(
        &self,
        place: &str,
        roles: &Roles,
        rule_limit: Option<Sensitivity>,
    ) -> Result<(), PolicyError> {
        let (Some(rule_limit), Roles::Only(names)) = (rule_limit, roles) else {
            return Ok(());
        };
        for name in names {
            if let Some(role) = self.roles.get(name)
                && rule_limit > role.max_sensitivity
            {
                return Err(PolicyError::invalid(
                    place,
                    Problem::DataClass {
                        rule: rule_limit.name().to_owned(),
                        role: name.clone(),
                        limit: role.max_sensitivity.name().to_owned(),
                    },
                ));
            }
        }
        Ok(())
    }

    fn check_never(
        &self,
        place: &str,
        roles: &Roles,
        tool: &ToolPattern,
        windows: &[Window],
        approval: ApprovalMode,
    ) -> Result<(), PolicyError> {
        if approval != ApprovalMode::Never {
            return Ok(());
        }
        if !matches!(tool, ToolPattern::Exact(_)) {
            return Err(PolicyError::invalid(place, Problem::NeverNeedsExactTool));
        }
        if windows.is_empty() {
            return Err(PolicyError::invalid(place, Problem::NeverNeedsWindow));
        }
        if let Roles::Only(names) = roles {
            for name in names {
                let autonomous = self
                    .roles
                    .get(name)
                    .is_some_and(|role| role.autonomy == Autonomy::AutonomousWithinPolicy);
                if !autonomous {
                    return Err(PolicyError::invalid(
                        place,
                        Problem::NeverNeedsAutonomy(name.clone()),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn windows_from(place: &str, raw: &[RawWindow]) -> Result<Vec<Window>, PolicyError> {
    if raw.len() > MAX_WINDOWS {
        return Err(PolicyError::invalid(place, Problem::TooManyWindows));
    }
    raw.iter()
        .map(|window| {
            Window::new(window.days.as_deref().unwrap_or(&[]), &window.from, &window.to)
                .map_err(|error| PolicyError::invalid(place, Problem::Window(error)))
        })
        .collect()
}

fn tool_pattern(place: &str, text: &str, allow_any: bool) -> Result<ToolPattern, PolicyError> {
    let bad = || PolicyError::invalid(place, Problem::Tool(text.chars().take(40).collect()));
    if text == "*" {
        return if allow_any {
            Ok(ToolPattern::Any)
        } else {
            Err(PolicyError::invalid(place, Problem::BroadAllow))
        };
    }
    if let Some(namespace) = text.strip_suffix(".*") {
        if valid_tool_name(namespace) {
            return Ok(ToolPattern::Namespace(format!("{namespace}.")));
        }
        return Err(bad());
    }
    if valid_tool_name(text) { Ok(ToolPattern::Exact(text.to_owned())) } else { Err(bad()) }
}

fn rate_from(place: &str, raw: Option<RawRate>) -> Result<Option<RateLimit>, PolicyError> {
    raw.map(|rate| {
        RateLimit::parse(rate.calls, &rate.per)
            .map_err(|error| PolicyError::invalid(place, Problem::Rate(error)))
    })
    .transpose()
}

fn note_from(place: &str, note: Option<String>) -> Result<Option<String>, PolicyError> {
    match note {
        Some(text) if text.len() > MAX_NOTE_BYTES || text.chars().any(char::is_control) => {
            Err(PolicyError::invalid(place, Problem::Note))
        }
        other => Ok(other),
    }
}
