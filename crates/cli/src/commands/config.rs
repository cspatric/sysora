use std::io::Write;

use crate::{CliError, Context, Outcome};

pub(crate) fn check(context: &Context, out: &mut dyn Write) -> Result<Outcome, CliError> {
    writeln!(out, "configuration is valid ({})", context.source)?;
    Ok(Outcome::Success)
}

pub(crate) fn schema(out: &mut dyn Write) -> Result<Outcome, CliError> {
    out.write_all(sysora_schema::SCHEMA.as_bytes())?;
    Ok(Outcome::Success)
}

pub(crate) fn show(context: &Context, out: &mut dyn Write) -> Result<Outcome, CliError> {
    out.write_all(context.config.to_toml()?.as_bytes())?;
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use sysora_agent::Config;

    use super::{check, show};
    use crate::{ConfigSource, Context};

    fn defaults() -> Context {
        Context { config: Config::default(), source: ConfigSource::Defaults }
    }

    #[test]
    fn check_names_where_the_configuration_came_from() {
        let mut out = Vec::new();
        check(&defaults(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "configuration is valid (built-in defaults)\n");
    }

    #[test]
    fn show_prints_a_configuration_that_loads_back_unchanged() {
        let mut out = Vec::new();
        show(&defaults(), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(Config::from_toml(&text).unwrap(), Config::default());
    }
}
