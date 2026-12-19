use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::McpError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Tool,
    Resource,
}

impl ItemKind {
    fn label(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Resource => "resource",
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(Sha256::digest(data).as_slice())
}

pub fn fingerprint(kind: ItemKind, name: &str, description: &str, schema: &Value) -> String {
    let canonical = json!({
        "kind": kind.label(),
        "name": name,
        "description": description,
        "schema": schema,
    });
    sha256_hex(canonical.to_string().as_bytes())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub observed: String,
    pub approved: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinStatus {
    Approved,
    NotApproved,
    Changed { approved: String, observed: String },
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    servers: BTreeMap<String, BTreeMap<String, Pin>>,
}

#[derive(Debug)]
pub struct PinStore {
    path: Option<PathBuf>,
    stored: Stored,
}

fn key(kind: ItemKind, name: &str) -> String {
    format!("{}:{name}", kind.label())
}

impl PinStore {
    pub fn in_memory() -> Self {
        Self { path: None, stored: Stored::default() }
    }

    pub fn open(path: &Path) -> Result<Self, McpError> {
        let stored = match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| McpError::State(format!("{}: {error}", path.display())))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Stored::default(),
            Err(error) => return Err(McpError::State(format!("{}: {error}", path.display()))),
        };
        Ok(Self { path: Some(path.to_path_buf()), stored })
    }

    fn save(&self) -> Result<(), McpError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = serde_json::to_string_pretty(&self.stored)
            .map_err(|error| McpError::State(error.to_string()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn observe(
        &mut self,
        server: &str,
        kind: ItemKind,
        name: &str,
        hash: &str,
    ) -> Result<PinStatus, McpError> {
        let pins = self.stored.servers.entry(server.to_owned()).or_default();
        let pin = pins
            .entry(key(kind, name))
            .or_insert_with(|| Pin { observed: hash.to_owned(), approved: None });
        let changed = pin.observed != hash;
        hash.clone_into(&mut pin.observed);
        let status = status_of(pin);
        if changed || self.path.is_some() {
            self.save()?;
        }
        Ok(status)
    }

    pub fn status(&self, server: &str, kind: ItemKind, name: &str) -> Option<PinStatus> {
        self.stored.servers.get(server)?.get(&key(kind, name)).map(status_of)
    }

    pub fn approve(
        &mut self,
        server: &str,
        kind: ItemKind,
        name: &str,
        expected: Option<&str>,
    ) -> Result<String, McpError> {
        let pin = self
            .stored
            .servers
            .get_mut(server)
            .and_then(|pins| pins.get_mut(&key(kind, name)))
            .ok_or_else(|| McpError::UnknownTool(format!("{server}/{name}")))?;
        if let Some(expected) = expected
            && expected != pin.observed
        {
            return Err(McpError::Refused(format!(
                "the description changed again; reviewed {expected}, the server now offers {}",
                pin.observed
            )));
        }
        pin.approved = Some(pin.observed.clone());
        let hash = pin.observed.clone();
        self.save()?;
        Ok(hash)
    }

    pub fn entries(&self, server: &str) -> Vec<(String, Pin)> {
        self.stored
            .servers
            .get(server)
            .map(|pins| pins.iter().map(|(name, pin)| (name.clone(), pin.clone())).collect())
            .unwrap_or_default()
    }
}

fn status_of(pin: &Pin) -> PinStatus {
    match &pin.approved {
        Some(approved) if *approved == pin.observed => PinStatus::Approved,
        Some(approved) => {
            PinStatus::Changed { approved: approved.clone(), observed: pin.observed.clone() }
        }
        None => PinStatus::NotApproved,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ItemKind, PinStatus, PinStore, fingerprint};

    #[test]
    fn any_change_to_a_described_field_changes_the_fingerprint() {
        let base = fingerprint(ItemKind::Tool, "echo", "Echo text", &json!({"type": "object"}));
        assert_eq!(
            base,
            fingerprint(ItemKind::Tool, "echo", "Echo text", &json!({"type": "object"}))
        );
        for other in [
            fingerprint(ItemKind::Tool, "echo2", "Echo text", &json!({"type": "object"})),
            fingerprint(ItemKind::Tool, "echo", "Echo text.", &json!({"type": "object"})),
            fingerprint(ItemKind::Tool, "echo", "Echo text", &json!({"type": "object", "x": 1})),
            fingerprint(ItemKind::Resource, "echo", "Echo text", &json!({"type": "object"})),
        ] {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn a_new_item_is_unapproved_and_a_change_disables_it_until_reapproved() {
        let mut store = PinStore::in_memory();
        assert_eq!(store.observe("s", ItemKind::Tool, "t", "aaa").unwrap(), PinStatus::NotApproved);
        assert_eq!(store.approve("s", ItemKind::Tool, "t", Some("aaa")).unwrap(), "aaa");
        assert_eq!(store.observe("s", ItemKind::Tool, "t", "aaa").unwrap(), PinStatus::Approved);
        assert_eq!(
            store.observe("s", ItemKind::Tool, "t", "bbb").unwrap(),
            PinStatus::Changed { approved: "aaa".to_owned(), observed: "bbb".to_owned() }
        );
        assert!(store.approve("s", ItemKind::Tool, "t", Some("aaa")).is_err());
        assert_eq!(store.approve("s", ItemKind::Tool, "t", Some("bbb")).unwrap(), "bbb");
        assert_eq!(store.status("s", ItemKind::Tool, "t"), Some(PinStatus::Approved));
        assert!(store.approve("s", ItemKind::Tool, "unknown", None).is_err());
    }

    #[test]
    fn pins_survive_a_restart_and_a_damaged_file_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state").join("pins.json");
        let mut store = PinStore::open(&path).unwrap();
        store.observe("s", ItemKind::Tool, "t", "aaa").unwrap();
        store.approve("s", ItemKind::Tool, "t", None).unwrap();
        let reopened = PinStore::open(&path).unwrap();
        assert_eq!(reopened.status("s", ItemKind::Tool, "t"), Some(PinStatus::Approved));
        std::fs::write(&path, "{broken").unwrap();
        assert!(PinStore::open(&path).is_err());
    }
}
