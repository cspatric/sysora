use std::fs::File;
use std::io::Read;
use std::path::Path;

use sysora_agent::Config;
use sysora_reasoner::{CaseFile, MAX_CASE_BYTES};

use super::args::ReasonArgs;
use super::fail;
use crate::CliError;

const LIMIT: u64 = MAX_CASE_BYTES as u64 + 1;

fn parse(text: &str, origin: &str) -> Result<CaseFile, CliError> {
    CaseFile::from_json(text).map_err(|error| fail(format!("{origin}: {error}")))
}

fn from_file(path: &Path) -> Result<CaseFile, CliError> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(LIMIT).read_to_string(&mut text))
        .map_err(|error| fail(format!("cannot read {}: {}", path.display(), error.kind())))?;
    parse(&text, &path.display().to_string())
}

fn looks_like_a_path(argument: &str) -> bool {
    argument.contains('/')
        || Path::new(argument)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

#[cfg(feature = "hub")]
fn from_hub(args: &ReasonArgs, case: &str, tenant: &str, host: &str) -> Result<CaseFile, CliError> {
    let client = crate::args::HubClientArgs {
        hub_config: args.hub_config.clone(),
        socket: args.hub_socket.clone(),
        format: crate::args::Format::Json,
        remote: None,
        identity: None,
        server_name: None,
    };
    let content = super::super::hub::case_content(&client, tenant, host, case)?;
    parse(&content.to_string(), "the Hub case file")
}

pub(super) fn load(args: &ReasonArgs, config: &Config) -> Result<CaseFile, CliError> {
    let Some(case) = args.case.as_deref() else {
        return Err(fail("a case file or an incident id is needed"));
    };
    #[cfg(feature = "hub")]
    if let (Some(tenant), Some(host)) = (&args.hub_tenant, &args.hub_host) {
        return from_hub(args, case, tenant, host);
    }
    let path = Path::new(case);
    if path.is_file() {
        return from_file(path);
    }
    if looks_like_a_path(case) {
        return Err(fail(format!("{} is not a file", path.display())));
    }
    let directory = &config.investigation.cases_dir;
    sysora_agent::cases::latest(directory, case).ok_or_else(|| {
        fail(format!("no case file of the incident `{case}` is in {}", directory.display()))
    })
}
