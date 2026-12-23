use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::risk::RiskClass;
use crate::schema::{check_identifier, check_path};

pub const MAX_GRANT_DEPTH: u8 = 4;
pub const MAX_CAPABILITIES: usize = 64;
pub const MAX_SCOPE_NAMES: usize = 64;
pub const MAX_KIND_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Scope {
    Any,
    Names { names: Vec<String> },
    PathPrefix { prefix: String },
}

impl Scope {
    pub fn names(names: &[&str]) -> Self {
        Self::Names { names: names.iter().map(|name| (*name).to_owned()).collect() }
    }

    pub fn path_prefix(prefix: &str) -> Self {
        Self::PathPrefix { prefix: prefix.to_owned() }
    }

    pub fn covers(&self, requested: &Self) -> bool {
        match (self, requested) {
            (Self::Any, _) => true,
            (Self::Names { names: held }, Self::Names { names: asked }) => {
                asked.iter().all(|name| held.contains(name))
            }
            (Self::PathPrefix { prefix: held }, Self::PathPrefix { prefix: asked }) => {
                path_is_within(asked, held)
            }
            _ => false,
        }
    }

    pub fn check(&self) -> Result<(), GrantError> {
        match self {
            Self::Any => Ok(()),
            Self::Names { names } => {
                let sound = names.len() <= MAX_SCOPE_NAMES
                    && names.iter().all(|name| check_identifier(name).is_ok());
                if sound { Ok(()) } else { Err(GrantError::BadScope) }
            }
            Self::PathPrefix { prefix } => check_path(prefix).map_err(|_| GrantError::BadScope),
        }
    }
}

pub fn path_is_within(path: &str, prefix: &str) -> bool {
    if prefix == "/" {
        return path.starts_with('/');
    }
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Capability {
    pub kind: String,
    pub scope: Scope,
}

impl Capability {
    pub fn new(kind: &str, scope: Scope) -> Self {
        Self { kind: kind.to_owned(), scope }
    }

    pub fn any(kind: &str) -> Self {
        Self::new(kind, Scope::Any)
    }

    pub fn covers(&self, requested: &Self) -> bool {
        self.kind == requested.kind && self.scope.covers(&requested.scope)
    }

    pub fn check(&self) -> Result<(), GrantError> {
        let kind = &self.kind;
        let valid = !kind.is_empty()
            && kind.len() <= MAX_KIND_BYTES
            && kind.starts_with(|first: char| first.is_ascii_lowercase())
            && kind.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            });
        if !valid {
            return Err(GrantError::BadKind(kind.chars().take(40).collect()));
        }
        self.scope.check()
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GrantError {
    #[error("`{0}` is not a valid capability kind")]
    BadKind(String),
    #[error("a scope holds a name or a path that is not valid, or too many names")]
    BadScope,
    #[error("a grant holds at most {MAX_CAPABILITIES} capabilities")]
    TooManyCapabilities,
    #[error("the parent grant does not hold the capability `{0}` with that scope")]
    NotHeld(String),
    #[error("a delegated grant cannot rise above the ceiling of its parent")]
    CeilingWidened,
    #[error("a delegated grant cannot outlive its parent")]
    ExpiryWidened,
    #[error("a grant is delegated at most {MAX_GRANT_DEPTH} levels deep")]
    TooDeep,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub holder: String,
    pub capabilities: Vec<Capability>,
    pub ceiling: RiskClass,
    pub expires_at: Option<Timestamp>,
    pub depth: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Narrowing {
    pub capabilities: Option<Vec<Capability>>,
    pub ceiling: Option<RiskClass>,
    pub expires_at: Option<Timestamp>,
}

impl Grant {
    pub fn new(
        id: &str,
        holder: &str,
        capabilities: Vec<Capability>,
        ceiling: RiskClass,
    ) -> Result<Self, GrantError> {
        if capabilities.len() > MAX_CAPABILITIES {
            return Err(GrantError::TooManyCapabilities);
        }
        for capability in &capabilities {
            capability.check()?;
        }
        Ok(Self {
            id: id.to_owned(),
            holder: holder.to_owned(),
            capabilities,
            ceiling,
            expires_at: None,
            depth: 0,
        })
    }

    #[must_use]
    pub fn until(mut self, expires_at: Timestamp) -> Self {
        self.expires_at = Some(expires_at);
        self
    }

    pub fn covers(&self, requested: &Capability) -> bool {
        self.capabilities.iter().any(|held| held.covers(requested))
    }

    pub fn first_uncovered<'a>(&self, requested: &'a [Capability]) -> Option<&'a Capability> {
        requested.iter().find(|capability| !self.covers(capability))
    }

    pub fn allows_risk(&self, risk: RiskClass) -> bool {
        risk <= self.ceiling
    }

    pub fn is_expired(&self, now: Timestamp) -> bool {
        self.expires_at.is_some_and(|end| now >= end)
    }

    pub fn delegate(
        &self,
        id: &str,
        holder: &str,
        narrowing: &Narrowing,
    ) -> Result<Self, GrantError> {
        if self.depth >= MAX_GRANT_DEPTH {
            return Err(GrantError::TooDeep);
        }
        let capabilities = match &narrowing.capabilities {
            None => self.capabilities.clone(),
            Some(requested) => {
                if requested.len() > MAX_CAPABILITIES {
                    return Err(GrantError::TooManyCapabilities);
                }
                for capability in requested {
                    capability.check()?;
                    if !self.covers(capability) {
                        return Err(GrantError::NotHeld(capability.kind.clone()));
                    }
                }
                requested.clone()
            }
        };
        let ceiling = narrowing.ceiling.unwrap_or(self.ceiling);
        if ceiling > self.ceiling {
            return Err(GrantError::CeilingWidened);
        }
        let expires_at = match (self.expires_at, narrowing.expires_at) {
            (Some(parent), Some(child)) if child > parent => return Err(GrantError::ExpiryWidened),
            (Some(parent), None) => Some(parent),
            (_, child) => child,
        };
        Ok(Self {
            id: id.to_owned(),
            holder: holder.to_owned(),
            capabilities,
            ceiling,
            expires_at,
            depth: self.depth + 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{
        Capability, Grant, GrantError, MAX_CAPABILITIES, MAX_GRANT_DEPTH, Narrowing, Scope,
        path_is_within,
    };
    use crate::risk::RiskClass;

    fn grant() -> Grant {
        Grant::new(
            "g1",
            "diagnoser",
            vec![
                Capability::new(
                    "series.read",
                    Scope::names(&["mem.used_percent", "cpu.usage_percent"]),
                ),
                Capability::new("files.read", Scope::path_prefix("/var/lib/sysora")),
                Capability::any("status.read"),
            ],
            RiskClass::Simulate,
        )
        .unwrap()
    }

    #[test]
    fn scopes_cover_only_what_is_inside_them() {
        assert!(Scope::Any.covers(&Scope::names(&["a"])));
        assert!(Scope::Any.covers(&Scope::path_prefix("/x")));
        assert!(Scope::names(&["a", "b"]).covers(&Scope::names(&["a"])));
        assert!(Scope::names(&["a", "b"]).covers(&Scope::names(&["a", "b"])));
        assert!(!Scope::names(&["a"]).covers(&Scope::names(&["a", "b"])));
        assert!(!Scope::names(&["a"]).covers(&Scope::Any));
        assert!(!Scope::names(&["a"]).covers(&Scope::path_prefix("/a")));
        assert!(!Scope::path_prefix("/a").covers(&Scope::names(&["a"])));
        assert!(Scope::names(&["a"]).covers(&Scope::names(&[])));
    }

    #[test]
    fn a_path_prefix_covers_components_not_characters() {
        assert!(path_is_within("/var/lib/sysora", "/var/lib/sysora"));
        assert!(path_is_within("/var/lib/sysora/records/a", "/var/lib/sysora"));
        assert!(!path_is_within("/var/lib/sysora2", "/var/lib/sysora"));
        assert!(!path_is_within("/var/lib", "/var/lib/sysora"));
        assert!(path_is_within("/anything", "/"));
        assert!(!path_is_within("relative", "/"));
        assert!(Scope::path_prefix("/var").covers(&Scope::path_prefix("/var/lib")));
        assert!(!Scope::path_prefix("/var/lib").covers(&Scope::path_prefix("/var")));
    }

    #[test]
    fn a_grant_covers_a_capability_through_any_held_one() {
        let grant = grant();
        assert!(grant.covers(&Capability::new("series.read", Scope::names(&["mem.used_percent"]))));
        assert!(
            !grant.covers(&Capability::new("series.read", Scope::names(&["disk.used_percent"])))
        );
        assert!(!grant.covers(&Capability::any("series.read")));
        assert!(grant.covers(&Capability::any("status.read")));
        assert!(!grant.covers(&Capability::any("incidents.read")));
        let needs = [Capability::any("status.read"), Capability::any("incidents.read")];
        assert_eq!(grant.first_uncovered(&needs), Some(&needs[1]));
    }

    #[test]
    fn the_ceiling_and_the_expiry_are_enforced() {
        let grant = grant().until(Timestamp::from_unix_millis(1_000));
        assert!(grant.allows_risk(RiskClass::Read));
        assert!(grant.allows_risk(RiskClass::Simulate));
        assert!(!grant.allows_risk(RiskClass::WriteWorkspace));
        assert!(!grant.is_expired(Timestamp::from_unix_millis(999)));
        assert!(grant.is_expired(Timestamp::from_unix_millis(1_000)));
        assert!(!self::grant().is_expired(Timestamp::from_unix_millis(u64::MAX)));
    }

    #[test]
    fn invalid_capabilities_are_refused_when_a_grant_is_made() {
        for bad in [
            Capability::new("Series", Scope::Any),
            Capability::new("", Scope::Any),
            Capability::new("a b", Scope::Any),
            Capability::new("series.read", Scope::names(&["bad name"])),
            Capability::new("files.read", Scope::path_prefix("relative")),
            Capability::new("files.read", Scope::path_prefix("/a/../b")),
        ] {
            assert!(Grant::new("g", "h", vec![bad], RiskClass::Read).is_err());
        }
        let many =
            (0..=MAX_CAPABILITIES).map(|index| Capability::any(&format!("k{index}"))).collect();
        assert_eq!(
            Grant::new("g", "h", many, RiskClass::Read),
            Err(GrantError::TooManyCapabilities)
        );
    }

    #[test]
    fn a_delegated_grant_keeps_or_narrows_and_never_widens() {
        let parent = grant().until(Timestamp::from_unix_millis(10_000));
        let same = parent.delegate("g2", "child", &Narrowing::default()).unwrap();
        assert_eq!(same.capabilities, parent.capabilities);
        assert_eq!(same.ceiling, parent.ceiling);
        assert_eq!(same.expires_at, parent.expires_at);
        assert_eq!(same.depth, 1);

        let narrower = Narrowing {
            capabilities: Some(vec![Capability::new(
                "series.read",
                Scope::names(&["mem.used_percent"]),
            )]),
            ceiling: Some(RiskClass::Read),
            expires_at: Some(Timestamp::from_unix_millis(5_000)),
        };
        let child = parent.delegate("g3", "child", &narrower).unwrap();
        assert_eq!(child.capabilities.len(), 1);
        assert_eq!(child.ceiling, RiskClass::Read);
        assert_eq!(child.expires_at, Some(Timestamp::from_unix_millis(5_000)));

        let wider_scope = Narrowing {
            capabilities: Some(vec![Capability::any("series.read")]),
            ..Narrowing::default()
        };
        assert!(matches!(parent.delegate("g", "c", &wider_scope), Err(GrantError::NotHeld(_))));
        let other_kind = Narrowing {
            capabilities: Some(vec![Capability::any("incidents.read")]),
            ..Narrowing::default()
        };
        assert!(matches!(parent.delegate("g", "c", &other_kind), Err(GrantError::NotHeld(_))));
        let higher = Narrowing { ceiling: Some(RiskClass::WriteHost), ..Narrowing::default() };
        assert_eq!(parent.delegate("g", "c", &higher), Err(GrantError::CeilingWidened));
        let later = Narrowing {
            expires_at: Some(Timestamp::from_unix_millis(10_001)),
            ..Narrowing::default()
        };
        assert_eq!(parent.delegate("g", "c", &later), Err(GrantError::ExpiryWidened));
    }

    #[test]
    fn a_grant_without_an_expiry_can_be_given_one_by_delegation() {
        let child = grant()
            .delegate(
                "g2",
                "child",
                &Narrowing {
                    expires_at: Some(Timestamp::from_unix_millis(7)),
                    ..Narrowing::default()
                },
            )
            .unwrap();
        assert_eq!(child.expires_at, Some(Timestamp::from_unix_millis(7)));
    }

    #[test]
    fn delegation_depth_is_bounded() {
        let mut current = grant();
        for level in 0..MAX_GRANT_DEPTH {
            current = current.delegate(&format!("g{level}"), "h", &Narrowing::default()).unwrap();
        }
        assert_eq!(current.depth, MAX_GRANT_DEPTH);
        assert_eq!(current.delegate("x", "h", &Narrowing::default()), Err(GrantError::TooDeep));
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
        }
    }

    const NAMES: [&str; 5] = ["a", "b", "c", "d", "e"];
    const PATHS: [&str; 6] = ["/", "/var", "/var/lib", "/var/lib/sysora", "/etc", "/etc/sysora"];
    const KINDS: [&str; 3] = ["series.read", "files.read", "status.read"];

    fn random_scope(rng: &mut Rng) -> Scope {
        match rng.below(3) {
            0 => Scope::Any,
            1 => {
                let count = rng.below(NAMES.len() + 1);
                let names: Vec<&str> = (0..count).map(|_| NAMES[rng.below(NAMES.len())]).collect();
                let mut unique: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
                unique.sort();
                unique.dedup();
                Scope::Names { names: unique }
            }
            _ => Scope::path_prefix(PATHS[rng.below(PATHS.len())]),
        }
    }

    fn random_capabilities(rng: &mut Rng, most: usize) -> Vec<Capability> {
        (0..rng.below(most + 1))
            .map(|_| Capability::new(KINDS[rng.below(KINDS.len())], random_scope(rng)))
            .collect()
    }

    fn random_risk(rng: &mut Rng) -> RiskClass {
        RiskClass::ALL[rng.below(RiskClass::ALL.len())]
    }

    #[test]
    fn delegation_never_widens_whatever_is_asked() {
        let seeds: u64 = std::env::var("SYSORA_ROBUSTNESS_SEEDS")
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(300);
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut accepted = 0_u32;
        let mut refused = 0_u32;
        for _ in 0..seeds * 20 {
            let mut parent =
                Grant::new("p", "h", random_capabilities(&mut rng, 6), random_risk(&mut rng))
                    .unwrap();
            if rng.below(2) == 0 {
                parent = parent.until(Timestamp::from_unix_millis(rng.next() % 1_000));
            }
            let narrowing = Narrowing {
                capabilities: (rng.below(3) > 0).then(|| random_capabilities(&mut rng, 4)),
                ceiling: (rng.below(2) == 0).then(|| random_risk(&mut rng)),
                expires_at: (rng.below(2) == 0)
                    .then(|| Timestamp::from_unix_millis(rng.next() % 1_000)),
            };
            match parent.delegate("c", "h", &narrowing) {
                Ok(child) => {
                    accepted += 1;
                    assert!(child.ceiling <= parent.ceiling);
                    for capability in &child.capabilities {
                        assert!(
                            parent.covers(capability),
                            "{capability:?} is not covered by {parent:?}"
                        );
                    }
                    if let Some(end) = parent.expires_at {
                        assert!(child.expires_at.is_some_and(|child_end| child_end <= end));
                    }
                    for risk in RiskClass::ALL {
                        if child.allows_risk(*risk) {
                            assert!(parent.allows_risk(*risk));
                        }
                    }
                    for kind in KINDS {
                        for scope in
                            [Scope::Any, Scope::names(&["a"]), Scope::path_prefix("/var/lib")]
                        {
                            let wanted = Capability::new(kind, scope);
                            if child.covers(&wanted) {
                                assert!(parent.covers(&wanted), "{wanted:?}");
                            }
                        }
                    }
                }
                Err(_) => refused += 1,
            }
        }
        assert!(
            accepted > 50 && refused > 50,
            "the generator must reach both outcomes: {accepted}/{refused}"
        );
    }
}
