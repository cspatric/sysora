use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sysora_agent::Shutdown;
use sysora_hub::{ApiListen, Hub, HubSettings, encode_component, request_unix};
use sysora_telemetry::Timestamp;

use crate::args::{Format, HubClientArgs, HubCommand};
use crate::render::{self, Table};
use crate::{CliError, Outcome};

const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn execute(command: HubCommand, out: &mut dyn Write) -> Result<Outcome, CliError> {
    match command {
        HubCommand::Start(args) => start(&args.hub_config, out),
        HubCommand::Status(args) => {
            let value = get(&args, "/v1/status")?;
            show(&args, &value, out, status_text)
        }
        HubCommand::Tenants(args) => {
            let value = get(&args, "/v1/tenants")?;
            show(&args, &value, out, tenants_text)
        }
        HubCommand::Hosts(args) => {
            let target = format!("/v1/hosts?tenant={}", encode_component(&args.tenant));
            let value = get(&args.client, &target)?;
            show(&args.client, &value, out, hosts_text)
        }
        HubCommand::Incidents(args) => {
            let mut target = format!(
                "/v1/incidents?tenant={}&open={}&limit={}",
                encode_component(&args.tenant),
                args.open,
                args.limit
            );
            if let Some(host) = &args.host {
                target.push_str("&host=");
                target.push_str(&encode_component(host));
            }
            let value = get(&args.client, &target)?;
            show(&args.client, &value, out, incidents_text)
        }
        HubCommand::Case(args) => {
            let target = format!(
                "/v1/cases?tenant={}&host={}&id={}",
                encode_component(&args.tenant),
                encode_component(&args.host),
                encode_component(&args.id)
            );
            let value = get(&args.client, &target)?;
            show(&args.client, &value, out, case_text)
        }
        HubCommand::AgentStatus(args) => {
            let target = format!(
                "/v1/hosts/status?tenant={}&host={}",
                encode_component(&args.tenant),
                encode_component(&args.host)
            );
            let value = get(&args.client, &target)?;
            show(&args.client, &value, out, agent_status_text)
        }
        HubCommand::Enroll(args) => {
            let body = json!({"tenant": args.tenant, "name": args.name});
            let value = call(&args.client, "POST", "/v1/enroll", Some(&body))?;
            show(&args.client, &value, out, enroll_text)
        }
        HubCommand::Revoke(args) => {
            let body = json!({"tenant": args.tenant, "host_id": args.host});
            let value = call(&args.client, "POST", "/v1/revoke", Some(&body))?;
            show(&args.client, &value, out, revoke_text)
        }
        HubCommand::Join(_) => Err(CliError::FeatureDisabled("uplink")),
    }
}

fn start(path: &Path, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let settings = HubSettings::load(path).map_err(|error| CliError::Hub(Box::new(error)))?;
    let shutdown = Shutdown::listen()?;
    let hub = Hub::start(settings).map_err(|error| CliError::Hub(Box::new(error)))?;
    writeln!(out, "Hub listening on {}", hub.address())?;
    writeln!(out, "API socket {}", hub.api_socket().display())?;
    writeln!(out, "CA pin {}", hub.pin().to_hex())?;
    out.flush()?;
    while !shutdown.wait(Duration::from_millis(500)) {}
    hub.stop();
    Ok(Outcome::Success)
}

fn socket(args: &HubClientArgs) -> Result<PathBuf, CliError> {
    if let Some(socket) = &args.socket {
        return Ok(socket.clone());
    }
    let settings =
        HubSettings::load(&args.hub_config).map_err(|error| CliError::Hub(Box::new(error)))?;
    match settings.api().map_err(|error| CliError::Hub(Box::new(error)))? {
        ApiListen::Unix(path) => Ok(path),
    }
}

fn get(args: &HubClientArgs, target: &str) -> Result<Value, CliError> {
    call(args, "GET", target, None)
}

fn call(
    args: &HubClientArgs,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> Result<Value, CliError> {
    let (status, value) = request_unix(&socket(args)?, method, target, body, TIMEOUT)
        .map_err(|error| CliError::Hub(Box::new(error)))?;
    if status == 200 {
        return Ok(value);
    }
    let message = value["error"].as_str().unwrap_or("no message").to_owned();
    Err(CliError::HubAnswer { status, message })
}

fn show(
    args: &HubClientArgs,
    value: &Value,
    out: &mut dyn Write,
    text: fn(&Value, &mut dyn Write) -> std::io::Result<()>,
) -> Result<Outcome, CliError> {
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, value)?;
            writeln!(out)?;
        }
        Format::Text => text(value, out)?,
    }
    Ok(Outcome::Success)
}

fn word(value: &Value) -> String {
    match value {
        Value::Null => "-".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn when(value: &Value) -> String {
    value
        .as_u64()
        .filter(|millis| *millis > 0)
        .map_or_else(|| "-".to_owned(), |millis| render::utc(Timestamp::from_unix_millis(millis)))
}

fn status_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "version          {}", word(&value["version"]))?;
    writeln!(out, "uptime           {} s", word(&value["uptime_seconds"]))?;
    writeln!(out, "connected hosts  {}", word(&value["connected_hosts"]))?;
    writeln!(out, "tenants          {}", word(&value["tenants"]))?;
    writeln!(out, "CA pin           {}", word(&value["pin"]))
}

fn tenants_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let tenants = value["tenants"].as_array().map_or(&[][..], Vec::as_slice);
    if tenants.is_empty() {
        return writeln!(out, "No tenants.");
    }
    for tenant in tenants {
        writeln!(out, "{}", word(tenant))?;
    }
    Ok(())
}

fn hosts_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let hosts = value["hosts"].as_array().map_or(&[][..], Vec::as_slice);
    if hosts.is_empty() {
        return writeln!(out, "No hosts.");
    }
    let mut table = Table::new(&[
        "HOST",
        "NAME",
        "CONNECTED",
        "LAST SEEN",
        "CREDENTIAL",
        "OPEN",
        "LEVEL",
        "REPORTED",
        "VERSION",
    ]);
    for host in hosts {
        table.row(vec![
            word(&host["host_id"]),
            word(&host["name"]),
            word(&host["connected"]),
            when(&host["last_seen_ms"]),
            word(&host["credential"]),
            word(&host["open_incidents"]),
            word(&host["status"]["level"]),
            when(&host["status_at_ms"]),
            word(&host["agent_version"]),
        ]);
    }
    table.write(out, 0)
}

fn incidents_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let incidents = value["incidents"].as_array().map_or(&[][..], Vec::as_slice);
    if incidents.is_empty() {
        return writeln!(out, "No incidents.");
    }
    let mut table = Table::new(&["HOST", "ID", "DOMAIN", "SEVERITY", "STATE", "OPENED", "UPDATED"]);
    for incident in incidents {
        table.row(vec![
            word(&incident["host_id"]),
            word(&incident["id"]),
            word(&incident["domain"]),
            word(&incident["severity"]),
            word(&incident["state"]),
            when(&incident["opened_ms"]),
            when(&incident["updated_ms"]),
        ]);
    }
    table.write(out, 0)
}

fn case_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    match &value["content"] {
        Value::String(text) => writeln!(out, "{text}"),
        other => {
            let text = serde_json::to_string_pretty(other).unwrap_or_default();
            writeln!(out, "{text}")
        }
    }
}

fn agent_status_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let status = &value["status"];
    let omitted = status["omitted"].as_array().map_or_else(String::new, |names| {
        names.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
    });
    let incidents = status["incidents"].as_array().map_or(0, Vec::len);
    writeln!(out, "host             {}", word(&value["host_id"]))?;
    writeln!(out, "boot             {}", word(&value["boot_id"]))?;
    writeln!(out, "sequence         {}", word(&value["seq"]))?;
    writeln!(out, "reported         {}", when(&value["at_ms"]))?;
    writeln!(out, "agent version    {}", word(&status["version"]))?;
    writeln!(out, "running          {}", word(&status["running"]))?;
    writeln!(out, "ticks            {}", word(&status["ticks"]))?;
    writeln!(out, "level            {}", word(&status["governor"]["level"]))?;
    writeln!(out, "open incidents   {incidents}")?;
    if !omitted.is_empty() {
        writeln!(out, "left out         {omitted}")?;
    }
    writeln!(out, "Use --format json for the whole report.")
}

fn enroll_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "{}", word(&value["token"]))?;
    writeln!(out, "Valid until {}, usable once.", when(&value["expires_ms"]))?;
    writeln!(out, "On the host: sysora hub join --token <token> --address <hub:port>")
}

fn revoke_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "Revoked {} credential(s) of host {} in tenant {}.",
        word(&value["revoked_credentials"]),
        word(&value["host_id"]),
        word(&value["tenant"]),
    )
}
