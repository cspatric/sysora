mod fleet;
mod host;
mod incident;
mod incidents;
mod tree;
mod unsupported;

use std::time::{Duration, Instant};

use sysora_sdk::SdkError;

use crate::html::{Html, fixed_path};
use crate::route::Route;
use crate::settings::Limits;
use crate::style::CSS;
use crate::text::TEXT_CHARS;
use crate::upstream::{Failure, Fetch, Upstream};

const TITLE_CHARS: usize = 160;
pub(crate) const MAX_ROWS: usize = 200;

pub(crate) fn clip<T>(items: &[T], max: usize) -> (&[T], usize) {
    let shown = items.len().min(max);
    (&items[..shown], items.len() - shown)
}

pub(crate) fn omitted_note(html: &mut Html, omitted: usize, shown: usize, what: &'static str) {
    if omitted > 0 {
        html.raw("<p class=\"note\">The Hub sent ").number(omitted).raw(" more ").raw(what);
        html.raw(" than this page holds, so only the first ").number(shown).raw(" are shown.</p>");
    }
}

#[derive(Debug)]
pub(crate) struct Rendered {
    pub(crate) status: u16,
    pub(crate) title: String,
    pub(crate) body: Html,
}

#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) status: u16,
    pub(crate) html: String,
    pub(crate) hub: Duration,
    pub(crate) render: Duration,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx {
    pub(crate) now_ms: u64,
    pub(crate) hosts_per_page: u32,
    pub(crate) incidents_per_page: u32,
}

impl Rendered {
    pub(crate) fn ok(title: impl Into<String>, body: Html) -> Self {
        Self { status: 200, title: title.into(), body }
    }

    pub(crate) fn message(status: u16, heading: &str, message: &'static str) -> Self {
        let mut body = Html::new();
        body.raw("<h1>").field(heading, TITLE_CHARS).raw("</h1><p>").raw(message).raw("</p>");
        Self { status, title: heading.to_owned(), body }
    }

    pub(crate) fn not_found(what: &'static str) -> Self {
        let mut body = Html::new();
        body.raw("<h1>Not found</h1><p>The Hub holds no ")
            .raw(what)
            .raw(" with that id for this tenant. ")
            .raw("A host or an incident of another tenant is never shown here.</p><p>");
        body.link(&fixed_path("/"), "Back to the fleet", 40).raw("</p>");
        Self { status: 404, title: "Not found".to_owned(), body }
    }
}

pub(crate) fn document(tenant: Option<&str>, now_ms: u64, rendered: &Rendered) -> String {
    let mut html = Html::new();
    html.raw(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"referrer\" content=\"no-referrer\"><title>",
    );
    html.field(&rendered.title, TITLE_CHARS).raw(" - Sysora Console</title><style>");
    html.raw(CSS);
    html.raw(
        "</style></head><body><a class=\"skip\" href=\"#main\">Skip to the content</a>\
         <header><nav aria-label=\"Console\">",
    );
    html.link(&fixed_path("/"), "Fleet", 20);
    html.link(&fixed_path("/incidents"), "Incidents", 20);
    html.link(&fixed_path("/unsupported"), "Unsupported", 20);
    html.raw("</nav><p class=\"note\">");
    match tenant {
        Some(tenant) => html.raw("Tenant <code>").field(tenant, 64).raw("</code>. "),
        None => html.raw("Tenant not known yet. "),
    };
    html.raw(
        "Read-only: this Console changes nothing on any host or on the Hub.</p></header>\
         <main id=\"main\">",
    );
    html.append(&rendered.body);
    html.raw("</main><footer><p class=\"note\">Rendered ");
    html.time(now_ms, now_ms);
    html.raw(". Reload the page to see newer data; nothing here updates by itself.</p></footer></body></html>");
    html.finish()
}

pub(crate) fn error_page(status: u16, now_ms: u64) -> String {
    let (heading, message) = match status {
        400 => (
            "Bad request",
            "The request could not be understood. This Console answers only plain GET requests that carry no body.",
        ),
        404 => ("Not found", "This Console has no page at that address."),
        405 => ("Method not allowed", "This Console only answers GET. It cannot change anything."),
        408 => ("Request timeout", "The request did not arrive in time."),
        414 => {
            ("Address too long", "The address of the request is longer than this Console accepts.")
        }
        421 => (
            "Misdirected request",
            "The request names a host that is not this Console. It answers only under its own loopback address.",
        ),
        431 => {
            ("Request too large", "The head of the request is larger than this Console accepts.")
        }
        505 => ("Version not supported", "This Console speaks HTTP/1.1 and HTTP/1.0."),
        _ => ("Error", "The Console could not answer this request."),
    };
    document(None, now_ms, &Rendered::message(status, heading, message))
}

fn failure_page(failure: Failure) -> Rendered {
    let (status, heading, message, detail) = match failure {
        Failure::Busy => (
            503,
            "The Console is busy",
            "Too many requests are waiting for the Hub. Reload in a few seconds.",
            None,
        ),
        Failure::Hub(SdkError::Forbidden { message }) => (
            403,
            "The Hub refused this credential",
            "The credential this Console reads with does not cover the tenant it asked for.",
            Some(message),
        ),
        Failure::Hub(
            error @ (SdkError::Connect(_)
            | SdkError::Timeout(_)
            | SdkError::Io(_)
            | SdkError::Transport(_)),
        ) => (
            502,
            "The Hub cannot be reached",
            "The Console could not get an answer from the Hub in time. Nothing is shown rather than old data.",
            Some(error.to_string()),
        ),
        Failure::Hub(error) => (
            502,
            "The Hub sent a reply the Console cannot use",
            "The reply was refused by the bounds of the client. Nothing is shown rather than a guess.",
            Some(error.to_string()),
        ),
    };
    let mut rendered = Rendered::message(status, heading, message);
    if let Some(detail) = detail {
        rendered
            .body
            .raw("<p class=\"note\">Detail: <code>")
            .field(&detail, TEXT_CHARS)
            .raw("</code></p>");
    }
    rendered
}

pub(crate) fn respond(route: &Route, upstream: &Upstream, limits: &Limits, now_ms: u64) -> Output {
    let ctx = Ctx {
        now_ms,
        hosts_per_page: limits.hosts_per_page,
        incidents_per_page: limits.incidents_per_page,
    };
    let started = Instant::now();
    let mut fetch = Fetch::new(upstream);
    let result = match route {
        Route::Fleet { after } => fleet::page(&mut fetch, &ctx, after.as_deref()),
        Route::Host { id } => host::page(&mut fetch, &ctx, id),
        Route::Incidents { host, open_only, before } => {
            incidents::page(&mut fetch, &ctx, host.as_deref(), *open_only, before.as_deref())
        }
        Route::Incident { host, id } => incident::page(&mut fetch, &ctx, host, id),
        Route::Unsupported => Ok(unsupported::page()),
        Route::Health => Ok(Rendered::message(200, "Healthy", "The Console is running.")),
    };
    let rendered = match result {
        Ok(rendered) => rendered,
        Err(failure) => {
            if let Failure::Hub(error) = &failure {
                tracing::warn!(%error, "the Hub failed a request of the Console");
            }
            failure_page(failure)
        }
    };
    let status = rendered.status;
    let html = document(fetch.tenant(), now_ms, &rendered);
    let hub = fetch.spent();
    Output { status, html, hub, render: started.elapsed().saturating_sub(hub) }
}
