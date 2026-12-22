use std::borrow::Cow;

use crate::detect::pem;
use crate::engine::Redacted;
use crate::spans::ceil_boundary;
use crate::{Kind, Redactor, Report};

#[derive(Debug)]
pub struct LineRedactor<'r> {
    redactor: &'r Redactor,
    open_key: Option<usize>,
}

impl<'r> LineRedactor<'r> {
    pub fn new(redactor: &'r Redactor) -> Self {
        Self { redactor, open_key: None }
    }

    pub fn in_private_key(&self) -> bool {
        self.open_key.is_some()
    }

    pub fn redact_line<'a>(&mut self, line: &'a str) -> Redacted<'a> {
        let Some(remaining) = self.open_key else {
            let pass = self.redactor.pass(line);
            self.open_key = pass.open_key;
            return Redacted { text: pass.text, report: pass.report };
        };
        if let Some(close) = pem::end_marker_close(line.as_bytes()) {
            let cut = ceil_boundary(line, close);
            let rest = line.get(cut..).unwrap_or_default();
            let pass = self.redactor.pass(rest);
            self.open_key = pass.open_key;
            let mut text = String::from(Kind::PrivateKey.mask());
            text.push_str(&pass.text);
            Redacted { text: Cow::Owned(text), report: pass.report }
        } else {
            let left = remaining.saturating_sub(line.len());
            self.open_key = (left > 0).then_some(left);
            Redacted { text: Cow::Borrowed(Kind::PrivateKey.mask()), report: Report::default() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LineRedactor;
    use crate::{Kind, Redactor};

    #[test]
    fn a_key_block_spread_over_lines_is_masked_line_by_line() {
        let redactor = Redactor::default();
        let mut lines = LineRedactor::new(&redactor);
        let input = [
            "starting up",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmU",
            "QyNTUxOQAAACD",
            "-----END OPENSSH PRIVATE KEY-----",
            "done",
        ];
        let output: Vec<String> =
            input.iter().map(|line| lines.redact_line(line).text.into_owned()).collect();
        assert_eq!(output[0], "starting up");
        assert_eq!(output[1], "[REDACTED:private_key]");
        assert_eq!(output[2], "[REDACTED:private_key]");
        assert_eq!(output[3], "[REDACTED:private_key]");
        assert_eq!(output[4], "[REDACTED:private_key]");
        assert_eq!(output[5], "done");
        assert!(!lines.in_private_key());
    }

    #[test]
    fn the_block_is_counted_once() {
        let redactor = Redactor::default();
        let mut lines = LineRedactor::new(&redactor);
        let mut total = 0;
        for line in ["-----BEGIN PRIVATE KEY-----", "AAAA", "BBBB", "-----END PRIVATE KEY-----"] {
            total += lines.redact_line(line).report.count(Kind::PrivateKey);
        }
        assert_eq!(total, 1);
    }

    #[test]
    fn text_after_the_end_marker_is_still_scanned() {
        let redactor = Redactor::default();
        let mut lines = LineRedactor::new(&redactor);
        lines.redact_line("-----BEGIN PRIVATE KEY-----");
        let last = lines.redact_line("-----END PRIVATE KEY----- password=hunter2");
        assert_eq!(last.text, "[REDACTED:private_key] password=[REDACTED:secret_field]");
    }

    #[test]
    fn a_block_that_never_ends_stops_being_masked_at_the_limit() {
        let redactor = Redactor::default();
        let mut lines = LineRedactor::new(&redactor);
        lines.redact_line("-----BEGIN PRIVATE KEY-----");
        let filler = "A".repeat(1000);
        let mut masked = 0;
        for _ in 0..40 {
            if lines.redact_line(&filler).text == Kind::PrivateKey.mask() {
                masked += 1;
            }
        }
        assert!((15..=17).contains(&masked), "{masked}");
        assert!(!lines.in_private_key());
        assert_eq!(lines.redact_line("ordinary line").text, "ordinary line");
    }

    #[test]
    fn a_complete_block_on_one_line_leaves_no_state() {
        let redactor = Redactor::default();
        let mut lines = LineRedactor::new(&redactor);
        let redacted =
            lines.redact_line("k=-----BEGIN PRIVATE KEY-----\\nAAAA\\n-----END PRIVATE KEY-----");
        assert!(redacted.text.contains("[REDACTED:private_key]"));
        assert!(!lines.in_private_key());
    }
}
