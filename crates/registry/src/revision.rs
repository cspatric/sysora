use crate::PullError;

const MAX_LENGTH: usize = 64;

fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_version(text: &str) -> bool {
    let body = text.strip_prefix('v').unwrap_or(text);
    let (core, rest) = body.split_once(['-', '+']).map_or((body, ""), |(core, rest)| (core, rest));
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers.iter().all(|part| {
            !part.is_empty() && part.len() <= 9 && part.bytes().all(|byte| byte.is_ascii_digit())
        })
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

pub fn pinned_revision(text: &str) -> Result<&str, PullError> {
    if text.len() <= MAX_LENGTH && (is_commit(text) || is_version(text)) {
        Ok(text)
    } else {
        Err(PullError::Revision(text.chars().take(MAX_LENGTH).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::pinned_revision;

    #[test]
    fn commits_and_versions_are_pinned() {
        for good in [
            "0123456789abcdef0123456789abcdef01234567",
            &"A".repeat(64),
            "1.2.3",
            "v0.1.0-alpha.3",
            "2.0.0+build.5",
        ] {
            assert_eq!(pinned_revision(good).unwrap(), good);
        }
    }

    #[test]
    fn branches_tags_and_tricks_are_refused() {
        for bad in [
            "",
            "main",
            "master",
            "latest",
            "HEAD",
            "refs/heads/main",
            "1.2",
            "1.2.3.4",
            "v1.2.x",
            "0123456789abcdef0123456789abcdef0123456",
            "../1.2.3",
            "1.2.3/../../x",
            "1.2.3 ",
            &"1".repeat(65),
        ] {
            assert!(pinned_revision(bad).is_err(), "{bad:?}");
        }
    }
}
