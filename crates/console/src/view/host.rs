use serde_json::Value;
use sysora_sdk::{Host, HostStatus, Incident, IncidentPage, IncidentQuery};

use super::incidents::table;
use super::tree::{self, pick};
use super::{Ctx, Rendered, clip, omitted_note};
use crate::html::{Html, fleet_path, host_path, incident_path, incidents_path};
use crate::text::{ID_CHARS, LABEL_CHARS, NAME_CHARS, TEXT_CHARS};
use crate::upstream::{Failure, Fetch};

const MAX_RESOURCE_LABELS: usize = 32;
const MAX_COLLECTORS: usize = 64;
const MAX_ALERTS: usize = 100;

pub(crate) fn page(fetch: &mut Fetch<'_>, ctx: &Ctx, id: &str) -> Result<Rendered, Failure> {
    let Some(host) = fetch.run(|upstream| upstream.hosts.host(id))? else {
        return Ok(Rendered::not_found("host"));
    };
    let status = fetch.run(|upstream| upstream.hosts.host_status(id))?;
    let query = IncidentQuery { open_only: false, host: Some(id.to_owned()) };
    let incidents = fetch.run(|upstream| upstream.incidents.incidents_page(&query, None))?;
    Ok(render(ctx, &host, status.as_ref(), &incidents))
}

fn row(html: &mut Html, term: &'static str, fill: impl FnOnce(&mut Html)) {
    html.raw("<dt>").raw(term).raw("</dt><dd>");
    fill(html);
    html.raw("</dd>");
}

fn text_or_no_data(html: &mut Html, value: Option<&str>) {
    match value {
        Some(text) if !text.is_empty() => {
            html.field(text, LABEL_CHARS);
        }
        _ => {
            html.raw("no data");
        }
    }
}

fn number_or_no_data(html: &mut Html, value: Option<u64>) {
    match value {
        Some(number) => {
            html.number(number);
        }
        None => {
            html.raw("no data");
        }
    }
}

fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn identity(html: &mut Html, ctx: &Ctx, host: &Host) {
    html.raw("<h2>Identity</h2><dl>");
    row(html, "Host id", |html| {
        html.raw("<code>").field(&host.host_id, ID_CHARS).raw("</code>");
    });
    row(html, "Name", |html| text_or_no_data(html, Some(&host.name)));
    row(html, "Agent version", |html| text_or_no_data(html, Some(&host.agent_version)));
    row(html, "Boot id", |html| text_or_no_data(html, Some(&host.boot_id)));
    row(html, "Connected now", |html| {
        html.raw(if host.connected { "yes" } else { "no" });
    });
    row(html, "Last seen", |html| {
        html.time(host.last_seen_ms, ctx.now_ms);
    });
    row(html, "Clock skew", |html| {
        if host.has_reported() {
            html.number(host.clock_skew_ms).raw(" ms");
        } else {
            html.raw("no data");
        }
    });
    row(html, "Credential", |html| text_or_no_data(html, Some(&host.credential)));
    row(html, "Resource", |html| {
        if host.resource.is_empty() {
            html.raw("no data");
            return;
        }
        for (index, (key, value)) in host.resource.iter().take(MAX_RESOURCE_LABELS).enumerate() {
            if index > 0 {
                html.raw(", ");
            }
            html.field(key, LABEL_CHARS).raw("=").field(value, LABEL_CHARS);
        }
        if host.resource.len() > MAX_RESOURCE_LABELS {
            html.raw(" and ").number(host.resource.len() - MAX_RESOURCE_LABELS).raw(" more");
        }
    });
    html.raw("</dl>");
}

fn glance(html: &mut Html, ctx: &Ctx, host: &Host, status: Option<&HostStatus>) {
    html.raw("<h2>Status</h2>");
    if host.status.is_none() && status.is_none() {
        html.raw("<p class=\"empty\">no data: this host never sent a status document.</p>");
        return;
    }
    let summary = host.status.clone().unwrap_or_default();
    html.raw("<dl>");
    row(html, "Document received", |html| {
        let at = status.map_or(host.status_at_ms.unwrap_or(0), |status| status.at_ms);
        html.time(at, ctx.now_ms);
    });
    row(html, "Agent running", |html| match summary.running {
        Some(flag) => {
            html.raw(if flag { "yes" } else { "no" });
        }
        None => {
            html.raw("no data");
        }
    });
    row(html, "Agent version", |html| text_or_no_data(html, summary.version.as_deref()));
    row(html, "Ticks", |html| number_or_no_data(html, summary.ticks));
    row(html, "Written by the agent", |html| {
        html.time(summary.updated_at.unwrap_or(0), ctx.now_ms);
    });
    row(html, "Governor level", |html| text_or_no_data(html, summary.level.as_deref()));
    row(html, "Open incidents at the agent", |html| {
        number_or_no_data(html, summary.open_incidents);
    });
    row(html, "Left out by the Hub", |html| {
        if summary.omitted.is_empty() {
            html.raw("nothing");
        } else {
            for (index, name) in summary.omitted.iter().take(16).enumerate() {
                if index > 0 {
                    html.raw(", ");
                }
                html.field(name, LABEL_CHARS);
            }
        }
    });
    html.raw("</dl>");
}

fn models(html: &mut Html, document: Option<&Value>) {
    html.raw("<h2>Models</h2>");
    let Some(models) = document.and_then(|document| pick(document, &["models"])) else {
        html.raw("<p class=\"empty\">no data: the status document has no model section.</p>");
        return;
    };
    let state = models.get("state").and_then(Value::as_str);
    html.raw("<dl>");
    row(html, "Model pack", |html| text_or_no_data(html, state));
    if state == Some("loaded") {
        let count = |name: &str| models.get(name).and_then(Value::as_array).map(Vec::len);
        row(html, "Models loaded", |html| {
            number_or_no_data(html, count("loaded").and_then(|n| u64::try_from(n).ok()));
        });
        row(html, "Models rejected", |html| {
            number_or_no_data(html, count("rejected").and_then(|n| u64::try_from(n).ok()));
        });
        row(html, "Memory used", |html| {
            number_or_no_data(html, models.get("used_bytes").and_then(Value::as_u64));
            html.raw(" of ");
            number_or_no_data(html, models.get("budget_bytes").and_then(Value::as_u64));
            html.raw(" bytes");
        });
    }
    if matches!(state, Some("missing" | "invalid")) {
        row(html, "Directory", |html| {
            text_or_no_data(html, models.get("dir").and_then(Value::as_str));
        });
    }
    if state == Some("invalid") {
        row(html, "Error", |html| {
            html.field(
                models.get("error").and_then(Value::as_str).unwrap_or("no data"),
                TEXT_CHARS,
            );
        });
    }
    html.raw("</dl><details><summary>Model section of the status document</summary>");
    tree::render(html, models);
    html.raw("</details>");
}

fn series(html: &mut Html, document: Option<&Value>) {
    html.raw(
        "<h2>Series and collectors</h2><p class=\"note\">The Hub holds the last status document of a host, not its series values. \
         These are the counts the agent reported about its own series store.</p>",
    );
    let Some(document) = document else {
        html.raw("<p class=\"empty\">no data</p>");
        return;
    };
    let count = |name: &str| pick(document, &["store", name]).and_then(Value::as_u64);
    html.raw("<dl>");
    row(html, "Series held by the agent", |html| number_or_no_data(html, count("series")));
    row(html, "Samples rejected by the series limit", |html| {
        number_or_no_data(html, count("rejected_by_series_limit"));
    });
    row(html, "Samples rejected as not finite", |html| {
        number_or_no_data(html, count("rejected_not_finite"));
    });
    row(html, "Samples rejected as out of order", |html| {
        number_or_no_data(html, count("rejected_out_of_order"));
    });
    html.raw("</dl>");
    let Some(collectors) = pick(document, &["collectors"]).and_then(Value::as_array) else {
        return;
    };
    if collectors.is_empty() {
        html.raw("<p class=\"empty\">The agent reported no collector.</p>");
        return;
    }
    html.raw(
        "<table><caption>Collectors as the agent reported them.</caption><thead><tr><th scope=\"col\">Collector</th>\
         <th scope=\"col\">State</th><th scope=\"col\">Runs</th><th scope=\"col\">Failures</th>\
         <th scope=\"col\">Samples in the last run</th><th scope=\"col\">Last error</th></tr></thead><tbody>",
    );
    for collector in collectors.iter().take(MAX_COLLECTORS) {
        let field = |name: &str| scalar(collector.get(name));
        html.raw("<tr><td>");
        text_or_no_data(html, field("name").as_deref());
        html.raw("</td><td>");
        text_or_no_data(html, field("state").as_deref());
        html.raw("</td><td>");
        text_or_no_data(html, field("runs").as_deref());
        html.raw("</td><td>");
        text_or_no_data(html, field("failures").as_deref());
        html.raw("</td><td>");
        text_or_no_data(html, field("last_samples").as_deref());
        html.raw("</td><td>");
        match field("last_error") {
            Some(error) if !error.is_empty() => {
                html.field(&error, TEXT_CHARS);
            }
            _ => {
                html.raw("none");
            }
        }
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    if collectors.len() > MAX_COLLECTORS {
        html.raw("<p class=\"note\">").number(collectors.len() - MAX_COLLECTORS);
        html.raw(" more collectors are in the status document below.</p>");
    }
}

fn model_alerts(html: &mut Html, ctx: &Ctx, incidents: &[Incident]) {
    html.raw(
        "<h2>Model alerts and shadow records</h2><p class=\"note\">A model alert reaches the Hub only as a finding inside an incident, \
         and its id starts with model/. Shadow records, which a model writes without raising anything, are kept by the agent and \
         are not sent to the Hub, so the Hub holds none.</p>",
    );
    let mut alerts = Vec::new();
    for incident in incidents {
        let Some(record) = &incident.record else { continue };
        for member in &record.incident.members {
            if member.finding.starts_with("model/") {
                alerts.push((incident, member));
            }
        }
    }
    if alerts.is_empty() {
        html.raw("<p class=\"empty\">No model finding in the ");
        html.number(incidents.len()).raw(" most recent incidents of this host.</p>");
        return;
    }
    html.raw(
        "<table><caption>Model findings in the most recent incidents of this host.</caption><thead><tr>\
         <th scope=\"col\">Finding</th><th scope=\"col\">Incident</th><th scope=\"col\">Severity</th>\
         <th scope=\"col\">Summary</th><th scope=\"col\">Since</th><th scope=\"col\">Cleared</th></tr></thead><tbody>",
    );
    let total = alerts.len();
    for (incident, member) in alerts.into_iter().take(MAX_ALERTS) {
        html.raw("<tr><td><code>").field(&member.finding, TEXT_CHARS).raw("</code></td><td>");
        html.link(&incident_path(&incident.host_id, &incident.id), &incident.id, ID_CHARS)
            .raw("</td><td>");
        html.field(&member.severity, LABEL_CHARS).raw("</td><td>");
        html.field(&member.summary, TEXT_CHARS).raw("</td><td>");
        html.time(member.since.unwrap_or(0), ctx.now_ms).raw("</td><td>");
        match member.cleared_at {
            Some(ms) => html.time(ms, ctx.now_ms),
            None => html.raw("still raised"),
        };
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, total.saturating_sub(MAX_ALERTS), MAX_ALERTS, "model findings");
}

fn host_incidents(html: &mut Html, ctx: &Ctx, host: &Host, page: &IncidentPage) {
    html.raw("<h2>Incidents</h2>");
    if page.incidents.is_empty() {
        html.raw("<p class=\"empty\">This host has no incident.</p>");
        return;
    }
    table(
        html,
        ctx,
        &page.incidents,
        "Most recent incidents of this host, newest update first.",
        false,
    );
    if page.next.is_some() {
        html.raw("<p>");
        html.link(
            &incidents_path(Some(&host.host_id), false, None),
            "All incidents of this host",
            60,
        );
        html.raw("</p>");
    }
}

pub(crate) fn render(
    ctx: &Ctx,
    host: &Host,
    status: Option<&HostStatus>,
    incidents: &IncidentPage,
) -> Rendered {
    let label = if host.name.is_empty() { host.host_id.as_str() } else { host.name.as_str() };
    let document = status.map(|status| &status.status);
    let mut html = Html::new();
    html.raw("<h1>Host <code>").field(label, NAME_CHARS).raw("</code></h1><p>");
    html.link(&fleet_path(None), "Back to the fleet", 40).raw(" ");
    html.link(&host_path(&host.host_id), "Reload this host", 40).raw("</p>");
    identity(&mut html, ctx, host);
    glance(&mut html, ctx, host, status);
    models(&mut html, document);
    series(&mut html, document);
    let limit = usize::try_from(ctx.incidents_per_page).unwrap_or(usize::MAX);
    let (recent, _) = clip(&incidents.incidents, limit);
    model_alerts(&mut html, ctx, recent);
    host_incidents(&mut html, ctx, host, incidents);
    html.raw("<h2>Status document</h2>");
    match document {
        Some(document) => {
            html.raw("<details><summary>Everything the Hub holds from the last status document</summary>");
            tree::render(&mut html, document);
            html.raw("</details>");
        }
        None => {
            html.raw(
                "<p class=\"empty\">no data: the Hub holds no status document for this host.</p>",
            );
        }
    }
    Rendered::ok(format!("Host {label}"), html)
}
