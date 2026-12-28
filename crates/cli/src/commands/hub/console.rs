use std::error::Error;
use std::io::Write;
use std::time::Duration;

use serde_json::json;
use sysora_agent::Shutdown;
use sysora_console::{Console, ConsoleSettings, Listen};
use sysora_sdk::Client;

use super::server::socket;
use crate::args::{Format, HubConsoleArgs};
use crate::{CliError, Outcome};

fn fail(error: impl Error + Send + Sync + 'static) -> CliError {
    CliError::Console(Box::new(error))
}

fn client(args: &HubConsoleArgs) -> Result<(Client, String), CliError> {
    let hub = &args.client;
    let Some(address) = &hub.remote else {
        let tenant = args.tenant.as_deref().ok_or_else(|| {
            CliError::Console(
                "the local socket serves every tenant, so --tenant says which one the Console shows"
                    .into(),
            )
        })?;
        let path = socket(hub)?;
        let described = format!("unix:{}", path.display());
        let client = Client::unix(path, tenant).map_err(fail)?;
        return Ok((client, described));
    };
    let identity = hub
        .identity
        .as_deref()
        .ok_or_else(|| CliError::Console("--remote needs --identity".into()))?;
    let server_name = hub.server_name.clone().unwrap_or_else(|| {
        address.rsplit_once(':').map_or(address.as_str(), |(host, _)| host).to_owned()
    });
    let client = Client::remote_from_file(address, &server_name, identity).map_err(fail)?;
    let client = match &args.tenant {
        Some(tenant) => client.with_tenant(tenant).map_err(fail)?,
        None => client,
    };
    Ok((client, address.clone()))
}

fn settings(args: &HubConsoleArgs) -> Result<ConsoleSettings, CliError> {
    let mut settings = ConsoleSettings::new(Listen::parse(&args.listen).map_err(fail)?);
    let limits = &mut settings.limits;
    if let Some(value) = args.max_connections {
        limits.max_connections = value;
    }
    if let Some(value) = args.max_per_address {
        limits.max_per_address = value;
    }
    if let Some(value) = args.max_upstream {
        limits.max_upstream = value;
    }
    if let Some(value) = args.hosts_per_page {
        limits.hosts_per_page = value;
    }
    if let Some(value) = args.incidents_per_page {
        limits.incidents_per_page = value;
    }
    if let Some(value) = args.request_timeout {
        limits.request_timeout = value;
    }
    if let Some(value) = args.upstream_timeout {
        limits.upstream_timeout = value;
    }
    settings.validate().map_err(fail)?;
    Ok(settings)
}

fn announce(
    format: Format,
    hub: &str,
    client: &Client,
    console: &Console,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let tenant = client.tenant().or_else(|| client.credential_tenant()).unwrap_or_default();
    let url = console.local_address().map(|address| format!("http://{address}/"));
    let socket = console.socket_path().map(|path| path.display().to_string());
    match format {
        Format::Json => {
            let value = json!({
                "url": url,
                "socket": socket,
                "tenant": tenant,
                "hub": hub,
                "read_only": true,
            });
            serde_json::to_writer(&mut *out, &value)?;
            writeln!(out)?;
        }
        Format::Text => {
            match (&url, &socket) {
                (Some(url), _) => writeln!(out, "Console listening on {url}")?,
                (None, Some(path)) => writeln!(out, "Console listening on the socket {path}")?,
                (None, None) => writeln!(out, "Console listening")?,
            }
            writeln!(out, "Tenant {tenant}, read from the Hub at {hub}")?;
            writeln!(out, "Read-only. It stops on SIGINT or SIGTERM.")?;
        }
    }
    out.flush()?;
    Ok(())
}

pub(super) fn execute(args: &HubConsoleArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let settings = settings(args)?;
    let (client, hub) = client(args)?;
    let shutdown = Shutdown::listen().map_err(fail)?;
    let mut console = Console::start(&client, &settings).map_err(fail)?;
    announce(args.client.format, &hub, &client, &console, out)?;
    while !shutdown.wait(Duration::from_millis(500)) {}
    console.stop();
    Ok(Outcome::Success)
}
