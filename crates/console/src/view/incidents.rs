use sysora_sdk::{Incident, IncidentPage, IncidentQuery};

use super::{Ctx, Rendered, clip, omitted_note};
use crate::html::{Html, fleet_path, host_path, incident_path, incidents_path};
use crate::text::{ID_CHARS, LABEL_CHARS};
use crate::upstream::{Failure, Fetch};

pub(crate) fn page(
    fetch: &mut Fetch<'_>,
    ctx: &Ctx,
    host: Option<&str>,
    open_only: bool,
    before: Option<&str>,
) -> Result<Rendered, Failure> {
    let query = IncidentQuery { open_only, host: host.map(str::to_owned) };
    let page = fetch.run(|upstream| upstream.incidents.incidents_page(&query, before))?;
    Ok(render(ctx, &page, host, open_only, before.is_some()))
}

pub(crate) fn findings_text(incident: &Incident) -> (usize, bool, bool) {
    match &incident.record {
        Some(record) => {
            let members = &record.incident.members;
            let model = members.iter().any(|member| member.finding.starts_with("model/"));
            (members.len(), model, true)
        }
        None => (0, false, false),
    }
}

pub(crate) fn table(
    html: &mut Html,
    ctx: &Ctx,
    incidents: &[Incident],
    caption: &str,
    show_host: bool,
) {
    html.raw("<table><caption>")
        .field(caption, 200)
        .raw("</caption><thead><tr><th scope=\"col\">Incident</th>");
    if show_host {
        html.raw("<th scope=\"col\">Host</th>");
    }
    html.raw(
        "<th scope=\"col\">Domain</th><th scope=\"col\">Severity</th><th scope=\"col\">State</th>\
         <th scope=\"col\">Opened</th><th scope=\"col\">Updated</th><th scope=\"col\">Findings</th></tr></thead><tbody>",
    );
    let limit = usize::try_from(ctx.incidents_per_page).unwrap_or(usize::MAX);
    let (incidents, omitted) = clip(incidents, limit);
    for incident in incidents {
        html.raw("<tr><td>").link(
            &incident_path(&incident.host_id, &incident.id),
            &incident.id,
            ID_CHARS,
        );
        html.raw("</td><td>");
        if show_host {
            html.link(&host_path(&incident.host_id), &incident.host_id, ID_CHARS).raw("</td><td>");
        }
        html.field(&incident.domain, LABEL_CHARS).raw("</td><td>");
        html.field(&incident.severity, LABEL_CHARS).raw("</td><td>");
        html.raw(incident.state.as_str()).raw("</td><td>");
        html.time(incident.opened_ms, ctx.now_ms).raw("</td><td>");
        html.time(incident.updated_ms, ctx.now_ms).raw("</td><td>");
        match findings_text(incident) {
            (_, _, false) => html.raw("record unreadable"),
            (count, true, true) => html.number(count).raw(", including model findings"),
            (count, false, true) => html.number(count),
        };
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, omitted, incidents.len(), "incidents");
}

pub(crate) fn render(
    ctx: &Ctx,
    page: &IncidentPage,
    host: Option<&str>,
    open_only: bool,
    continued: bool,
) -> Rendered {
    let mut html = Html::new();
    html.raw("<h1>Incidents</h1><p>");
    html.raw(if open_only {
        "Showing open incidents only. "
    } else {
        "Showing every incident the Hub holds. "
    });
    html.raw("At most ").number(ctx.incidents_per_page).raw(" per page. ");
    if open_only {
        html.link(&incidents_path(host, false, None), "Show all", 40);
    } else {
        html.link(&incidents_path(host, true, None), "Show open only", 40);
    }
    html.raw("</p>");
    if let Some(host) = host {
        html.raw("<p>For host <code>").field(host, ID_CHARS).raw("</code>. ");
        html.link(&incidents_path(None, open_only, None), "Show every host", 40).raw("</p>");
    }
    if page.incidents.is_empty() {
        html.raw("<p class=\"empty\">");
        html.raw(if continued { "No older incidents." } else { "No incident matches." });
        html.raw("</p>");
    } else {
        table(
            &mut html,
            ctx,
            &page.incidents,
            "Newest update first. A state of unresolved_at_restart means the agent restarted while the incident was open.",
            host.is_none(),
        );
    }
    html.raw("<p>");
    if continued {
        html.link(&incidents_path(host, open_only, None), "Newest incidents", 40).raw(" ");
    }
    match &page.next {
        Some(next) => {
            html.link(&incidents_path(host, open_only, Some(next)), "Older incidents", 40);
        }
        None => {
            html.raw("End of the list.");
        }
    }
    html.raw("</p><p>");
    html.link(&fleet_path(None), "Back to the fleet", 40).raw("</p>");
    Rendered::ok("Incidents", html)
}
