use sysora_sdk::{CaseDocument, CaseFile, Incident, IncidentRecord, Member};

use super::{Ctx, MAX_ROWS, Rendered, clip, omitted_note, tree};
use crate::html::{Html, fixed_path, host_path};
use crate::text::{ID_CHARS, LABEL_CHARS, TEXT_CHARS};
use crate::upstream::{Failure, Fetch};

const MAX_LISTED: usize = 12;
const MAX_LABELS: usize = 8;

pub(crate) fn page(
    fetch: &mut Fetch<'_>,
    ctx: &Ctx,
    host: &str,
    id: &str,
) -> Result<Rendered, Failure> {
    let Some(incident) = fetch.run(|upstream| upstream.incidents.incident(host, id))? else {
        return Ok(Rendered::not_found("incident"));
    };
    let case = fetch.run(|upstream| upstream.incidents.case_file(host, id))?;
    Ok(render(ctx, &incident, case.as_ref()))
}

fn percent(belief: f64) -> String {
    if belief.is_finite() && (0.0..=1.0).contains(&belief) {
        format!("{:.0}%", belief * 100.0)
    } else {
        "no data".to_owned()
    }
}

fn joined(html: &mut Html, items: &[String]) {
    if items.is_empty() {
        html.raw("none");
        return;
    }
    for (index, item) in items.iter().take(MAX_LISTED).enumerate() {
        if index > 0 {
            html.raw(", ");
        }
        html.field(item, LABEL_CHARS);
    }
    if items.len() > MAX_LISTED {
        html.raw(" and ").number(items.len() - MAX_LISTED).raw(" more");
    }
}

fn row(html: &mut Html, term: &'static str, fill: impl FnOnce(&mut Html)) {
    html.raw("<dt>").raw(term).raw("</dt><dd>");
    fill(html);
    html.raw("</dd>");
}

fn summary(html: &mut Html, ctx: &Ctx, incident: &Incident) {
    html.raw("<dl>");
    row(html, "Host", |html| {
        html.link(&host_path(&incident.host_id), &incident.host_id, ID_CHARS);
    });
    row(html, "Domain", |html| {
        html.field(&incident.domain, LABEL_CHARS);
    });
    row(html, "Severity", |html| {
        html.field(&incident.severity, LABEL_CHARS);
        if let Some(record) = &incident.record
            && !record.incident.peak_severity.is_empty()
        {
            html.raw(", peak ").field(&record.incident.peak_severity, LABEL_CHARS);
        }
    });
    row(html, "State", |html| {
        html.raw(incident.state.as_str());
    });
    row(html, "Opened", |html| {
        html.time(incident.opened_ms, ctx.now_ms);
    });
    row(html, "Last updated", |html| {
        html.time(incident.updated_ms, ctx.now_ms);
    });
    row(html, "Resolved", |html| match incident.resolved_ms {
        Some(ms) => {
            html.time(ms, ctx.now_ms);
        }
        None => {
            html.raw("not resolved");
        }
    });
    row(html, "Hub stored the latest record", |html| {
        html.time(incident.received_ms, ctx.now_ms);
    });
    row(html, "Latest change", |html| match &incident.record {
        Some(record) if !record.change.is_empty() => {
            html.field(&record.change, LABEL_CHARS);
        }
        _ => {
            html.raw("no data");
        }
    });
    html.raw("</dl>");
}

#[derive(Debug)]
struct Event {
    at: u64,
    kind: &'static str,
    detail: String,
}

fn events(incident: &Incident, document: Option<&CaseDocument>) -> (Vec<Event>, usize) {
    let mut list = vec![Event {
        at: incident.opened_ms,
        kind: "Incident opened",
        detail: incident.domain.clone(),
    }];
    if let Some(record) = &incident.record {
        for member in &record.incident.members {
            let since = member.since.unwrap_or(0);
            list.push(Event { at: since, kind: "Finding raised", detail: member.finding.clone() });
            if let Some(last) = member.last_raised_at
                && last > since
            {
                list.push(Event {
                    at: last,
                    kind: "Finding raised again",
                    detail: member.finding.clone(),
                });
            }
            if let Some(cleared) = member.cleared_at {
                list.push(Event {
                    at: cleared,
                    kind: "Finding cleared",
                    detail: member.finding.clone(),
                });
            }
        }
    }
    if let Some(ms) = incident.resolved_ms {
        list.push(Event { at: ms, kind: "Incident resolved", detail: String::new() });
    }
    if let Some(document) = document {
        list.push(Event {
            at: document.opened_at.unwrap_or(0),
            kind: "Investigation opened",
            detail: document.trigger.clone(),
        });
    }
    list.push(Event {
        at: incident.received_ms,
        kind: "Hub stored the latest record",
        detail: String::new(),
    });
    list.sort_by_key(|event| if event.at == 0 { u64::MAX } else { event.at });
    let omitted = list.len().saturating_sub(MAX_ROWS);
    list.truncate(MAX_ROWS);
    (list, omitted)
}

fn timeline(html: &mut Html, ctx: &Ctx, incident: &Incident, document: Option<&CaseDocument>) {
    html.raw("<h2>Timeline</h2><ol class=\"timeline\">");
    let (list, omitted) = events(incident, document);
    for event in &list {
        html.raw("<li>");
        html.time(event.at, ctx.now_ms).raw(": <strong>").raw(event.kind).raw("</strong>");
        if !event.detail.is_empty() {
            html.raw(" <code>").field(&event.detail, TEXT_CHARS).raw("</code>");
        }
        html.raw("</li>");
    }
    html.raw("</ol>");
    omitted_note(html, omitted, list.len(), "events");
}

fn labels(html: &mut Html, member: &Member) {
    if member.labels.is_empty() {
        html.raw("none");
        return;
    }
    for (index, (key, value)) in member.labels.iter().take(MAX_LABELS).enumerate() {
        if index > 0 {
            html.raw(", ");
        }
        html.field(key, LABEL_CHARS).raw("=").field(value, LABEL_CHARS);
    }
    if member.labels.len() > MAX_LABELS {
        html.raw(" and ").number(member.labels.len() - MAX_LABELS).raw(" more");
    }
}

fn findings(html: &mut Html, ctx: &Ctx, incident: &Incident) {
    html.raw("<h2>Findings in this incident</h2>");
    let Some(record) = &incident.record else {
        match &incident.unreadable_detail {
            Some(detail) => {
                html.raw(
                    "<p>The stored record of this incident could not be read as an incident record. This is what the Hub holds:</p>",
                );
                tree::render(html, detail);
            }
            None => {
                html.raw("<p class=\"empty\">no data: the Hub holds no record body for this incident.</p>");
            }
        }
        return;
    };
    members(html, ctx, record);
}

fn members(html: &mut Html, ctx: &Ctx, record: &IncidentRecord) {
    if record.incident.members.is_empty() {
        html.raw("<p class=\"empty\">The record lists no finding.</p>");
        return;
    }
    html.raw(
        "<table><caption>Source is the observer that raised the finding; model means a trained model did.</caption>\
         <thead><tr><th scope=\"col\">Source</th><th scope=\"col\">Finding</th><th scope=\"col\">Severity</th>\
         <th scope=\"col\">Summary</th><th scope=\"col\">Labels</th><th scope=\"col\">Since</th>\
         <th scope=\"col\">Cleared</th><th scope=\"col\">Times raised</th></tr></thead><tbody>",
    );
    let (shown, omitted) = clip(&record.incident.members, MAX_ROWS);
    for member in shown {
        let source = member.finding.split('/').next().unwrap_or_default();
        html.raw("<tr><td>");
        if source.is_empty() {
            html.raw("no data");
        } else {
            html.field(source, LABEL_CHARS);
        }
        html.raw("</td><td><code>").field(&member.finding, TEXT_CHARS).raw("</code></td><td>");
        html.field(&member.severity, LABEL_CHARS).raw("</td><td>");
        html.field(&member.summary, TEXT_CHARS).raw("</td><td>");
        labels(html, member);
        html.raw("</td><td>").time(member.since.unwrap_or(0), ctx.now_ms).raw("</td><td>");
        match member.cleared_at {
            Some(ms) => html.time(ms, ctx.now_ms),
            None => html.raw("still raised"),
        };
        html.raw("</td><td>");
        match member.occurrences {
            Some(count) => html.number(count),
            None => html.raw("no data"),
        };
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, omitted, shown.len(), "findings");
}

fn hypotheses(html: &mut Html, document: &CaseDocument) {
    html.raw("<h3>Hypotheses</h3>");
    if document.hypotheses.is_empty() {
        html.raw("<p class=\"empty\">none recorded</p>");
        return;
    }
    html.raw(
        "<table><caption>Belief is the share the investigation gave the mechanism when it stopped.</caption>\
         <thead><tr><th scope=\"col\">Mechanism</th><th scope=\"col\">Belief</th>\
         <th scope=\"col\">Supporting facts</th><th scope=\"col\">Contradicting facts</th></tr></thead><tbody>",
    );
    let (shown, omitted) = clip(&document.hypotheses, MAX_ROWS);
    for hypothesis in shown {
        html.raw("<tr><td>").field(&hypothesis.mechanism, LABEL_CHARS).raw("</td><td>");
        html.text(&percent(hypothesis.belief)).raw("</td><td>");
        joined(html, &hypothesis.supporting);
        html.raw("</td><td>");
        joined(html, &hypothesis.contradicting);
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, omitted, shown.len(), "hypotheses");
    html.raw("<h3>Ruled-out causes</h3>");
    let ruled: Vec<_> = shown.iter().filter(|item| !item.falsifying.is_empty()).collect();
    if ruled.is_empty() {
        html.raw("<p class=\"empty\">No hypothesis was ruled out by a fact.</p>");
        return;
    }
    html.raw("<ul>");
    for hypothesis in ruled {
        html.raw("<li>").field(&hypothesis.mechanism, LABEL_CHARS).raw(" is ruled out by: ");
        joined(html, &hypothesis.falsifying);
        html.raw("</li>");
    }
    html.raw("</ul>");
}

fn evidence(html: &mut Html, document: &CaseDocument) {
    html.raw("<h3>Evidence</h3>");
    if document.evidence.is_empty() {
        html.raw("<p class=\"empty\">none recorded</p>");
        return;
    }
    html.raw(
        "<table><thead><tr><th scope=\"col\">Probe</th><th scope=\"col\">Fact</th>\
         <th scope=\"col\">Holds</th></tr></thead><tbody>",
    );
    let (shown, omitted) = clip(&document.evidence, MAX_ROWS);
    for item in shown {
        html.raw("<tr><td>").field(&item.probe, LABEL_CHARS).raw("</td><td>");
        html.field(&item.fact, TEXT_CHARS).raw("</td><td>");
        html.raw(if item.holds { "yes" } else { "no" }).raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, omitted, shown.len(), "evidence rows");
}

fn probes(html: &mut Html, document: &CaseDocument) {
    html.raw("<h3>Probes</h3>");
    if document.probes.is_empty() {
        html.raw("<p class=\"empty\">none recorded</p>");
        return;
    }
    html.raw(
        "<table><thead><tr><th scope=\"col\">Probe</th><th scope=\"col\">State</th><th scope=\"col\">Cost class</th>\
         <th scope=\"col\">Time (microseconds)</th><th scope=\"col\">Output (bytes)</th>\
         <th scope=\"col\">Sources</th></tr></thead><tbody>",
    );
    let (shown, omitted) = clip(&document.probes, MAX_ROWS);
    for probe in shown {
        html.raw("<tr><td>").field(&probe.probe, LABEL_CHARS).raw("</td><td>");
        html.field(&probe.state, LABEL_CHARS).raw("</td><td>");
        html.field(&probe.cost, LABEL_CHARS).raw("</td><td>");
        html.number(probe.elapsed_micros)
            .raw("</td><td>")
            .number(probe.output_bytes)
            .raw("</td><td>");
        joined(html, &probe.sources);
        html.raw("</td></tr>");
    }
    html.raw("</tbody></table>");
    omitted_note(html, omitted, shown.len(), "probes");
}

fn document_sections(html: &mut Html, ctx: &Ctx, document: &CaseDocument) {
    html.raw("<dl>");
    row(html, "Schema", |html| {
        html.number(document.schema);
    });
    row(html, "Trigger", |html| {
        html.field(&document.trigger, LABEL_CHARS);
    });
    row(html, "Policy", |html| {
        html.field(&document.policy, LABEL_CHARS);
    });
    row(html, "Table version", |html| {
        html.number(document.table_version);
    });
    row(html, "Investigation opened", |html| {
        html.time(document.opened_at.unwrap_or(0), ctx.now_ms);
    });
    row(html, "Stopped because", |html| match &document.stop {
        Some(reason) => {
            html.field(reason, LABEL_CHARS);
        }
        None => {
            html.raw("no data");
        }
    });
    row(html, "Leading hypothesis", |html| {
        if document.leading.is_empty() {
            html.raw("no data");
        } else {
            html.field(&document.leading, LABEL_CHARS).raw(", belief ");
            html.text(&percent(document.leading_belief));
        }
    });
    row(html, "Cost", |html| {
        html.number(document.cpu_micros).raw(" microseconds of CPU, ").number(document.wall_micros);
        html.raw(" microseconds of wall time");
    });
    html.raw("</dl>");
    hypotheses(html, document);
    evidence(html, document);
    probes(html, document);
    html.raw("<h3>Limitations</h3>");
    if document.limitations.is_empty() {
        html.raw("<p class=\"empty\">none recorded</p>");
    } else {
        html.raw("<ul>");
        let (shown, omitted) = clip(&document.limitations, MAX_ROWS);
        for item in shown {
            html.raw("<li>").field(item, TEXT_CHARS).raw("</li>");
        }
        html.raw("</ul>");
        omitted_note(html, omitted, shown.len(), "limitations");
    }
    if !document.omitted.is_empty() {
        html.raw("<p>The Hub left out of this case file: ");
        joined(html, &document.omitted);
        html.raw(".</p>");
    }
    html.raw("<h3>Model versions</h3><p>Case file schema ").number(document.schema);
    html.raw(
        " records the policy and the table version above. It does not record the version of a model. \
         Model findings appear in the findings of the incident, by their ids.</p>",
    );
}

fn case_section(
    html: &mut Html,
    ctx: &Ctx,
    case: Option<&CaseFile>,
    document: Option<&CaseDocument>,
) {
    html.raw("<h2>Case file</h2>");
    let Some(case) = case else {
        html.raw(
            "<p class=\"empty\">no data: no case file arrived for this incident. The agent sends one only when it investigated the incident.</p>",
        );
        return;
    };
    if let Some(document) = document {
        document_sections(html, ctx, document);
    } else {
        html.raw("<p>The case file could not be read as schema 1 (content type <code>");
        html.field(&case.content_type, LABEL_CHARS)
            .raw("</code>). This is what the Hub holds:</p>");
        tree::render(html, &case.content);
    }
    if document.is_some() {
        html.raw("<details><summary>The case file as the Hub stores it</summary>");
        tree::render(html, &case.content);
        html.raw("</details>");
    }
}

pub(crate) fn render(ctx: &Ctx, incident: &Incident, case: Option<&CaseFile>) -> Rendered {
    let document = case.and_then(CaseFile::document);
    let mut html = Html::new();
    html.raw("<h1>Incident <code>").field(&incident.id, ID_CHARS).raw("</code></h1>");
    summary(&mut html, ctx, incident);
    timeline(&mut html, ctx, incident, document.as_ref());
    findings(&mut html, ctx, incident);
    case_section(&mut html, ctx, case, document.as_ref());
    html.raw("<p>");
    html.link(&fixed_path("/incidents"), "All incidents", 40).raw("</p>");
    Rendered::ok(format!("Incident {}", incident.id), html)
}
