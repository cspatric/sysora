use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_tool::{ObjectSchema, RiskClass, Schema};

use crate::error::ActionError;
use crate::roots::Roots;

pub const MAX_CHANGES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub target: String,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub notes: Vec<String>,
    pub previous: Value,
}

impl Plan {
    pub fn unchanged(notes: Vec<String>) -> Self {
        Self { changes: Vec::new(), notes, previous: Value::Null }
    }

    pub fn is_noop(&self) -> bool {
        self.changes.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    pub verified: bool,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    Yes,
    No,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restoration {
    pub restored: Restored,
    pub detail: String,
}

pub struct ActionInfo {
    pub name: &'static str,
    pub summary: &'static str,
    pub risk: RiskClass,
    pub reversible: bool,
    pub parameters: ObjectSchema,
}

impl ActionInfo {
    pub fn check(&self, params: &Value) -> Result<(), ActionError> {
        Schema::object(self.parameters.clone())
            .validate(params)
            .map_err(|error| ActionError::Parameters(error.to_string()))
    }
}

impl fmt::Debug for ActionInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActionInfo")
            .field("name", &self.name)
            .field("risk", &self.risk)
            .field("reversible", &self.reversible)
            .finish_non_exhaustive()
    }
}

pub trait Action: Send + Sync {
    fn info(&self) -> &ActionInfo;

    fn normalize(&self, params: &Value) -> Value {
        params.clone()
    }

    fn plan(&self, params: &Value, roots: &Roots) -> Result<Plan, ActionError>;

    fn apply(&self, plan: &Plan, params: &Value, roots: &Roots) -> Result<(), ActionError>;

    fn verify(
        &self,
        plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Verification, ActionError>;

    fn rollback(
        &self,
        plan: &Plan,
        params: &Value,
        roots: &Roots,
    ) -> Result<Restoration, ActionError>;
}

#[derive(Clone, Default)]
pub struct Catalog {
    actions: BTreeMap<&'static str, Arc<dyn Action>>,
}

impl fmt::Debug for Catalog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Catalog").field("actions", &self.names()).finish()
    }
}

impl Catalog {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn builtin() -> Self {
        let mut catalog = Self::empty();
        catalog.insert(Arc::new(crate::memory::MemoryHigh::new()));
        catalog.insert(Arc::new(crate::cpu::CpuMax::new()));
        catalog.insert(Arc::new(crate::io::IoMax::new()));
        catalog.insert(Arc::new(crate::process::Terminate::new()));
        catalog
    }

    pub fn insert(&mut self, action: Arc<dyn Action>) {
        self.actions.insert(action.info().name, action);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Action>> {
        self.actions.get(name).cloned()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.actions.keys().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }
}
