use sysora_agent::Config;
use toml::{Table, Value};

use crate::CliError;

const HEADER: &str = "# Sysora configuration, written by `sysora init`.\n\
# Only the settings that differ from the defaults are listed.\n\
# `sysora config show` prints all of them.\n";

const SECTIONS: [&str; 10] = [
    "agent",
    "paths",
    "store",
    "collectors",
    "observers",
    "models",
    "sinks",
    "status",
    "recorder",
    "logging",
];

pub(crate) fn render(config: &Config) -> Result<String, CliError> {
    let current = Value::try_from(config)?;
    let base = Value::try_from(Config::default())?;
    let mut changes = match changed(&current, &base) {
        Some(Value::Table(table)) => table,
        _ => Table::new(),
    };
    let mut text = String::from(HEADER);
    for section in SECTIONS {
        if let Some(value) = changes.remove(section) {
            append(&mut text, section, value)?;
        }
    }
    for (name, value) in changes {
        append(&mut text, &name, value)?;
    }
    Ok(text)
}

pub(crate) fn verify(text: &str, intended: &Config) -> Result<(), CliError> {
    if &Config::from_toml(text)? == intended { Ok(()) } else { Err(CliError::Mismatch) }
}

fn changed(current: &Value, base: &Value) -> Option<Value> {
    match (current, base) {
        (Value::Table(current), Value::Table(base)) => {
            let mut kept = Table::new();
            for (key, value) in current {
                let difference = match base.get(key) {
                    Some(reference) => changed(value, reference),
                    None => Some(value.clone()),
                };
                if let Some(difference) = difference {
                    kept.insert(key.clone(), difference);
                }
            }
            (!kept.is_empty()).then_some(Value::Table(kept))
        }
        _ => (current != base).then(|| current.clone()),
    }
}

fn append(text: &mut String, name: &str, value: Value) -> Result<(), CliError> {
    let mut table = Table::new();
    table.insert(name.to_owned(), value);
    text.push('\n');
    text.push_str(&toml::to_string_pretty(&table)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use sysora_agent::{Config, SinkConfig};
    use sysora_collectors::CollectorKind;

    use super::{HEADER, render, verify};

    fn rendered(config: &Config) -> String {
        let text = render(config).unwrap();
        verify(&text, config).unwrap();
        text
    }

    #[test]
    fn the_default_configuration_is_only_the_header() {
        assert_eq!(rendered(&Config::default()), HEADER);
        assert_eq!(Config::from_toml(HEADER).unwrap(), Config::default());
    }

    #[test]
    fn only_what_changed_is_written() {
        let mut config = Config::default();
        config.agent.interval = Duration::from_secs(30);
        assert_eq!(rendered(&config), format!("{HEADER}\n[agent]\ninterval = \"30s\"\n"));
    }

    #[test]
    fn a_nested_change_does_not_drag_its_siblings_along() {
        let mut config = Config::default();
        config.collectors.cgroup.names.enabled = true;
        let text = rendered(&config);
        assert!(text.contains("[collectors.cgroup.names]\nenabled = true\n"), "{text}");
        assert!(!text.contains("include_self"), "{text}");
        assert!(!text.contains("max_cgroups"), "{text}");
    }

    #[test]
    fn sections_come_out_in_a_fixed_readable_order() {
        let mut config = Config::default();
        config.logging.level = "debug".to_owned();
        config.status.enabled = false;
        config.agent.interval = Duration::from_secs(5);
        config.sinks = vec![
            SinkConfig::Stdout {},
            SinkConfig::File {
                path: PathBuf::from("/var/lib/sysora/records.jsonl"),
                max_bytes: 64 * 1024 * 1024,
                keep: 3,
            },
        ];
        let text = rendered(&config);
        let position = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("no {needle}"));
        assert!(position("[agent]") < position("[[sinks]]"));
        assert!(position("[[sinks]]") < position("[status]"));
        assert!(position("[status]") < position("[logging]"));
    }

    #[test]
    fn a_list_of_collectors_survives_the_round_trip() {
        let mut config = Config::default();
        config.collectors.enabled =
            [CollectorKind::Memory, CollectorKind::Cpu, CollectorKind::Cgroup]
                .into_iter()
                .collect();
        config.collectors.cgroup.paths = vec!["system.slice/docker-*.scope".to_owned()];
        let text = rendered(&config);
        assert!(text.contains("\"cgroup\""), "{text}");
        assert!(text.contains("docker-*.scope"), "{text}");
    }

    #[test]
    fn a_configuration_that_does_not_round_trip_is_caught() {
        let mut config = Config::default();
        config.agent.interval = Duration::from_secs(30);
        let other = Config::default();
        let text = render(&config).unwrap();
        assert!(verify(&text, &other).is_err());
    }
}
