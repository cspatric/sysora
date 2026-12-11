use std::env::consts::{ARCH, OS};
use std::io::Write;

use crate::{CliError, Outcome};

pub(crate) fn execute(out: &mut dyn Write) -> Result<Outcome, CliError> {
    writeln!(out, "sysora {} ({ARCH}-{OS})", env!("CARGO_PKG_VERSION"))?;
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use super::execute;

    #[test]
    fn prints_the_package_version_and_the_platform() {
        let mut out = Vec::new();
        execute(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with(&format!("sysora {} (", env!("CARGO_PKG_VERSION"))), "{text}");
        assert!(text.trim_end().ends_with("-linux)") || text.trim_end().ends_with(')'));
    }
}
