use thiserror::Error;

use crate::calendar::DateError;
use crate::matcher::MatcherError;
use crate::rate::RateError;
use crate::trust::TrustError;
use crate::window::WindowError;

pub const MAX_POLICY_BYTES: u64 = 256 * 1024;
pub const MAX_ROLES: usize = 16;
pub const MAX_RULES: usize = 256;
pub const MAX_ARGUMENTS: usize = 16;
pub const MAX_WINDOWS: usize = 8;
pub const MAX_NOTE_BYTES: usize = 256;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_SYNTAX_MESSAGE: usize = 800;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Problem {
    #[error("only version 1 of the policy format exists, the file says {0}")]
    Version(i64),
    #[error("a policy holds at most {MAX_ROLES} roles")]
    TooManyRoles,
    #[error("a policy holds at most {MAX_RULES} rules")]
    TooManyRules,
    #[error(
        "`{0}` is not a name, use letters, digits and . _ : - up to {MAX_NAME_BYTES} characters"
    )]
    Name(String),
    #[error("the id `{0}` is used twice")]
    DuplicateId(String),
    #[error("the role `{0}` is not defined under [roles]")]
    UnknownRole(String),
    #[error("a rule lists between 1 and {MAX_ROLES} different roles")]
    RoleList,
    #[error("`{0}` is not a tool name, write for example evidence.series or evidence.*")]
    Tool(String),
    #[error("an allow rule names one tool or one namespace such as evidence.*, never every tool")]
    BroadAllow,
    #[error("expires: {0}")]
    Expiry(DateError),
    #[error("argument `{name}`: {error}")]
    Matcher { name: String, error: MatcherError },
    #[error("`{0}` is not an argument name")]
    ArgumentName(String),
    #[error("a rule names at most {MAX_ARGUMENTS} arguments")]
    TooManyArguments,
    #[error("window: {0}")]
    Window(WindowError),
    #[error("a rule has at most {MAX_WINDOWS} windows")]
    TooManyWindows,
    #[error("rate: {0}")]
    Rate(RateError),
    #[error("approval = \"never\" needs one exact tool name, not a namespace")]
    NeverNeedsExactTool,
    #[error("approval = \"never\" needs at least one window")]
    NeverNeedsWindow,
    #[error(
        "approval = \"never\" is only valid for the roles that are autonomous-within-policy, and `{0}` is not"
    )]
    NeverNeedsAutonomy(String),
    #[error("the rule allows data up to {rule} but the role `{role}` stops at {limit}")]
    DataClass { rule: String, role: String, limit: String },
    #[error("a note is at most {MAX_NOTE_BYTES} bytes without control characters")]
    Note,
}

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("the policy file is larger than {MAX_POLICY_BYTES} bytes")]
    TooLarge,
    #[error(
        "the policy is not valid TOML, or holds a key or a value that the format does not allow: {0}"
    )]
    Syntax(String),
    #[error("{place}: {problem}")]
    Invalid { place: String, problem: Problem },
    #[error(transparent)]
    Untrusted(#[from] TrustError),
}

impl PolicyError {
    pub(crate) fn invalid(place: impl Into<String>, problem: Problem) -> Self {
        Self::Invalid { place: place.into(), problem }
    }

    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Untrusted(TrustError::Missing(_)))
    }
}
