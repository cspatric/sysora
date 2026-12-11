use std::io;

use sysora_agent::{LogFormat, LoggingConfig};
use tracing::level_filters::LevelFilter;

use crate::CliError;

pub(crate) fn level_of(name: &str) -> LevelFilter {
    name.parse().unwrap_or(LevelFilter::INFO)
}

pub(crate) fn init(config: &LoggingConfig) -> Result<(), CliError> {
    let builder = tracing_subscriber::fmt()
        .with_max_level(level_of(&config.level))
        .with_writer(io::stderr)
        .with_target(false);
    let started = match config.format {
        LogFormat::Text => builder.try_init(),
        LogFormat::Json => builder.json().try_init(),
    };
    started.map_err(CliError::Logging)
}

#[cfg(test)]
mod tests {
    use tracing::level_filters::LevelFilter;

    use super::level_of;

    #[test]
    fn configured_names_map_to_levels() {
        assert_eq!(level_of("error"), LevelFilter::ERROR);
        assert_eq!(level_of("warn"), LevelFilter::WARN);
        assert_eq!(level_of("info"), LevelFilter::INFO);
        assert_eq!(level_of("debug"), LevelFilter::DEBUG);
        assert_eq!(level_of("trace"), LevelFilter::TRACE);
    }

    #[test]
    fn an_unknown_name_falls_back_to_info() {
        assert_eq!(level_of("loud"), LevelFilter::INFO);
    }
}
