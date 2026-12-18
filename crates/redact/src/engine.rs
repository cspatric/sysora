use std::borrow::Cow;
use std::fmt::{self, Write as _};

use crate::detect::{self, Plan, entropy::Entropy, keyed};
use crate::settings::{PrivacyProblem, PrivacySettings};
use crate::spans::{assemble, floor_boundary};
use crate::{Kind, Report};

pub const MAX_INPUT_BYTES: usize = 1 << 20;

pub const GROWTH_FACTOR: usize = 8;

pub const GROWTH_SLACK: usize = 64;

const TAIL_SEARCH: usize = 4096;

const MAX_PASSES: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Redacted<'a> {
    pub text: Cow<'a, str>,
    pub report: Report,
}

pub(crate) struct Pass<'a> {
    pub(crate) text: Cow<'a, str>,
    pub(crate) report: Report,
    pub(crate) open_key: Option<usize>,
}

pub trait Redact: Send + Sync + fmt::Debug {
    fn redact<'a>(&self, text: &'a str, report: &mut Report) -> Cow<'a, str>;

    fn redact_field<'a>(&self, key: &str, value: &'a str, report: &mut Report) -> Cow<'a, str>;
}

#[derive(Clone, Debug)]
pub struct Redactor {
    plan: Plan,
    max_input: usize,
}

impl Default for Redactor {
    fn default() -> Self {
        Self::build(&PrivacySettings::default())
    }
}

impl Redactor {
    pub fn new(settings: &PrivacySettings) -> Result<Self, PrivacyProblem> {
        settings.validate()?;
        Ok(Self::build(settings))
    }

    fn build(settings: &PrivacySettings) -> Self {
        let entropy = (settings.redact_secrets && settings.high_entropy).then_some(Entropy {
            min_length: settings.entropy_min_length,
            threshold: settings.entropy_threshold,
        });
        Self {
            plan: Plan {
                secrets: settings.redact_secrets,
                entropy,
                addresses: settings.mask_ip_addresses,
                emails: settings.mask_emails,
                keys: keyed::Keys::new(&settings.extra_secret_keys),
            },
            max_input: MAX_INPUT_BYTES,
        }
    }

    #[must_use]
    pub fn with_max_input(mut self, bytes: usize) -> Self {
        self.max_input = bytes.max(1);
        self
    }

    pub fn max_input(&self) -> usize {
        self.max_input
    }

    fn limit<'a>(&self, text: &'a str) -> (&'a str, usize) {
        if text.len() <= self.max_input {
            return (text, 0);
        }
        let mut cut = floor_boundary(text, self.max_input);
        let window = floor_boundary(text, cut.saturating_sub(TAIL_SEARCH));
        if let Some(space) = text.get(window..cut).and_then(|tail| tail.rfind(char::is_whitespace))
        {
            cut = window + space;
        }
        (text.get(..cut).unwrap_or_default(), text.len() - cut)
    }

    pub(crate) fn pass<'a>(&self, input: &'a str) -> Pass<'a> {
        let (head, dropped) = self.limit(input);
        let first = detect::run(head, &self.plan);
        let open_key = first.open_key;
        let mut report = Report::default();
        for span in &first.spans {
            report.record(span.kind);
        }
        let mut text = assemble(head, first.spans);
        if !report.is_clean() {
            for _ in 1..MAX_PASSES {
                let found = detect::run(&text, &self.plan);
                if found.spans.is_empty() {
                    break;
                }
                for span in &found.spans {
                    report.record(span.kind);
                }
                let next = assemble(&text, found.spans).into_owned();
                text = Cow::Owned(next);
            }
        }
        if dropped > 0 {
            report.record_truncation(dropped);
            let mut owned = text.into_owned();
            let _ = write!(owned, "[TRUNCATED:{dropped} bytes]");
            text = Cow::Owned(owned);
        }
        Pass { text, report, open_key }
    }

    pub fn redact<'a>(&self, text: &'a str) -> Redacted<'a> {
        let pass = self.pass(text);
        Redacted { text: pass.text, report: pass.report }
    }

    pub fn scan(&self, text: &str) -> Report {
        self.pass(text).report
    }

    pub fn redact_field<'a>(&self, key: &str, value: &'a str) -> Redacted<'a> {
        if self.plan.secrets
            && let Some(class) = self.plan.keys.classify(key.as_bytes())
            && keyed::is_secret_value(class, value.as_bytes())
        {
            let mut report = Report::default();
            report.record(Kind::SecretField);
            return Redacted { text: Cow::Borrowed(Kind::SecretField.mask()), report };
        }
        self.redact(value)
    }

    pub fn is_sensitive_key(&self, key: &str) -> bool {
        self.plan.secrets && self.plan.keys.classify(key.as_bytes()).is_some()
    }
}

impl Redact for Redactor {
    fn redact<'a>(&self, text: &'a str, report: &mut Report) -> Cow<'a, str> {
        let redacted = Self::redact(self, text);
        report.merge(&redacted.report);
        redacted.text
    }

    fn redact_field<'a>(&self, key: &str, value: &'a str, report: &mut Report) -> Cow<'a, str> {
        let redacted = Self::redact_field(self, key, value);
        report.merge(&redacted.report);
        redacted.text
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{GROWTH_FACTOR, GROWTH_SLACK, Redact, Redactor};
    use crate::settings::PrivacySettings;
    use crate::{Kind, Report};

    fn redact(text: &str) -> String {
        Redactor::default().redact(text).text.into_owned()
    }

    #[test]
    fn clean_text_is_borrowed_and_reported_clean() {
        let redactor = Redactor::default();
        let redacted = redactor.redact("the service restarted after 3 attempts");
        assert!(matches!(redacted.text, Cow::Borrowed(_)));
        assert!(redacted.report.is_clean());
    }

    #[test]
    fn several_kinds_in_one_line_are_all_masked_and_counted() {
        let redactor = Redactor::default();
        let line = "deploy password=hunter2 url=postgres://app:pw9@db/x key AKIAIOSFODNN7EXAMPLE";
        let redacted = redactor.redact(line);
        assert!(!redacted.text.contains("hunter2"));
        assert!(!redacted.text.contains("pw9"));
        assert!(!redacted.text.contains("AKIAIOSFODNN7EXAMPLE"));
        assert_eq!(redacted.report.count(Kind::SecretField), 1);
        assert_eq!(redacted.report.count(Kind::UrlCredentials), 1);
        assert_eq!(redacted.report.count(Kind::CloudKey), 1);
        assert!(
            redacted
                .text
                .starts_with("deploy password=[REDACTED:secret_field] url=postgres://app:")
        );
    }

    #[test]
    fn redaction_is_idempotent_on_the_samples() {
        for line in [
            "Authorization: Bearer abc123DEF456ghi789",
            "password=hunter2 token=abc.def",
            "postgres://u:p@h/db",
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----",
            "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ",
            "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5",
        ] {
            let once = redact(line);
            assert_eq!(redact(&once), once, "{line}");
        }
    }

    #[test]
    fn disabling_secret_redaction_leaves_secrets_alone() {
        let settings = PrivacySettings { redact_secrets: false, ..PrivacySettings::default() };
        let redactor = Redactor::new(&settings).unwrap();
        let redacted = redactor.redact("password=hunter2");
        assert_eq!(redacted.text, "password=hunter2");
        assert!(redacted.report.is_clean());
    }

    #[test]
    fn masking_addresses_and_emails_is_opt_in() {
        let line = "user bob@example.com from 203.0.113.9";
        assert_eq!(redact(line), line);
        let settings = PrivacySettings {
            mask_ip_addresses: true,
            mask_emails: true,
            ..PrivacySettings::default()
        };
        let redactor = Redactor::new(&settings).unwrap();
        let redacted = redactor.redact(line);
        assert_eq!(redacted.text, "user [REDACTED:email] from [REDACTED:ip_address]");
        assert_eq!(redacted.report.total(), 2);
    }

    #[test]
    fn masking_addresses_works_without_secret_redaction() {
        let settings = PrivacySettings {
            redact_secrets: false,
            mask_ip_addresses: true,
            ..PrivacySettings::default()
        };
        let redactor = Redactor::new(&settings).unwrap();
        assert_eq!(
            redactor.redact("from 203.0.113.9 password=x").text,
            "from [REDACTED:ip_address] password=x"
        );
    }

    #[test]
    fn invalid_settings_are_refused() {
        let settings = PrivacySettings { entropy_min_length: 3, ..PrivacySettings::default() };
        assert!(Redactor::new(&settings).is_err());
    }

    #[test]
    fn scanning_counts_without_changing_anything() {
        let redactor = Redactor::default();
        let report = redactor.scan("a password=x b token=abcdef c");
        assert_eq!(report.count(Kind::SecretField), 2);
        assert!(redactor.scan("nothing here").is_clean());
    }

    #[test]
    fn a_sensitive_field_name_masks_the_whole_value() {
        let redactor = Redactor::default();
        let redacted = redactor.redact_field("db_password", "plain words here");
        assert_eq!(redacted.text, "[REDACTED:secret_field]");
        assert_eq!(redacted.report.count(Kind::SecretField), 1);
        assert!(redactor.is_sensitive_key("X-Api-Key"));
        assert!(!redactor.is_sensitive_key("hostname"));
    }

    #[test]
    fn a_neutral_field_name_still_scans_the_value() {
        let redactor = Redactor::default();
        let redacted = redactor.redact_field("message", "login with password=hunter2");
        assert_eq!(redacted.text, "login with password=[REDACTED:secret_field]");
        let empty = redactor.redact_field("password", "");
        assert_eq!(empty.text, "");
        assert!(empty.report.is_clean());
        let counter = redactor.redact_field("csrf_token", "42");
        assert_eq!(counter.text, "42");
    }

    #[test]
    fn the_trait_object_merges_reports() {
        let redactor: Box<dyn Redact> = Box::new(Redactor::default());
        let mut report = Report::default();
        let first = redactor.redact("password=a1", &mut report);
        let second = redactor.redact_field("token", "xyz", &mut report);
        assert_eq!(first, "password=[REDACTED:secret_field]");
        assert_eq!(second, "[REDACTED:secret_field]");
        assert_eq!(report.count(Kind::SecretField), 2);
    }

    #[test]
    fn input_over_the_limit_is_cut_at_a_word_and_marked() {
        let redactor = Redactor::default().with_max_input(40);
        let text = format!("{} {}", "word".repeat(8), "tail ".repeat(20));
        let redacted = redactor.redact(&text);
        assert!(redacted.text.starts_with(&"word".repeat(8)));
        assert!(redacted.text.contains("[TRUNCATED:"));
        assert_eq!(redacted.text.matches("tail").count(), 1);
        let dropped = usize::try_from(redacted.report.truncated_bytes).unwrap();
        assert_eq!(dropped, text.len() - "wordwordwordwordwordwordwordword tail".len());
        assert_eq!(redactor.scan(&text).truncated_bytes, redacted.report.truncated_bytes);
    }

    #[test]
    fn truncation_never_splits_a_character() {
        let redactor = Redactor::default().with_max_input(7);
        let text = "ééééééééééé";
        let redacted = redactor.redact(text);
        assert!(redacted.text.starts_with("ééé"));
        assert!(redacted.text.contains("[TRUNCATED:"));
    }

    #[test]
    fn a_secret_cut_by_the_limit_is_never_partially_kept() {
        let secret = "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ";
        let text = format!("start {secret}");
        let redactor = Redactor::default().with_max_input(30);
        let redacted = redactor.redact(&text);
        assert!(!redacted.text.contains("q8Zr2VtN5"), "{}", redacted.text);
    }

    #[test]
    fn output_stays_within_the_documented_growth_bound() {
        let redactor = Redactor::default();
        for text in [
            "pwd=1 ".repeat(1000),
            "sig=a ".repeat(1000),
            "token=x ".repeat(1000),
            "password=1,".repeat(500),
        ] {
            let redacted = redactor.redact(&text);
            assert!(redacted.text.len() <= text.len() * GROWTH_FACTOR + GROWTH_SLACK, "{text:.20}");
        }
    }

    #[test]
    fn every_kind_can_be_produced() {
        let settings = PrivacySettings {
            mask_ip_addresses: true,
            mask_emails: true,
            ..PrivacySettings::default()
        };
        let redactor = Redactor::new(&settings).unwrap();
        let samples = [
            (Kind::PrivateKey, "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----"),
            (Kind::CloudKey, "AKIAIOSFODNN7EXAMPLE"),
            (Kind::ServiceToken, "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"),
            (Kind::Jwt, "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl"),
            (Kind::Bearer, "Bearer abc123DEF456ghi789"),
            (Kind::BasicAuth, "Basic dXNlcjpwYXNzd29yZDEyMw=="),
            (Kind::UrlCredentials, "http://u:pw@h/"),
            (Kind::SecretField, "password=abc"),
            (Kind::HighEntropy, "q8Zr2VtN5wKx9PmL3cYb7HdF1sGjA6eU4nB0ZxQ"),
            (Kind::IpAddress, "198.51.100.4"),
            (Kind::Email, "alice@example.com"),
        ];
        for (kind, sample) in samples {
            let redacted = redactor.redact(sample);
            assert!(redacted.report.count(kind) >= 1, "{kind:?}: {sample}: {:?}", redacted.report);
            assert!(redacted.text.contains(kind.mask()), "{kind:?}: {}", redacted.text);
        }
    }
}
