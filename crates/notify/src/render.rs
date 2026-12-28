use serde_json::{Value, json};
use sysora_redact::Redactor;
use sysora_secret::Secret;
use zeroize::Zeroizing;

use crate::event::{Event, Level, Transition};
use crate::settings::ChannelKind;
use crate::time::rfc3339;

pub const SCHEMA: &str = "sysora.notification/1";
pub const SUMMARY_CHARS: usize = 300;
pub const NAME_CHARS: usize = 96;
const DEDUP_CHARS: usize = 255;
const PAGERDUTY_SUMMARY_CHARS: usize = 1024;
const MASK: &[u8] = b"\"<redacted>\"";

#[derive(Clone, Debug)]
pub(crate) struct View {
    pub tenant: String,
    pub host_id: String,
    pub host_name: String,
    pub incident_id: String,
    pub domain: String,
    pub level: Level,
    pub summary: String,
    pub opened_ms: u64,
    pub updated_ms: u64,
    pub resolved_ms: Option<u64>,
}

impl View {
    pub(crate) fn new(event: &Event, redactor: &Redactor) -> Self {
        let text = |key: &str, value: &str, limit: usize| {
            limited(&redactor.redact_field(key, value).text, limit)
        };
        Self {
            tenant: identifier(&event.tenant),
            host_id: identifier(&event.host_id),
            host_name: text("host", &event.host_name, NAME_CHARS),
            incident_id: identifier(&event.incident_id),
            domain: identifier(&event.domain),
            level: event.level,
            summary: text("summary", &event.summary, SUMMARY_CHARS),
            opened_ms: event.opened_ms,
            updated_ms: event.updated_ms,
            resolved_ms: event.resolved_ms,
        }
    }
}

fn identifier(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .take(NAME_CHARS)
        .map(|c| if c.is_ascii_alphanumeric() || "._:@/+=-".contains(c) { c } else { '_' })
        .collect();
    if cleaned.is_empty() { "unknown".to_owned() } else { cleaned }
}

pub(crate) fn limited(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for c in text.chars() {
        let c = match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if count == limit {
            out.pop();
            out.push('\u{2026}');
            return out;
        }
        out.push(c);
        count += 1;
    }
    out
}

fn headline(transition: Transition, level: Level) -> String {
    match transition {
        Transition::Opened => "Incident opened".to_owned(),
        Transition::Escalated => format!("Incident escalated to {}", level.as_str()),
        Transition::Resolved => "Incident resolved".to_owned(),
        Transition::Test => "Test notification".to_owned(),
        Transition::TestResolved => "Test notification resolved".to_owned(),
    }
}

fn title(view: &View, transition: Transition) -> String {
    format!(
        "[{}] {} on {}",
        view.level.as_str().to_ascii_uppercase(),
        headline(transition, view.level),
        view.host_name
    )
}

fn delivery_id(view: &View, transition: Transition) -> String {
    format!(
        "{}/{}/{}/{}/{}",
        view.tenant,
        view.host_id,
        view.incident_id,
        transition.name(),
        view.updated_ms
    )
}

fn dedup_key(view: &View) -> String {
    let key = format!("sysora/{}/{}/{}", view.tenant, view.host_id, view.incident_id);
    key.chars().take(DEDUP_CHARS).collect()
}

fn escape_chat(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_{}[]()#+!|<>~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn webhook(view: &View, transition: Transition, sent_ms: u64) -> Value {
    json!({
        "schema": SCHEMA,
        "id": delivery_id(view, transition),
        "event": transition.name(),
        "sent_at_ms": sent_ms,
        "tenant": view.tenant,
        "host": { "id": view.host_id, "name": view.host_name },
        "incident": {
            "id": view.incident_id,
            "domain": view.domain,
            "severity": view.level.as_str(),
            "opened_at_ms": view.opened_ms,
            "updated_at_ms": view.updated_ms,
            "resolved_at_ms": view.resolved_ms,
        },
        "summary": view.summary,
    })
}

fn slack(view: &View, transition: Transition) -> Value {
    let text = format!(
        "*{}*\n{}\nhost `{}`, tenant `{}`, domain `{}`, incident `{}`",
        escape_chat(&title(view, transition)),
        escape_chat(&view.summary),
        escape_chat(&view.host_name),
        escape_chat(&view.tenant),
        escape_chat(&view.domain),
        escape_chat(&view.incident_id),
    );
    json!({ "text": text })
}

fn colour(view: &View, transition: Transition) -> &'static str {
    match (transition, view.level) {
        (Transition::Resolved | Transition::TestResolved, _) => "2E7D32",
        (Transition::Opened | Transition::Escalated, Level::Critical) => "D13438",
        (Transition::Opened | Transition::Escalated, Level::Warning) => "F7A400",
        _ => "0078D7",
    }
}

fn teams(view: &View, transition: Transition) -> Value {
    let heading = title(view, transition);
    json!({
        "@type": "MessageCard",
        "@context": "https://schema.org/extensions",
        "summary": heading,
        "themeColor": colour(view, transition),
        "title": heading,
        "text": escape_markdown(&view.summary),
        "sections": [{
            "facts": [
                { "name": "Host", "value": escape_markdown(&view.host_name) },
                { "name": "Tenant", "value": escape_markdown(&view.tenant) },
                { "name": "Domain", "value": escape_markdown(&view.domain) },
                { "name": "Severity", "value": view.level.as_str() },
                { "name": "Incident", "value": escape_markdown(&view.incident_id) },
            ],
        }],
    })
}

fn pagerduty(view: &View, transition: Transition) -> Value {
    if transition.resolves() {
        return json!({ "event_action": "resolve", "dedup_key": dedup_key(view) });
    }
    let summary = limited(
        &format!("[{}] {}: {}", view.level.as_str(), view.host_name, view.summary),
        PAGERDUTY_SUMMARY_CHARS,
    );
    json!({
        "event_action": "trigger",
        "dedup_key": dedup_key(view),
        "payload": {
            "summary": summary,
            "source": view.host_name,
            "severity": view.level.as_str(),
            "timestamp": rfc3339(view.updated_ms),
            "component": view.domain,
            "group": view.tenant,
            "class": "incident",
            "custom_details": {
                "event": transition.name(),
                "incident_id": view.incident_id,
                "host_id": view.host_id,
                "tenant": view.tenant,
                "domain": view.domain,
                "opened_at_ms": view.opened_ms,
                "updated_at_ms": view.updated_ms,
            },
        },
    })
}

pub(crate) fn render(
    kind: ChannelKind,
    view: &View,
    transition: Transition,
    sent_ms: u64,
) -> Vec<u8> {
    let value = match kind {
        ChannelKind::Webhook => webhook(view, transition, sent_ms),
        ChannelKind::Slack => slack(view, transition),
        ChannelKind::Teams => teams(view, transition),
        ChannelKind::Pagerduty => pagerduty(view, transition),
    };
    serde_json::to_vec(&value).unwrap_or_default()
}

pub(crate) fn with_routing_key(body: &[u8], key: Option<&Secret>) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(body.len() + 64));
    out.extend_from_slice(b"{\"routing_key\":");
    match key.and_then(Secret::expose_text) {
        Some(text) => {
            let quoted = Zeroizing::new(serde_json::to_vec(text).unwrap_or_default());
            out.extend_from_slice(&quoted);
        }
        None => out.extend_from_slice(MASK),
    }
    out.push(b',');
    out.extend_from_slice(body.get(1..).unwrap_or_default());
    out
}

pub(crate) fn preview(kind: ChannelKind, body: &[u8]) -> String {
    if kind == ChannelKind::Pagerduty {
        String::from_utf8_lossy(&with_routing_key(body, None)).into_owned()
    } else {
        String::from_utf8_lossy(body).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use sysora_redact::Redactor;
    use sysora_secret::Secret;

    use super::{View, preview, render, with_routing_key};
    use crate::event::{Event, Level, Transition};
    use crate::settings::ChannelKind;

    fn event() -> Event {
        Event {
            tenant: "acme".to_owned(),
            host_id: "h_0a1b2c".to_owned(),
            host_name: "web-1".to_owned(),
            incident_id: "inc-7".to_owned(),
            domain: "memory".to_owned(),
            level: Level::Critical,
            resolved: false,
            opened_ms: 1_700_000_000_000,
            updated_ms: 1_700_000_060_000,
            resolved_ms: None,
            summary: "memory pressure on web-1".to_owned(),
        }
    }

    fn json(kind: ChannelKind, event: &Event, transition: Transition) -> Value {
        let view = View::new(event, &Redactor::default());
        serde_json::from_slice(&render(kind, &view, transition, 1_700_000_100_000)).unwrap()
    }

    #[test]
    fn the_webhook_body_has_a_stable_documented_shape() {
        let body = json(ChannelKind::Webhook, &event(), Transition::Opened);
        assert_eq!(body["schema"], "sysora.notification/1");
        assert_eq!(body["event"], "opened");
        assert_eq!(body["id"], "acme/h_0a1b2c/inc-7/opened/1700000060000");
        assert_eq!(body["sent_at_ms"], 1_700_000_100_000_u64);
        assert_eq!(body["tenant"], "acme");
        assert_eq!(body["host"]["id"], "h_0a1b2c");
        assert_eq!(body["host"]["name"], "web-1");
        assert_eq!(body["incident"]["id"], "inc-7");
        assert_eq!(body["incident"]["domain"], "memory");
        assert_eq!(body["incident"]["severity"], "critical");
        assert_eq!(body["incident"]["opened_at_ms"], 1_700_000_000_000_u64);
        assert_eq!(body["incident"]["resolved_at_ms"], Value::Null);
        assert_eq!(body["summary"], "memory pressure on web-1");
    }

    #[test]
    fn a_resolution_carries_its_time_and_the_delivery_id_changes() {
        let mut resolved = event();
        resolved.resolved = true;
        resolved.resolved_ms = Some(1_700_000_090_000);
        resolved.updated_ms = 1_700_000_090_000;
        let body = json(ChannelKind::Webhook, &resolved, Transition::Resolved);
        assert_eq!(body["event"], "resolved");
        assert_eq!(body["incident"]["resolved_at_ms"], 1_700_000_090_000_u64);
        assert_eq!(body["id"], "acme/h_0a1b2c/inc-7/resolved/1700000090000");
    }

    #[test]
    fn slack_gets_one_text_field_with_chat_markup_neutralised() {
        let mut hostile = event();
        hostile.summary = "see <https://evil.example|click> & <!channel>".to_owned();
        hostile.host_name = "<@U123>".to_owned();
        let body = json(ChannelKind::Slack, &hostile, Transition::Escalated);
        let text = body["text"].as_str().unwrap();
        assert!(text.starts_with("*[CRITICAL] Incident escalated to critical on &lt;@U123&gt;*"));
        assert!(
            text.contains("&lt;https://evil.example|click&gt; &amp; &lt;!channel&gt;"),
            "{text}"
        );
        assert!(!text.contains("<https") && !text.contains("<!channel>"), "{text}");
        assert_eq!(body.as_object().unwrap().len(), 1);
    }

    #[test]
    fn teams_gets_a_message_card_with_facts_and_escaped_markdown() {
        let mut hostile = event();
        hostile.summary = "click [here](https://evil.example) *now*".to_owned();
        let body = json(ChannelKind::Teams, &hostile, Transition::Opened);
        assert_eq!(body["@type"], "MessageCard");
        assert_eq!(body["@context"], "https://schema.org/extensions");
        assert_eq!(body["themeColor"], "D13438");
        assert_eq!(body["title"], body["summary"]);
        assert_eq!(body["text"], "click \\[here\\]\\(https://evil.example\\) \\*now\\*");
        let facts = body["sections"][0]["facts"].as_array().unwrap();
        let names: Vec<&str> = facts.iter().map(|fact| fact["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Host", "Tenant", "Domain", "Severity", "Incident"]);
        let resolved = json(ChannelKind::Teams, &event(), Transition::Resolved);
        assert_eq!(resolved["themeColor"], "2E7D32");
    }

    #[test]
    fn pagerduty_triggers_with_a_stable_dedup_key_and_resolves_by_that_key() {
        let trigger = json(ChannelKind::Pagerduty, &event(), Transition::Opened);
        assert_eq!(trigger["event_action"], "trigger");
        assert_eq!(trigger["dedup_key"], "sysora/acme/h_0a1b2c/inc-7");
        assert_eq!(trigger["payload"]["severity"], "critical");
        assert_eq!(trigger["payload"]["source"], "web-1");
        assert_eq!(trigger["payload"]["component"], "memory");
        assert_eq!(trigger["payload"]["group"], "acme");
        assert_eq!(trigger["payload"]["timestamp"], "2023-11-14T22:14:20.000Z");
        assert_eq!(trigger["payload"]["custom_details"]["incident_id"], "inc-7");
        assert!(trigger["payload"]["summary"].as_str().unwrap().contains("memory pressure"));
        assert!(trigger.get("routing_key").is_none());
        let resolve = json(ChannelKind::Pagerduty, &event(), Transition::Resolved);
        assert_eq!(resolve["event_action"], "resolve");
        assert_eq!(resolve["dedup_key"], trigger["dedup_key"]);
        assert!(resolve.get("payload").is_none());
    }

    #[test]
    fn the_routing_key_is_spliced_in_only_when_sending_and_masked_in_previews() {
        let view = View::new(&event(), &Redactor::default());
        let body = render(ChannelKind::Pagerduty, &view, Transition::Opened, 0);
        let key = Secret::from_text("R0UT1NGKEY0123456789abcdef0123456");
        let sent: Value = serde_json::from_slice(&with_routing_key(&body, Some(&key))).unwrap();
        assert_eq!(sent["routing_key"], "R0UT1NGKEY0123456789abcdef0123456");
        assert_eq!(sent["event_action"], "trigger");
        let shown = preview(ChannelKind::Pagerduty, &body);
        assert!(shown.contains("\"routing_key\":\"<redacted>\""), "{shown}");
        assert!(!shown.contains("R0UT1NGKEY"));
        let parsed: Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(parsed["dedup_key"], "sysora/acme/h_0a1b2c/inc-7");
        let plain = render(ChannelKind::Slack, &view, Transition::Opened, 0);
        assert_eq!(preview(ChannelKind::Slack, &plain).as_bytes(), plain.as_slice());
    }

    #[test]
    fn free_text_is_redacted_and_bounded_but_identifiers_stay_exact() {
        let mut leaky = event();
        leaky.summary = "deploy password=hunter2 key AKIAIOSFODNN7EXAMPLE\nnext line".to_owned();
        leaky.host_name = "db-1 token=ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5".to_owned();
        leaky.incident_id = "inc_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6".to_owned();
        for kind in
            [ChannelKind::Webhook, ChannelKind::Slack, ChannelKind::Teams, ChannelKind::Pagerduty]
        {
            let view = View::new(&leaky, &Redactor::default());
            let text = String::from_utf8(render(kind, &view, Transition::Opened, 0)).unwrap();
            for secret in
                ["hunter2", "AKIAIOSFODNN7EXAMPLE", "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"]
            {
                assert!(!text.contains(secret), "{kind:?} leaked {secret}: {text}");
            }
        }
        let webhook = json(ChannelKind::Webhook, &leaky, Transition::Opened);
        let summary = webhook["summary"].as_str().unwrap();
        assert!(summary.contains("next line") && !summary.contains('\n'), "{summary}");
        assert_eq!(webhook["incident"]["id"], "inc_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6");
        let mut long = event();
        long.summary = "x".repeat(5_000);
        let body = json(ChannelKind::Webhook, &long, Transition::Opened);
        assert_eq!(body["summary"].as_str().unwrap().chars().count(), 300);
        assert!(body["summary"].as_str().unwrap().ends_with('\u{2026}'));
    }

    #[test]
    fn identifiers_are_reduced_to_a_safe_alphabet_and_a_bounded_length() {
        let mut odd = event();
        odd.tenant = "ac me\"\\".to_owned();
        odd.incident_id = format!("a{}", "b".repeat(500));
        odd.host_id = String::new();
        odd.domain = "\u{202e}cpu".to_owned();
        let body = json(ChannelKind::Webhook, &odd, Transition::Opened);
        assert_eq!(body["tenant"], "ac_me__");
        assert_eq!(body["incident"]["id"].as_str().unwrap().len(), 96);
        assert_eq!(body["host"]["id"], "unknown");
        assert_eq!(body["incident"]["domain"], "_cpu");
        let key = json(ChannelKind::Pagerduty, &odd, Transition::Opened);
        assert!(key["dedup_key"].as_str().unwrap().chars().count() <= 255);
    }
}
