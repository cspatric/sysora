use crate::Kind;
use crate::charset::{KEY_NAME, is_horizontal_space};
use crate::spans::Spans;

const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 512;
const MAX_QUOTED: usize = 4096;
const MAX_LINE_VALUE: usize = 4096;
const MAX_PADDING: usize = 8;
const MIN_DASHED_VALUE: usize = 6;

const LINE_KEYS: &[&[u8]] = &[b"authorization", b"proxyauthorization", b"cookie", b"setcookie"];

const EXACT: &[&[u8]] = &[
    b"password",
    b"passwd",
    b"pwd",
    b"passphrase",
    b"secret",
    b"token",
    b"apikey",
    b"sessionid",
    b"sessid",
    b"phpsessid",
    b"jsessionid",
    b"credential",
    b"credentials",
    b"creds",
    b"otp",
    b"dsn",
    b"connectionstring",
    b"connstr",
    b"bearer",
    b"jwt",
    b"cvv",
];

const GUARDED: &[&[u8]] = &[b"sig", b"sid"];

const CONTAINS: &[&[u8]] = &[
    b"password",
    b"passwd",
    b"passphrase",
    b"apikey",
    b"secretkey",
    b"privatekey",
    b"accesstoken",
    b"refreshtoken",
    b"authtoken",
    b"clientsecret",
    b"secretaccesskey",
    b"sessiontoken",
    b"bearertoken",
];

const SUFFIXES: &[&[u8]] = &[
    b"secret",
    b"pwd",
    b"credentials",
    b"signature",
    b"signingkey",
    b"encryptionkey",
    b"masterkey",
    b"accesskey",
];

const PLACEHOLDERS: &[&[u8]] = &[
    b"null",
    b"none",
    b"nil",
    b"true",
    b"false",
    b"undefined",
    b"n/a",
    b"na",
    b"empty",
    b"unset",
    b"redacted",
    b"required",
    b"hidden",
    b"masked",
    b"missing",
    b"set",
];

const REFERENCE_PREFIXES: &[&[u8]] =
    &[b"{{", b"${", b"$(", b"[REDACTED:", b"env:", b"file:", b"credential:"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Plain,
    Guarded,
    Line,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    extra: Vec<Vec<u8>>,
}

pub(crate) fn normalize(key: &[u8], buffer: &mut [u8; MAX_KEY]) -> usize {
    let mut length = 0;
    for byte in key {
        if matches!(byte, b'-' | b'_' | b'.' | b' ') {
            continue;
        }
        if length == MAX_KEY {
            return 0;
        }
        buffer[length] = byte.to_ascii_lowercase();
        length += 1;
    }
    length
}

fn contains_word(name: &[u8], word: &[u8]) -> bool {
    name.windows(word.len()).any(|window| window == word)
}

impl Keys {
    pub(crate) fn new(extra: &[String]) -> Self {
        let mut keys = Vec::with_capacity(extra.len());
        let mut buffer = [0_u8; MAX_KEY];
        for key in extra {
            let length = normalize(key.as_bytes(), &mut buffer);
            if length > 0 {
                keys.push(buffer[..length].to_vec());
            }
        }
        Self { extra: keys }
    }

    pub(crate) fn classify(&self, key: &[u8]) -> Option<Class> {
        let mut buffer = [0_u8; MAX_KEY];
        let length = normalize(key, &mut buffer);
        let name = buffer.get(..length)?;
        if name.is_empty() {
            return None;
        }
        if LINE_KEYS.contains(&name) {
            return Some(Class::Line);
        }
        if EXACT.contains(&name)
            || CONTAINS.iter().any(|word| contains_word(name, word))
            || SUFFIXES.iter().any(|word| name.ends_with(word))
            || self.extra.iter().any(|word| name.ends_with(word))
        {
            return Some(Class::Plain);
        }
        if GUARDED.contains(&name) || name.ends_with(b"token") {
            return Some(Class::Guarded);
        }
        None
    }
}

fn stops_plain(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'"' | b'\'' | b'`' | b'<' | b'>' | b',' | b';' | b'&' | b')' | b']' | b'}'
        )
}

fn skip_padding(bytes: &[u8], mut index: usize) -> usize {
    let mut skipped = 0;
    while skipped < MAX_PADDING && bytes.get(index).is_some_and(|byte| is_horizontal_space(*byte)) {
        index += 1;
        skipped += 1;
    }
    index
}

fn skip_closing_quote(bytes: &[u8], index: usize) -> usize {
    let mut cursor = index;
    while bytes.get(cursor) == Some(&b'\\') {
        cursor += 1;
    }
    if matches!(bytes.get(cursor), Some(b'"' | b'\'')) { cursor + 1 } else { index }
}

fn separator_end(bytes: &[u8], from: usize) -> Option<usize> {
    let cursor = skip_padding(bytes, from);
    let after = match bytes.get(cursor)? {
        b'=' => match bytes.get(cursor + 1) {
            Some(b'>') => cursor + 2,
            Some(b'=') => return None,
            _ => cursor + 1,
        },
        b':' => match bytes.get(cursor + 1) {
            Some(b'=') => cursor + 2,
            Some(b'/') if bytes.get(cursor + 2) == Some(&b'/') => return None,
            _ => cursor + 1,
        },
        _ => return None,
    };
    Some(skip_padding(bytes, after))
}

fn quoted_end(bytes: &[u8], start: usize, quote: u8, escaped: bool) -> usize {
    let limit = bytes.len().min(start + MAX_QUOTED);
    let mut cursor = start;
    while cursor < limit {
        let byte = bytes[cursor];
        if byte == b'\n' || byte == b'\r' {
            return cursor;
        }
        if escaped {
            if byte == b'\\' && bytes.get(cursor + 1) == Some(&quote) {
                return cursor;
            }
        } else if byte == b'\\' {
            cursor += 2;
            continue;
        } else if byte == quote {
            return cursor;
        }
        cursor += 1;
    }
    limit
}

fn value_bounds(bytes: &[u8], at: usize, class: Class) -> (usize, usize) {
    match bytes.get(at) {
        Some(&quote @ (b'"' | b'\'')) => (at + 1, quoted_end(bytes, at + 1, quote, false)),
        Some(b'\\') if matches!(bytes.get(at + 1), Some(b'"' | b'\'')) => {
            let quote = bytes[at + 1];
            (at + 2, quoted_end(bytes, at + 2, quote, true))
        }
        _ if class == Class::Line => {
            let limit = bytes.len().min(at + MAX_LINE_VALUE);
            let end = bytes
                .get(at..limit)
                .unwrap_or_default()
                .iter()
                .position(|byte| matches!(byte, b'\n' | b'\r' | b'"' | b'\''))
                .map_or(limit, |offset| at + offset);
            (at, end)
        }
        _ => {
            let limit = bytes.len().min(at + MAX_VALUE);
            let end = bytes
                .get(at..limit)
                .unwrap_or_default()
                .iter()
                .position(|byte| stops_plain(*byte))
                .map_or(limit, |offset| at + offset);
            (at, end)
        }
    }
}

fn is_variable_reference(value: &[u8]) -> bool {
    match value.split_first() {
        Some((b'$', name)) => {
            name.len() >= 3
                && name
                    .iter()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
                && !name[0].is_ascii_digit()
        }
        Some((b'%', rest)) => rest.split_last().is_some_and(|(close, name)| {
            *close == b'%'
                && !name.is_empty()
                && name.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        }),
        _ => false,
    }
}

fn is_placeholder(value: &[u8]) -> bool {
    if value.is_empty() {
        return true;
    }
    if REFERENCE_PREFIXES.iter().any(|prefix| value.starts_with(prefix))
        || is_variable_reference(value)
    {
        return true;
    }
    if value.len() >= 3
        && value.len() <= 64
        && value.iter().all(|byte| matches!(byte, b'*' | b'x' | b'X' | b'#' | b'.' | b'-'))
    {
        return true;
    }
    value.len() <= 12 && PLACEHOLDERS.iter().any(|word| value.eq_ignore_ascii_case(word))
}

pub(crate) fn is_secret_value(class: Class, value: &[u8]) -> bool {
    let counter = class == Class::Guarded && value.iter().all(u8::is_ascii_digit);
    !is_placeholder(value) && !counter
}

fn flag_value(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let start = skip_padding(bytes, from);
    if start == from || bytes.get(start).is_none_or(u8::is_ascii_whitespace) {
        return None;
    }
    let bounds = value_bounds(bytes, start, Class::Plain);
    let value = bytes.get(bounds.0..bounds.1).unwrap_or_default();
    if value.starts_with(b"--") || (value.starts_with(b"-") && value.len() < MIN_DASHED_VALUE) {
        return None;
    }
    Some(bounds)
}

pub(crate) fn scan(text: &str, keys: &Keys, spans: &mut Spans) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !KEY_NAME.contains(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && KEY_NAME.contains(bytes[index]) {
            index += 1;
        }
        let end = index;
        let run = bytes.get(start..end).unwrap_or_default();
        let dashes = run.iter().take_while(|byte| **byte == b'-').count();
        let key = run.get(dashes..).unwrap_or_default();
        if key.len() > MAX_KEY || key.len() < 2 {
            continue;
        }
        let after_key = skip_closing_quote(bytes, end);
        let bounds = match separator_end(bytes, after_key) {
            Some(value_at) => {
                keys.classify(key).map(|class| (class, value_bounds(bytes, value_at, class)))
            }
            None if dashes >= 2 => keys
                .classify(key)
                .and_then(|class| flag_value(bytes, end).map(|bounds| (class, bounds))),
            None => None,
        };
        let Some((class, (value_start, value_end))) = bounds else {
            continue;
        };
        let value = bytes.get(value_start..value_end).unwrap_or_default();
        if is_secret_value(class, value) {
            spans.push(text, value_start, value_end, Kind::SecretField);
        }
        index = index.max(value_end);
    }
}

#[cfg(test)]
mod tests {
    use super::{Class, Keys, scan};
    use crate::Kind;
    use crate::spans::Spans;

    fn masked(text: &str) -> Vec<String> {
        masked_with(text, &Keys::default())
    }

    fn masked_with(text: &str, keys: &Keys) -> Vec<String> {
        let mut spans = Spans::default();
        scan(text, keys, &mut spans);
        spans
            .merged()
            .into_iter()
            .inspect(|span| assert_eq!(span.kind, Kind::SecretField))
            .map(|span| text[span.start..span.end].to_owned())
            .collect()
    }

    #[test]
    fn environment_style_assignments() {
        assert_eq!(masked("PASSWORD=hunter2 other=1"), ["hunter2"]);
        assert_eq!(masked("export DB_PASSWORD=s3cr3t!"), ["s3cr3t!"]);
        assert_eq!(
            masked("AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            ["wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"]
        );
    }

    #[test]
    fn json_and_yaml_and_ruby_styles() {
        assert_eq!(masked(r#"{"password": "abc def", "user": "x"}"#), ["abc def"]);
        assert_eq!(masked(r#"{"api_key":"k-1234"}"#), ["k-1234"]);
        assert_eq!(masked("password: hunter2"), ["hunter2"]);
        assert_eq!(masked("'client_secret' => 'abc'"), ["abc"]);
        assert_eq!(masked("token := abc123"), ["abc123"]);
    }

    #[test]
    fn json_inside_a_json_string_uses_escaped_quotes() {
        assert_eq!(masked(r#"{"body":"{\"password\":\"abc\",\"n\":1}"}"#), ["abc"]);
    }

    #[test]
    fn query_strings_stop_at_the_ampersand() {
        assert_eq!(masked("GET /login?user=a&password=pw1&next=/home"), ["pw1"]);
        assert_eq!(
            masked("https://x.blob.core.windows.net/c?sv=1&sig=abc%2Bdef%3D&se=2"),
            ["abc%2Bdef%3D"]
        );
    }

    #[test]
    fn connection_strings_stop_at_the_semicolon() {
        assert_eq!(masked("Server=db;Database=x;Password=pw1;Trusted=no"), ["pw1"]);
    }

    #[test]
    fn command_line_flags_take_the_next_word() {
        assert_eq!(masked("mysql --user=root --password hunter2 --host=db"), ["hunter2"]);
        assert_eq!(masked("tool --token abc123 run"), ["abc123"]);
        assert_eq!(masked("tool --password --other").len(), 0);
        assert_eq!(masked("tool --password=abc"), ["abc"]);
    }

    #[test]
    fn header_values_are_masked_to_the_end_of_the_line() {
        assert_eq!(masked("Authorization: Bearer abc.def.ghi\nnext line"), ["Bearer abc.def.ghi"]);
        assert_eq!(masked("Cookie: a=1; session=xyz"), ["a=1; session=xyz"]);
        assert_eq!(
            masked(r#"curl -H "Authorization: Basic dXNlcjpwdw==" url"#),
            ["Basic dXNlcjpwdw=="]
        );
        assert_eq!(masked(r#"{"Authorization": "Bearer abc"}"#), ["Bearer abc"]);
    }

    #[test]
    fn placeholders_and_references_are_not_secrets() {
        for text in [
            "password=",
            "password: null",
            "password=none",
            "token=true",
            "password=***",
            "password=$DB_PASSWORD",
            "password=${DB_PASSWORD}",
            "password=%DB_PASSWORD%",
            "token=$(cat /run/token)",
            "password={{ vault.password }}",
            "secret=env:SYSORA_KEY",
            "token=file:/run/secrets/t",
            "password=[REDACTED:secret_field]",
            "password: required",
            "token = <your token>",
        ] {
            assert!(masked(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_password_that_starts_with_a_symbol_is_still_a_password() {
        assert_eq!(masked("password=$3cr3t!"), ["$3cr3t!"]);
        assert_eq!(masked("password=%LRru0GZ_8JRD"), ["%LRru0GZ_8JRD"]);
        assert_eq!(masked("password=$a"), ["$a"]);
        assert_eq!(masked("--password -j3U-x3kXsR9o --retries 3"), ["-j3U-x3kXsR9o"]);
        assert_eq!(masked("--password -v --retries 3").len(), 0);
    }

    #[test]
    fn counters_that_end_in_token_are_not_secrets_but_passwords_always_are() {
        assert_eq!(masked("max_token=512 token_count=3").len(), 0);
        assert_eq!(masked("csrf_token=12345").len(), 0);
        assert_eq!(masked("password=1234"), ["1234"]);
        assert_eq!(masked("otp=123456"), ["123456"]);
        assert_eq!(masked("audit: type=1326 sig=11 arch=c000003e").len(), 0);
    }

    #[test]
    fn keys_that_only_look_similar_are_not_matched() {
        for text in [
            "passage=3",
            "keyboard=us",
            "secret_name=db-creds",
            "tokens=12",
            "max_tokens=1000",
            "compass=north",
            "user=alice",
            "key=value",
            "access_key_id=AKIA",
        ] {
            assert!(masked(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn extra_keys_from_the_settings_match_by_suffix() {
        let keys = Keys::new(&["x-internal-key".to_owned()]);
        assert_eq!(masked_with("X-Internal-Key: abc123", &keys), ["abc123"]);
        assert_eq!(masked_with("my_x_internal_key=abc123", &keys), ["abc123"]);
        assert_eq!(masked("X-Internal-Key: abc123").len(), 0);
    }

    #[test]
    fn urls_are_not_mistaken_for_separators() {
        assert_eq!(masked("token://example").len(), 0);
        assert_eq!(masked("password == expected").len(), 0);
    }

    #[test]
    fn classification_distinguishes_the_three_classes() {
        let keys = Keys::default();
        assert_eq!(keys.classify(b"Authorization"), Some(Class::Line));
        assert_eq!(keys.classify(b"db-password"), Some(Class::Plain));
        assert_eq!(keys.classify(b"refresh_token"), Some(Class::Plain));
        assert_eq!(keys.classify(b"csrf_token"), Some(Class::Guarded));
        assert_eq!(keys.classify(b"hostname"), None);
        assert_eq!(keys.classify(b""), None);
        assert_eq!(keys.classify(&[b'a'; 200]), None);
    }

    #[test]
    fn values_are_capped_and_long_inputs_stay_linear() {
        let long = "a".repeat(5000);
        let found = masked(&format!("password={long} tail"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].len(), super::MAX_VALUE);
        let started = std::time::Instant::now();
        assert_eq!(masked(&"a=a".repeat(300_000)).len(), 0);
        assert!(masked(&"password=".repeat(100_000)).len() <= 100_000);
        assert!(masked(&"\"password\": \"".repeat(80_000)).len() <= 80_000);
        assert!(started.elapsed().as_secs() < 5);
    }

    #[test]
    fn a_quoted_value_runs_to_the_matching_quote_and_not_past_the_line() {
        assert_eq!(masked(r#"password="a b\"c d" rest"#), [r#"a b\"c d"#]);
        assert_eq!(masked("password=\"unterminated\nnext"), ["unterminated"]);
    }
}
