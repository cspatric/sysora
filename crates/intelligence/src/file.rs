use sysora_secret::SecretRef;

use crate::error::{ConfigError, invalid, position, sanitize};
use crate::schema::{AgentEntry, ProviderEntry, ProvidersFile};

pub const SECRET_KEYS: [&str; 4] =
    ["api_key", "access_key_id", "secret_access_key", "session_token"];
const SECTIONS: [&str; 2] = ["providers", "agents"];

fn syntax(text: &str, error: &toml::de::Error) -> ConfigError {
    let offset = error.span().map_or(0, |span| span.start);
    let (line, column) = position(text, offset);
    ConfigError::Syntax { line, column }
}

fn section<'a>(table: &'a toml::Table, name: &str) -> Result<Option<&'a toml::Table>, ConfigError> {
    match table.get(name) {
        None => Ok(None),
        Some(toml::Value::Table(inner)) => Ok(Some(inner)),
        Some(_) => Err(invalid(name, "this must be a table")),
    }
}

fn scan_secrets(providers: &toml::Table) -> Result<(), ConfigError> {
    for (name, entry) in providers {
        let Some(fields) = entry.as_table() else { continue };
        for key in SECRET_KEYS {
            let path = format!("providers.{name}.{key}");
            match fields.get(key) {
                None => {}
                Some(toml::Value::String(text)) => {
                    if SecretRef::parse(text).is_err() {
                        return Err(ConfigError::LiteralSecret { path });
                    }
                }
                Some(_) => return Err(invalid(path, "this must be a secret reference string")),
            }
        }
    }
    Ok(())
}

impl ProvidersFile {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let table: toml::Table = toml::from_str(text).map_err(|error| syntax(text, &error))?;
        if let Some(unknown) = table.keys().find(|key| !SECTIONS.contains(&key.as_str())) {
            return Err(invalid(unknown.as_str(), "unknown section, expected providers or agents"));
        }
        let mut file = Self::default();
        if let Some(providers) = section(&table, "providers")? {
            scan_secrets(providers)?;
            for (name, value) in providers {
                let entry: ProviderEntry =
                    value.clone().try_into().map_err(|error: toml::de::Error| {
                        invalid(format!("providers.{name}"), sanitize(error.message()))
                    })?;
                file.providers.insert(name.clone(), entry);
            }
        }
        if let Some(agents) = section(&table, "agents")? {
            for (name, value) in agents {
                let entry: AgentEntry =
                    value.clone().try_into().map_err(|error: toml::de::Error| {
                        invalid(format!("agents.{name}"), sanitize(error.message()))
                    })?;
                file.agents.insert(name.clone(), entry);
            }
        }
        file.validate()?;
        Ok(file)
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(self).map_err(|_| ConfigError::Render)
    }
}
