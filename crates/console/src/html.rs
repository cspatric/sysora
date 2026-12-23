use std::fmt::Display;
use std::fmt::Write as _;

use crate::text::{age, clean, encode_component, escape_into, utc};

#[derive(Debug)]
pub(crate) struct Local(String);

impl Local {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

fn query(pairs: &[(&str, Option<&str>)]) -> String {
    let mut out = String::new();
    for (key, value) in pairs {
        if let Some(value) = value {
            out.push(if out.is_empty() { '?' } else { '&' });
            out.push_str(key);
            out.push('=');
            out.push_str(&encode_component(value));
        }
    }
    out
}

pub(crate) fn fleet_path(after: Option<&str>) -> Local {
    Local(format!("/{}", query(&[("after", after)])))
}

pub(crate) fn host_path(id: &str) -> Local {
    Local(format!("/hosts/{}", encode_component(id)))
}

pub(crate) fn incidents_path(host: Option<&str>, open_only: bool, before: Option<&str>) -> Local {
    let state = if open_only { Some("open") } else { None };
    Local(format!("/incidents{}", query(&[("host", host), ("state", state), ("before", before)])))
}

pub(crate) fn incident_path(host: &str, id: &str) -> Local {
    Local(format!("/incidents/{}/{}", encode_component(host), encode_component(id)))
}

pub(crate) fn fixed_path(path: &'static str) -> Local {
    Local(path.to_owned())
}

#[derive(Debug, Default)]
pub(crate) struct Html {
    out: String,
}

impl Html {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn raw(&mut self, markup: &'static str) -> &mut Self {
        self.out.push_str(markup);
        self
    }

    pub(crate) fn text(&mut self, value: &str) -> &mut Self {
        escape_into(&mut self.out, value);
        self
    }

    pub(crate) fn field(&mut self, value: &str, max_chars: usize) -> &mut Self {
        let cleaned = clean(value, max_chars);
        escape_into(&mut self.out, &cleaned);
        self
    }

    pub(crate) fn number(&mut self, value: impl Display) -> &mut Self {
        let _ = write!(self.out, "{value}");
        self
    }

    pub(crate) fn link(&mut self, to: &Local, label: &str, max_chars: usize) -> &mut Self {
        self.out.push_str("<a href=\"");
        escape_into(&mut self.out, to.as_str());
        self.out.push_str("\">");
        self.field(label, max_chars);
        self.out.push_str("</a>");
        self
    }

    pub(crate) fn time(&mut self, ms: u64, now_ms: u64) -> &mut Self {
        if ms == 0 {
            return self.raw("no data");
        }
        let shown = utc(ms);
        let Some(stamp) = shown.strip_suffix(" UTC") else {
            return self.raw("invalid time");
        };
        self.out.push_str("<time datetime=\"");
        escape_into(&mut self.out, &stamp.replace(' ', "T"));
        self.out.push_str("Z\">");
        escape_into(&mut self.out, &age(now_ms, ms));
        self.out.push_str(" (");
        escape_into(&mut self.out, &shown);
        self.out.push_str(")</time>");
        self
    }

    pub(crate) fn len(&self) -> usize {
        self.out.len()
    }

    pub(crate) fn append(&mut self, other: &Self) -> &mut Self {
        self.out.push_str(&other.out);
        self
    }

    pub(crate) fn finish(self) -> String {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::{Html, fleet_path, host_path, incident_path, incidents_path};

    #[test]
    fn dynamic_text_is_escaped_and_links_are_only_local_paths() {
        let mut html = Html::new();
        html.raw("<p>").field("<b>\"x\"</b>\u{202e}", 40).raw("</p>");
        html.link(&host_path("a\"><script>"), "<x>", 20);
        let out = html.finish();
        assert_eq!(
            out,
            "<p>&lt;b&gt;&quot;x&quot;&lt;/b&gt;[U+202E]</p><a href=\"/hosts/a%22%3E%3Cscript%3E\">&lt;x&gt;</a>"
        );
    }

    #[test]
    fn every_path_encodes_its_parts() {
        assert_eq!(fleet_path(None).as_str(), "/");
        assert_eq!(fleet_path(Some("h 1")).as_str(), "/?after=h%201");
        assert_eq!(host_path("h/1").as_str(), "/hosts/h%2F1");
        assert_eq!(incident_path("h?", "i#").as_str(), "/incidents/h%3F/i%23");
        assert_eq!(incidents_path(None, false, None).as_str(), "/incidents");
        assert_eq!(
            incidents_path(Some("h"), true, Some("1.61.62")).as_str(),
            "/incidents?host=h&state=open&before=1.61.62"
        );
    }

    #[test]
    fn a_time_without_data_says_so_and_a_real_one_is_machine_readable() {
        let mut html = Html::new();
        html.time(0, 10);
        assert_eq!(html.finish(), "no data");
        let mut html = Html::new();
        html.time(1_766_412_187_000, 1_766_412_197_000);
        assert_eq!(
            html.finish(),
            "<time datetime=\"2025-12-22T14:03:07Z\">10 s ago (2025-12-22 14:03:07 UTC)</time>"
        );
    }
}
