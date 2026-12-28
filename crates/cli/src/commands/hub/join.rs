use std::fs::DirBuilder;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::time::Duration;

use sysora_protocol::Limits;
use sysora_transport::{ClientSettings, EnrollmentToken, Identity, enroll};

use crate::args::{HubJoinArgs, HubRole};
use crate::{CliError, Context, Outcome};

pub(super) fn execute(
    args: &HubJoinArgs,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if args.role == HubRole::Operator {
        return operator(args, out);
    }
    if args.identity.is_some() {
        return Err(CliError::Hub(
            "--identity is for --role operator, a host identity is written to [hub] identity"
                .into(),
        ));
    }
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
    save(&identity, &hub.identity)?;
    let info = identity.info();
    writeln!(out, "Enrolled as host {} in tenant {}.", info.host_id, info.tenant)?;
    writeln!(out, "Identity written to {} (mode 0600).", hub.identity.display())?;
    writeln!(
        out,
        "Set [hub] enabled = true, address and server_name in the agent configuration, then restart the agent."
    )?;
    Ok(Outcome::Success)
}

fn save(identity: &Identity, path: &Path) -> Result<(), CliError> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|source| CliError::Write { path: parent.to_path_buf(), source })?;
    }
    identity.save(path).map_err(|error| CliError::Hub(Box::new(error)))
}

fn operator(args: &HubJoinArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let path = args
        .identity
        .as_deref()
        .ok_or_else(|| CliError::Hub("--role operator needs --identity PATH".into()))?;
    let address = args
        .address
        .clone()
        .filter(|address| !address.is_empty())
        .ok_or_else(|| CliError::Hub("--role operator needs --address HOST:PORT".into()))?;
    let token =
        EnrollmentToken::parse(&args.token).map_err(|error| CliError::Hub(Box::new(error)))?;
    let server_name = args.server_name.clone().unwrap_or_else(|| {
        address.rsplit_once(':').map_or(address.as_str(), |(host, _)| host).to_owned()
    });
    let settings = ClientSettings {
        address: address.clone(),
        server_name,
        pin: token.pin(),
        connect_timeout: Duration::from_secs(10),
        io_timeout: Duration::from_secs(10),
        limits: Limits::default(),
    };
    let identity = enroll(&settings, &token, env!("CARGO_PKG_VERSION"), &args.name)
        .map_err(|error| CliError::Hub(Box::new(error)))?;
    save(&identity, path)?;
    let info = identity.info();
    writeln!(out, "Enrolled as operator {} in tenant {}.", info.host_id, info.tenant)?;
    writeln!(out, "Identity written to {} (mode 0600).", path.display())?;
    writeln!(
        out,
        "Read the Hub with: sysora hub hosts --remote <hub:operator-port> --identity {} --tenant {}",
        path.display(),
        info.tenant
    )?;
    Ok(Outcome::Success)
}
