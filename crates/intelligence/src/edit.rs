use crate::error::{ConfigError, invalid};
use crate::schema::{AgentEntry, ProviderEntry, ProvidersFile};

impl ProvidersFile {
    pub fn add_provider(
        &mut self,
        name: &str,
        entry: ProviderEntry,
        replace: bool,
    ) -> Result<(), ConfigError> {
        if self.providers.contains_key(name) && !replace {
            return Err(invalid(
                format!("providers.{name}"),
                "this provider already exists, use --replace to overwrite it",
            ));
        }
        let previous = self.providers.insert(name.to_owned(), entry);
        if let Err(error) = self.validate() {
            match previous {
                Some(old) => self.providers.insert(name.to_owned(), old),
                None => self.providers.remove(name),
            };
            return Err(error);
        }
        Ok(())
    }

    pub fn remove_provider(&mut self, name: &str) -> Result<ProviderEntry, ConfigError> {
        if !self.providers.contains_key(name) {
            return Err(invalid(format!("providers.{name}"), "no such provider"));
        }
        let users: Vec<&str> = self
            .agents
            .iter()
            .filter(|(_, agent)| {
                agent.provider == name || agent.fallbacks.iter().any(|f| f == name)
            })
            .map(|(role, _)| role.as_str())
            .collect();
        if !users.is_empty() {
            return Err(invalid(
                format!("providers.{name}"),
                format!("still used by the agent roles: {}", users.join(", ")),
            ));
        }
        self.providers
            .remove(name)
            .ok_or_else(|| invalid(format!("providers.{name}"), "no such provider"))
    }

    pub fn set_agent(&mut self, role: &str, entry: AgentEntry) -> Result<(), ConfigError> {
        let previous = self.agents.insert(role.to_owned(), entry);
        if let Err(error) = self.validate() {
            match previous {
                Some(old) => self.agents.insert(role.to_owned(), old),
                None => self.agents.remove(role),
            };
            return Err(error);
        }
        Ok(())
    }
}
