use sysora_sdk::{Host, HostPage, HubStatus};

use super::{Ctx, Rendered, clip, omitted_note};
use crate::html::{Html, fixed_path, fleet_path, host_path};
use crate::text::{ID_CHARS, LABEL_CHARS, NAME_CHARS};
use crate::upstream::{Failure, Fetch};

pub(crate) fn page(
    fetch: &mut Fetch<'_>,
    ctx: &Ctx,
    after: Option<&str>,
) -> Result<Rendered, Failure> {
    let hub = fetch.run(|upstream| upstream.hosts.status())?;
    let hosts = fetch.run(|upstream| upstream.hosts.hosts_page(after))?;
    Ok(render(ctx, &hub, &hosts, after.is_some()))
}

fn row(html: &mut Html, ctx: &Ctx, host: &Host) {
    let label = if host.name.is_empty() { host.host_id.as_str() } else { host.name.as_str() };
    html.raw("<tr><td>").link(&host_path(&host.host_id), label, NAME_CHARS).raw("</td><td>");
    html.raw(if host.connected { "yes" } else { "no" }).raw("</td><td>");
    html.time(host.last_seen_ms, ctx.now_ms).raw("</td><td>");
    if host.agent_version.is_empty() {
        html.raw("no data");
    } else {
        html.field(&host.agent_version, LABEL_CHARS);
    }
    html.raw("</td><td>").number(host.open_incidents).raw("</td><td>");
    match host.status.as_ref().and_then(|status| status.level.as_deref()) {
        Some(level) => html.field(level, LABEL_CHARS),
        None => html.raw("no data"),
    };
    html.raw("</td><td>");
    html.time(host.status_at_ms.unwrap_or(0), ctx.now_ms);
    html.raw("</td></tr>");
}

pub(crate) fn render(ctx: &Ctx, hub: &HubStatus, page: &HostPage, continued: bool) -> Rendered {
    let mut html = Html::new();
    html.raw("<h1>Fleet</h1><dl><dt>Hub version</dt><dd>");
    if hub.version.is_empty() {
        html.raw("no data");
    } else {
        html.field(&hub.version, LABEL_CHARS);
    }
    html.raw("</dd><dt>Hosts connected now</dt><dd>").number(hub.connected_hosts);
    html.raw("</dd><dt>Hub uptime</dt><dd>").number(hub.uptime_seconds).raw(" s</dd></dl>");
    html.raw("<h2>Hosts</h2>");
    let limit = usize::try_from(ctx.hosts_per_page).unwrap_or(usize::MAX);
    let (hosts, omitted) = clip(&page.hosts, limit);
    if hosts.is_empty() {
        html.raw("<p class=\"empty\">");
        if continued {
            html.raw("No more hosts after this point.");
        } else {
            html.raw(
                "No host of this tenant has enrolled yet. A host appears here after it joined the Hub with a one-time token.",
            );
        }
        html.raw("</p>");
    } else {
        html.raw("<table><caption>Hosts of this tenant, ordered by host id. ");
        html.number(hosts.len()).raw(" shown, at most ").number(ctx.hosts_per_page);
        html.raw(" per page. A time of no data means the host never reported it.</caption>");
        html.raw(
            "<thead><tr><th scope=\"col\">Host</th><th scope=\"col\">Connected</th>\
             <th scope=\"col\">Last seen</th><th scope=\"col\">Agent</th>\
             <th scope=\"col\">Open incidents</th><th scope=\"col\">Level</th>\
             <th scope=\"col\">Status reported</th></tr></thead><tbody>",
        );
        for host in hosts {
            row(&mut html, ctx, host);
        }
        html.raw("</tbody></table>");
        omitted_note(&mut html, omitted, hosts.len(), "hosts");
    }
    html.raw("<p>");
    if continued {
        html.link(&fleet_path(None), "First page", 40).raw(" ");
    }
    match &page.next {
        Some(next) => {
            html.link(&fleet_path(Some(next)), "Next hosts", 40);
        }
        None => {
            html.raw("End of the list.");
        }
    }
    html.raw("</p><p>");
    html.link(&fixed_path("/incidents"), "Incidents of this tenant", ID_CHARS).raw("</p>");
    Rendered::ok("Fleet", html)
}
