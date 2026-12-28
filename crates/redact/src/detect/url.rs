use super::pem::find;
use crate::spans::Spans;
use crate::{Kind, MASK_PREFIX};

const MAX_AUTHORITY: usize = 2048;
const MIN_BARE_USER: usize = 20;

fn ends_authority(byte: u8) -> bool {
    matches!(
        byte,
        b'/' | b'?'
            | b'#'
            | b' '
            | b'\t'
            | b'\r'
            | b'\n'
            | b'"'
            | b'\''
            | b'<'
            | b'>'
            | b'`'
            | b'\\'
    )
}

pub(crate) fn scan(text: &str, spans: &mut Spans, claimed: &mut Vec<usize>) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(offset) = bytes.get(index..).and_then(|rest| find(rest, b"://")) {
        let authority_start = index + offset + 3;
        index = authority_start;
        let window = bytes
            .get(authority_start..bytes.len().min(authority_start + MAX_AUTHORITY))
            .unwrap_or_default();
        let length = window.iter().position(|byte| ends_authority(*byte)).unwrap_or(window.len());
        let authority = window.get(..length).unwrap_or_default();
        let Some(at) = authority.iter().rposition(|byte| *byte == b'@') else {
            continue;
        };
        let userinfo = authority.get(..at).unwrap_or_default();
        if userinfo.starts_with(MASK_PREFIX.as_bytes()) {
            index = authority_start + at + 1;
            continue;
        }
        let masked = match userinfo.iter().position(|byte| *byte == b':') {
            Some(colon) => {
                let password = userinfo.get(colon + 1..).unwrap_or_default();
                if password.is_empty() || password.starts_with(MASK_PREFIX.as_bytes()) {
                    None
                } else {
                    Some((authority_start + colon + 1, authority_start + at))
                }
            }
            None if userinfo.len() >= MIN_BARE_USER && crate::shape::looks_secret(userinfo) => {
                Some((authority_start, authority_start + at))
            }
            None => None,
        };
        if let Some((start, end)) = masked {
            spans.push(text, start, end, Kind::UrlCredentials);
            claimed.push(authority_start + at);
            index = authority_start + at + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scan;
    use crate::Kind;
    use crate::spans::{Span, Spans};

    fn run(text: &str) -> (Vec<Span>, Vec<usize>) {
        let mut spans = Spans::default();
        let mut claimed = Vec::new();
        scan(text, &mut spans, &mut claimed);
        (spans.merged(), claimed)
    }

    #[test]
    fn the_password_of_a_url_is_masked_and_the_user_stays() {
        let text = "connect postgres://app:hunter2@db.example.com:5432/orders ok";
        let (spans, claimed) = run(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, Kind::UrlCredentials);
        assert_eq!(&text[spans[0].start..spans[0].end], "hunter2");
        assert_eq!(claimed.len(), 1);
        assert_eq!(&text[claimed[0]..=claimed[0]], "@");
    }

    #[test]
    fn a_user_without_a_password_is_not_a_secret() {
        let (spans, _) = run("clone ssh://git@github.com/org/repo.git");
        assert_eq!(spans.len(), 0);
    }

    #[test]
    fn a_long_random_user_is_treated_as_a_token() {
        let text = "https://aB3dE6gH9jK2mN5pQ8sT1vW4@example.com/x";
        let (spans, _) = run(text);
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].start..spans[0].end], "aB3dE6gH9jK2mN5pQ8sT1vW4");
    }

    #[test]
    fn an_at_sign_after_the_path_is_not_userinfo() {
        let (spans, _) = run("https://example.com/users/alice:secret@home");
        assert_eq!(spans.len(), 0);
    }

    #[test]
    fn a_password_that_contains_an_at_sign_is_masked_to_the_last_one() {
        let text = "mysql://root:p@ss@host/db";
        let (spans, _) = run(text);
        assert_eq!(&text[spans[0].start..spans[0].end], "p@ss");
    }

    #[test]
    fn an_empty_or_already_masked_password_is_left_alone() {
        assert_eq!(run("redis://user:@host").0.len(), 0);
        assert_eq!(run("redis://user:[REDACTED:url_credentials]@host").0.len(), 0);
    }

    #[test]
    fn a_userinfo_that_is_a_mask_is_left_alone() {
        assert_eq!(run("x://[REDACTED:url_credentials]@host/").0.len(), 0);
        assert_eq!(run("x://[REDACTED:url_credentials]@host-----END").0.len(), 0);
    }

    #[test]
    fn many_schemes_stay_linear() {
        let text = "a://".repeat(250_000);
        let started = std::time::Instant::now();
        assert_eq!(run(&text).0.len(), 0);
        let text = format!("x://{}", "a".repeat(1 << 20));
        assert_eq!(run(&text).0.len(), 0);
        assert!(started.elapsed().as_secs() < 5);
    }
}
