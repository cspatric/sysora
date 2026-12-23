use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use sysora_agent::Shutdown;
use sysora_hub::{ApiListen, Hub, HubSettings, encode_component, request_remote, request_unix};
use sysora_telemetry::Timestamp;
use sysora_transport::Identity;

use crate::args::{Format, HubClientArgs, HubCommand, HubNotifyCommand, HubOtelCommand};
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
        HubCommand::Operators(args) => {
            let target = format!("/v1/operators?tenant={}", encode_component(&args.tenant));
            let value = get(&args.client, &target)?;
            show(&args.client, &value, out, operators_text)
        }
        HubCommand::Notify(args) => match args.command {
            HubNotifyCommand::Test(test) => {
                let body = json!({"channel": test.channel, "dry_run": test.dry_run});
                let value = call(&test.client, "POST", "/v1/notify/test", Some(&body))?;
                let outcome = show(&test.client, &value, out, notify_test_text)?;
                let failed = value["dry_run"] != true && value["delivered"] != true;
                Ok(if failed { Outcome::Failure } else { outcome })
            }
            HubNotifyCommand::Status(client) => {
                let value = get(&client, "/v1/notify")?;
                show(&client, &value, out, notify_status_text)
            }
        },
        HubCommand::Otel(args) => match args.command {
            HubOtelCommand::Test(test) => {
                let body = json!({"dry_run": test.dry_run});
                let value = call(&test.client, "POST", "/v1/otel/test", Some(&body))?;
                let outcome = show(&test.client, &value, out, otel_test_text)?;
                let failed = value["dry_run"] != true && value["delivered"] != true;
                Ok(if failed { Outcome::Failure } else { outcome })
            }
            HubOtelCommand::Status(client) => {
                let value = get(&client, "/v1/otel")?;
                show(&client, &value, out, otel_status_text)
            }
        },
        HubCommand::Enroll(args) => {
            let body = json!({"tenant": args.tenant, "name": args.name, "role": args.role.name()});
            let value = call(&args.client, "POST", "/v1/enroll", Some(&body))?;
            show(&args.client, &value, out, enroll_text)
        }
        HubCommand::Revoke(args) => {
            let body = json!({"tenant": args.tenant, "host_id": args.host});
            let value = call(&args.client, "POST", "/v1/revoke", Some(&body))?;
            show(&args.client, &value, out, revoke_text)
        }
        HubCommand::Console(args) => super::console::execute(&args, out),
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

#[cfg(feature = "reasoner")]
pub(super) fn case_content(
    client: &HubClientArgs,
    tenant: &str,
    host: &str,
    id: &str,
) -> Result<Value, CliError> {
    let target = format!(
        "/v1/cases?tenant={}&host={}&id={}",
        encode_component(tenant),
        encode_component(host),
        encode_component(id)
    );
    let value = get(client, &target)?;
    Ok(value["content"].clone())
}

pub(super) fn socket(args: &HubClientArgs) -> Result<PathBuf, CliError> {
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
    let (status, value) = match &args.remote {
        Some(address) => remote(args, address, method, target)?,
        None => request_unix(&socket(args)?, method, target, body, TIMEOUT)
            .map_err(|error| CliError::Hub(Box::new(error)))?,
    };
    if status == 200 {
        return Ok(value);
    }
    let message = value["error"].as_str().unwrap_or("no message").to_owned();
    Err(CliError::HubAnswer { status, message })
}

fn remote(
    args: &HubClientArgs,
    address: &str,
    method: &str,
    target: &str,
) -> Result<(u16, Value), CliError> {
    let administrative = ["/v1/operators", "/v1/notify", "/v1/otel"];
    if method != "GET" || administrative.iter().any(|prefix| target.starts_with(prefix)) {
        return Err(CliError::Hub(
            "this command changes or administers the Hub and needs the local API socket, --remote only reads"
                .into(),
        ));
    }
    let path = args
        .identity
        .as_deref()
        .ok_or_else(|| CliError::Hub("--remote needs --identity".into()))?;
    let identity =
        Identity::load(path).map_err(|error| CliError::Hub(Box::new(error)))?.ok_or_else(|| {
            CliError::Hub(format!("no operator identity at {}", path.display()).into())
        })?;
    let server_name = args
        .server_name
        .clone()
        .unwrap_or_else(|| address.rsplit_once(':').map_or(address, |(host, _)| host).to_owned());
    request_remote(&identity, address, &server_name, target, TIMEOUT)
        .map_err(|error| CliError::Hub(Box::new(error)))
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
    if value["role"] == "operator" {
        writeln!(
            out,
            "Where the operator works: sysora hub join --role operator --token <token> --address <hub:operator-port> --identity <path>"
        )
    } else {
        writeln!(out, "On the host: sysora hub join --token <token> --address <hub:port>")
    }
}

fn operators_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let operators = value["operators"].as_array().map_or(&[][..], Vec::as_slice);
    if operators.is_empty() {
        return writeln!(out, "No operators.");
    }
    let mut table = Table::new(&["OPERATOR", "CREDENTIAL", "CREATED", "EXPIRES"]);
    for operator in operators {
        table.row(vec![
            word(&operator["operator_id"]),
            word(&operator["credential"]),
            when(&operator["created_ms"]),
            when(&operator["not_after_ms"]),
        ]);
    }
    table.write(out, 0)
}

fn notify_test_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(out, "channel   {} ({})", word(&value["channel"]), word(&value["kind"]))?;
    let result = if value["dry_run"] == true {
        "dry run, nothing was sent"
    } else if value["delivered"] == true {
        "delivered"
    } else {
        "not delivered"
    };
    writeln!(out, "result    {result}")?;
    if !value["status"].is_null() {
        writeln!(out, "status    HTTP {}", word(&value["status"]))?;
    }
    if !value["error"].is_null() {
        writeln!(out, "error     {}", word(&value["error"]))?;
    }
    writeln!(out, "message   {}", word(&value["rendered"]))
}

fn notify_status_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let channels = value["channels"].as_array().map_or(&[][..], Vec::as_slice);
    if channels.is_empty() {
        return writeln!(out, "No notification channels.");
    }
    let mut table = Table::new(&[
        "CHANNEL",
        "KIND",
        "MODE",
        "QUEUED",
        "SENT",
        "FAILED",
        "RETRIED",
        "DROPPED",
        "LIMITED",
        "DEDUP",
        "FILTERED",
        "LAST SENT",
    ]);
    for channel in channels {
        let counter = |name: &str| word(&channel[name]);
        table.row(vec![
            word(&channel["name"]),
            word(&channel["kind"]),
            if channel["dry_run"] == true { "dry run" } else { "live" }.to_owned(),
            counter("queue_depth"),
            counter("sent"),
            counter("failed"),
            counter("retried"),
            counter("dropped"),
            counter("rate_limited"),
            counter("deduplicated"),
            counter("filtered"),
            when(&channel["last_sent_ms"]),
        ]);
    }
    table.write(out, 0)?;
    for channel in channels {
        if let Some(error) = channel["last_error"].as_str() {
            writeln!(out, "{}: last error: {error}", word(&channel["name"]))?;
        }
    }
    Ok(())
}

fn otel_test_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let result = if value["dry_run"] == true {
        "dry run, nothing was sent"
    } else if value["delivered"] == true {
        "delivered"
    } else {
        "not delivered"
    };
    writeln!(out, "result    {result}")?;
    if !value["status"].is_null() {
        writeln!(out, "status    HTTP {}", word(&value["status"]))?;
    }
    if !value["error"].is_null() {
        writeln!(out, "error     {}", word(&value["error"]))?;
    }
    writeln!(out, "request   {}", word(&value["rendered"]))
}

fn otel_status_text(value: &Value, out: &mut dyn Write) -> std::io::Result<()> {
    let export = &value["export"];
    writeln!(out, "endpoint     {}", word(&export["endpoint"]))?;
    let mode = if export["dry_run"] == true { "dry run" } else { "live" };
    writeln!(out, "mode         {mode}")?;
    for (label, name) in [
        ("queue", "queue_depth"),
        ("queued", "queued"),
        ("exported", "exported"),
        ("failed", "failed"),
        ("rejected", "rejected"),
        ("dropped", "dropped"),
        ("retried", "retried"),
        ("requests", "requests"),
        ("rehearsed", "rehearsed"),
    ] {
        writeln!(out, "{label:<12} {}", word(&export[name]))?;
    }
    writeln!(out, "last export  {}", when(&export["last_export_ms"]))?;
    if let Some(error) = export["last_error"].as_str() {
        writeln!(out, "last error   {error}")?;
    }
    Ok(())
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
