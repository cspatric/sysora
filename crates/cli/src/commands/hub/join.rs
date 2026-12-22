use std::fs::DirBuilder;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use sysora_protocol::Limits;
use sysora_transport::{ClientSettings, EnrollmentToken, enroll};

use crate::args::HubJoinArgs;
use crate::{CliError, Context, Outcome};

pub(super) fn execute(
    args: &HubJoinArgs,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let hub = Context::load(config)?.config.hub;
    let token =
        EnrollmentToken::parse(&args.token).map_err(|error| CliError::Hub(Box::new(error)))?;
    let address = args.address.clone().unwrap_or_else(|| hub.address.clone());
    if address.is_empty() {
        return Err(CliError::Hub("no Hub address: pass --address or set [hub] address".into()));
    }
    let server_name = args.server_name.clone().unwrap_or_else(|| {
        if hub.server_name.is_empty() {
            address.rsplit_once(':').map_or(address.as_str(), |(host, _)| host).to_owned()
        } else {
            hub.server_name.clone()
        }
    });
    let settings = ClientSettings {
        address,
        server_name,
        pin: token.pin(),
        connect_timeout: hub.connect_timeout,
        io_timeout: hub.io_timeout,
        limits: Limits::default(),
    };
    let identity = enroll(&settings, &token, env!("CARGO_PKG_VERSION"), &args.name)
        .map_err(|error| CliError::Hub(Box::new(error)))?;
    if let Some(parent) = hub.identity.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|source| CliError::Write { path: parent.to_path_buf(), source })?;
    }
    identity.save(&hub.identity).map_err(|error| CliError::Hub(Box::new(error)))?;
    let info = identity.info();
    writeln!(out, "Enrolled as host {} in tenant {}.", info.host_id, info.tenant)?;
    writeln!(out, "Identity written to {} (mode 0600).", hub.identity.display())?;
    writeln!(
        out,
        "Set [hub] enabled = true, address and server_name in the agent configuration, then restart the agent."
    )?;
    Ok(Outcome::Success)
}
