use crate::Kind;
use crate::charset::{
    ALPHANUMERIC, ALPHANUMERIC_DASH, ALPHANUMERIC_UNDERSCORE, Charset, HEX, PATH_SAFE, UPPER_DIGIT,
    URL_SAFE, URL_SAFE_DOT, is_alphanumeric,
};
use crate::spans::Spans;

struct Rule {
    prefix: &'static [u8],
    kind: Kind,
    body: &'static Charset,
    min: usize,
    max: usize,
    mixed: bool,
}

const fn rule(
    prefix: &'static str,
    kind: Kind,
    body: &'static Charset,
    min: usize,
    max: usize,
) -> Rule {
    Rule { prefix: prefix.as_bytes(), kind, body, min, max, mixed: false }
}

const fn mixed(
    prefix: &'static str,
    kind: Kind,
    body: &'static Charset,
    min: usize,
    max: usize,
) -> Rule {
    Rule { prefix: prefix.as_bytes(), kind, body, min, max, mixed: true }
}

const RULES: &[Rule] = &[
    rule("AKIA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("ASIA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("ABIA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("ACCA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("AGPA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("AIDA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("AIPA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("ANPA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("ANVA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("AROA", Kind::CloudKey, &UPPER_DIGIT, 16, 16),
    rule("AIza", Kind::CloudKey, &URL_SAFE, 35, 35),
    rule("ya29.", Kind::CloudKey, &URL_SAFE, 20, 2048),
    rule("GOCSPX-", Kind::CloudKey, &URL_SAFE, 28, 28),
    rule("github_pat_", Kind::ServiceToken, &ALPHANUMERIC_UNDERSCORE, 22, 255),
    rule("ghp_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("gho_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("ghu_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("ghs_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("ghr_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("glpat-", Kind::ServiceToken, &URL_SAFE, 20, 64),
    rule("glsa_", Kind::ServiceToken, &ALPHANUMERIC_UNDERSCORE, 32, 64),
    rule("xoxb-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("xoxp-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("xoxa-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("xoxr-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("xoxs-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("xapp-", Kind::ServiceToken, &ALPHANUMERIC_DASH, 10, 255),
    rule("sk_live_", Kind::ServiceToken, &ALPHANUMERIC, 16, 255),
    rule("sk_test_", Kind::ServiceToken, &ALPHANUMERIC, 16, 255),
    rule("rk_live_", Kind::ServiceToken, &ALPHANUMERIC, 16, 255),
    rule("rk_test_", Kind::ServiceToken, &ALPHANUMERIC, 16, 255),
    rule("whsec_", Kind::ServiceToken, &ALPHANUMERIC, 16, 255),
    rule("npm_", Kind::ServiceToken, &ALPHANUMERIC, 30, 255),
    rule("pypi-", Kind::ServiceToken, &URL_SAFE, 50, 2048),
    rule("SG.", Kind::ServiceToken, &URL_SAFE_DOT, 40, 255),
    rule("sk-ant-", Kind::ServiceToken, &URL_SAFE, 20, 512),
    rule("sk-proj-", Kind::ServiceToken, &URL_SAFE, 20, 512),
    rule("sk-svcacct-", Kind::ServiceToken, &URL_SAFE, 20, 512),
    rule("sk-admin-", Kind::ServiceToken, &URL_SAFE, 20, 512),
    mixed("sk-", Kind::ServiceToken, &URL_SAFE, 20, 512),
    rule("hf_", Kind::ServiceToken, &ALPHANUMERIC, 30, 60),
    rule("dop_v1_", Kind::ServiceToken, &HEX, 64, 64),
    rule("doo_v1_", Kind::ServiceToken, &HEX, 64, 64),
    rule("dor_v1_", Kind::ServiceToken, &HEX, 64, 64),
    rule("shpat_", Kind::ServiceToken, &HEX, 32, 32),
    rule("shpss_", Kind::ServiceToken, &HEX, 32, 32),
    rule("shpca_", Kind::ServiceToken, &HEX, 32, 32),
    rule("shppa_", Kind::ServiceToken, &HEX, 32, 32),
    rule("dckr_pat_", Kind::ServiceToken, &URL_SAFE, 20, 64),
    rule("sq0atp-", Kind::ServiceToken, &URL_SAFE, 22, 64),
    rule("sq0csp-", Kind::ServiceToken, &URL_SAFE, 22, 64),
    rule("hvs.", Kind::ServiceToken, &URL_SAFE, 24, 512),
    rule("hvb.", Kind::ServiceToken, &URL_SAFE, 24, 512),
    rule("AGE-SECRET-KEY-1", Kind::ServiceToken, &UPPER_DIGIT, 58, 58),
    rule("key-", Kind::ServiceToken, &HEX, 32, 32),
    rule("ATATT3", Kind::ServiceToken, &URL_SAFE, 80, 512),
    rule("hooks.slack.com/services/", Kind::ServiceToken, &PATH_SAFE, 20, 128),
    rule("discord.com/api/webhooks/", Kind::ServiceToken, &PATH_SAFE, 40, 128),
    rule("discordapp.com/api/webhooks/", Kind::ServiceToken, &PATH_SAFE, 40, 128),
];

const STARTS: [bool; 256] = starts();

const fn starts() -> [bool; 256] {
    let mut table = [false; 256];
    let mut index = 0;
    while index < RULES.len() {
        table[RULES[index].prefix[0] as usize] = true;
        index += 1;
    }
    table
}

pub(crate) fn scan(text: &str, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if STARTS[usize::from(bytes[index])]
            && boundary_before(bytes, index)
            && let Some((end, kind)) = first_match(bytes, index)
        {
            spans.push(text, index, end, kind);
            index = end;
            continue;
        }
        index += 1;
    }
}

fn boundary_before(bytes: &[u8], index: usize) -> bool {
    index == 0 || bytes.get(index - 1).is_none_or(|byte| !is_alphanumeric(*byte))
}

fn first_match(bytes: &[u8], at: usize) -> Option<(usize, Kind)> {
    let rest = bytes.get(at..)?;
    RULES.iter().find_map(|rule| {
        let end = apply(rest, rule)?;
        Some((at + end, rule.kind))
    })
}

fn apply(rest: &[u8], rule: &Rule) -> Option<usize> {
    if !rest.starts_with(rule.prefix) {
        return None;
    }
    let body = rest.get(rule.prefix.len()..)?;
    let window = body.get(..body.len().min(rule.max))?;
    let length = window.iter().take_while(|byte| rule.body.contains(**byte)).count();
    if length < rule.min {
        return None;
    }
    if rule.min == rule.max && body.get(length).is_some_and(|byte| rule.body.contains(*byte)) {
        return None;
    }
    let matched = window.get(..length)?;
    if rule.mixed
        && !(matched.iter().any(u8::is_ascii_digit) && matched.iter().any(u8::is_ascii_alphabetic))
    {
        return None;
    }
    Some(rule.prefix.len() + length)
}

#[cfg(test)]
mod tests {
    use super::{RULES, scan};
    use crate::Kind;
    use crate::spans::{Span, Spans};

    fn spans_of(text: &str) -> Vec<Span> {
        let mut spans = Spans::default();
        scan(text, &mut spans);
        spans.merged()
    }

    fn only(text: &str) -> (String, Kind) {
        let spans = spans_of(text);
        assert_eq!(spans.len(), 1, "{text}");
        (text[spans[0].start..spans[0].end].to_owned(), spans[0].kind)
    }

    #[test]
    fn aws_access_key_ids_are_cloud_keys() {
        let (matched, kind) = only("key AKIAIOSFODNN7EXAMPLE is set");
        assert_eq!(matched, "AKIAIOSFODNN7EXAMPLE");
        assert_eq!(kind, Kind::CloudKey);
    }

    #[test]
    fn an_access_key_id_that_is_too_long_or_too_short_is_not_matched() {
        assert_eq!(spans_of("AKIAIOSFODNN7EXAMPLEXTRA").len(), 0);
        assert_eq!(spans_of("AKIAIOSFODNN7EXAMP").len(), 0);
    }

    #[test]
    fn a_prefix_inside_a_longer_word_is_not_matched() {
        assert_eq!(spans_of("TASKAKIAIOSFODNN7EXAMPLE").len(), 0);
        assert_eq!(spans_of("monkey-0123456789abcdef0123456789abcdef").len(), 0);
    }

    #[test]
    fn github_tokens_are_service_tokens() {
        let token = format!("ghp_{}", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5");
        let (matched, kind) = only(&format!("Authorization failed for {token}."));
        assert_eq!(matched, token);
        assert_eq!(kind, Kind::ServiceToken);
    }

    #[test]
    fn slack_stripe_google_npm_and_hugging_face_formats_match() {
        let samples = [
            concat!("xoxb-", "123456789012-1234567890123-AbCdEfGhIjKlMnOpQrStUvWx"),
            concat!("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc"),
            concat!("AIza", "SyA-1234567890abcdefghijklmnopqrstu"),
            concat!("npm_", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"),
            concat!("hf_", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2k"),
            concat!("glpat-", "aB3dE6gH9jK2mN5pQ8sT"),
            concat!("SG.", "aB3dE6gH9jK2mN5pQ8sT1v.W4yZ7cF0hJ2kL5aB3dE6gH9jK2mN5pQ8sT1vW4yZ7c"),
            concat!("sk-ant-", "api03-aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"),
            concat!("sk-", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5aB3d"),
            concat!("hvs.", "CAESIJlU9aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"),
        ];
        for sample in samples {
            let (matched, _) = only(&format!("value={sample} end"));
            assert_eq!(matched, sample, "{sample}");
        }
    }

    #[test]
    fn the_generic_openai_prefix_needs_letters_and_digits() {
        assert_eq!(spans_of("sk-learn-model-validation-service").len(), 0);
        assert_eq!(spans_of(concat!("sk-", "aB3dE6gH9jK2mN5pQ8sT1vW4")).len(), 1);
    }

    #[test]
    fn webhook_urls_with_secret_paths_match() {
        let text = concat!(
            "post https://hooks.slack.com/",
            "services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX done"
        );
        let (matched, kind) = only(text);
        assert!(matched.starts_with("hooks.slack.com/services/"));
        assert_eq!(kind, Kind::ServiceToken);
    }

    #[test]
    fn every_rule_prefix_is_present_in_the_start_table() {
        for rule in RULES {
            assert!(super::STARTS[usize::from(rule.prefix[0])]);
            assert!(rule.min <= rule.max);
            assert_ne!(rule.prefix.len(), 0);
        }
    }

    #[test]
    fn a_long_run_of_a_prefix_is_linear() {
        let text = "AKIA-".repeat(200_000);
        let started = std::time::Instant::now();
        assert_eq!(spans_of(&text).len(), 0);
        assert!(started.elapsed().as_secs() < 5);
        let text = "ghp_".repeat(250_000);
        assert_eq!(spans_of(&text).len(), 0);
        let text = format!("ya29.{}", "a".repeat(1 << 20));
        assert_eq!(spans_of(&text).len(), 1);
    }
}
