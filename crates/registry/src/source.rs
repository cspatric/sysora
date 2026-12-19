use std::fs;
use std::path::PathBuf;

use crate::PullError;
use crate::revision::pinned_revision;

const HUGGING_FACE: &str = "https://huggingface.co";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    base: String,
    origin: String,
    host: String,
    label: String,
}

impl Remote {
    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn url(&self, name: &str) -> String {
        format!("{}/{name}", self.base)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Directory(PathBuf),
    Archive(PathBuf),
    Remote(Remote),
}

pub(crate) fn is_loopback(host: &str) -> bool {
    host == "localhost" || host == "127.0.0.1" || host == "[::1]"
}

fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [owner, name].iter().all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    })
}

fn remote_of(url: &str, label: String, revision: &str) -> Result<Source, PullError> {
    let (scheme, rest) =
        url.split_once("://").ok_or_else(|| PullError::Source(format!("{url:?} is not a URL")))?;
    let (authority, path) =
        rest.split_once('/').map_or((rest, ""), |(authority, path)| (authority, path));
    if authority.is_empty() || authority.contains('@') || authority.contains(' ') {
        return Err(PullError::Source(
            "the URL must name a host and carry no user information".to_owned(),
        ));
    }
    if path.contains(['?', '#', '\\']) || path.split('/').any(|part| part == ".." || part == ".") {
        return Err(PullError::Source(
            "the URL path must be plain: no query, fragment, backslash or dot segments".to_owned(),
        ));
    }
    let host = authority
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(authority, |(host, _)| host);
    match scheme {
        "https" => {}
        "http" if is_loopback(host) => {}
        "http" => {
            return Err(PullError::Source(
                "http is accepted for loopback addresses only, use https".to_owned(),
            ));
        }
        other => return Err(PullError::Source(format!("the scheme {other:?} is not supported"))),
    }
    let path = path.trim_end_matches('/');
    let base = if path.is_empty() {
        format!("{scheme}://{authority}/{revision}")
    } else {
        format!("{scheme}://{authority}/{path}/{revision}")
    };
    Ok(Source::Remote(Remote {
        base,
        origin: format!("{scheme}://{authority}"),
        host: host.to_owned(),
        label,
    }))
}

impl Source {
    pub fn parse(spec: &str, revision: Option<&str>) -> Result<Self, PullError> {
        if let Some(repo) = spec.strip_prefix("hf:") {
            if !valid_repo(repo) {
                return Err(PullError::Source("a Hugging Face source is hf:owner/name".to_owned()));
            }
            let revision = pinned_revision(revision.ok_or(PullError::RevisionRequired)?)?;
            return remote_of(&format!("{HUGGING_FACE}/{repo}/resolve"), spec.to_owned(), revision);
        }
        if spec.starts_with("https://") || spec.starts_with("http://") {
            let revision = pinned_revision(revision.ok_or(PullError::RevisionRequired)?)?;
            return remote_of(spec, spec.to_owned(), revision);
        }
        let path = PathBuf::from(spec);
        let metadata = fs::metadata(&path)
            .map_err(|error| PullError::Source(format!("cannot read {spec}: {error}")))?;
        if metadata.is_dir() {
            return Ok(Self::Directory(path));
        }
        let name = spec.to_ascii_lowercase();
        if metadata.is_file() && [".tar", ".tar.gz", ".tgz"].iter().any(|ext| name.ends_with(ext)) {
            return Ok(Self::Archive(path));
        }
        Err(PullError::Source(format!(
            "{spec} is neither a directory nor a .tar, .tar.gz or .tgz archive"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::Source;
    use crate::PullError;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn remote(spec: &str, revision: Option<&str>) -> Result<super::Remote, PullError> {
        match Source::parse(spec, revision)? {
            Source::Remote(remote) => Ok(remote),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_hugging_face_source_resolves_at_a_pinned_revision() {
        let remote = remote("hf:example/sysora-models", Some(COMMIT)).unwrap();
        assert_eq!(
            remote.url("manifest.toml"),
            format!("https://huggingface.co/example/sysora-models/resolve/{COMMIT}/manifest.toml")
        );
        assert_eq!(remote.host(), "huggingface.co");
    }

    #[test]
    fn a_base_url_gets_the_revision_appended() {
        let remote = remote("https://models.example.com/packs/nano/", Some("1.2.3")).unwrap();
        assert_eq!(remote.base(), "https://models.example.com/packs/nano/1.2.3");
        assert_eq!(remote.origin(), "https://models.example.com");
    }

    #[test]
    fn a_remote_source_without_a_pinned_revision_is_refused() {
        assert!(matches!(
            Source::parse("https://example.com/p", None),
            Err(PullError::RevisionRequired)
        ));
        assert!(matches!(Source::parse("hf:a/b", Some("main")), Err(PullError::Revision(_))));
        assert!(matches!(
            Source::parse("https://example.com/p", Some("latest")),
            Err(PullError::Revision(_))
        ));
    }

    #[test]
    fn unsafe_urls_are_refused() {
        for bad in [
            "http://example.com/p",
            "ftp://example.com/p",
            "https://user:pw@example.com/p",
            "https://example.com/p?x=1",
            "https://example.com/../p",
            "https:///p",
            "hf:only-one-part",
            "hf:a/b/c",
            "hf:../b",
        ] {
            assert!(Source::parse(bad, Some("1.2.3")).is_err(), "{bad}");
        }
        assert!(remote("http://127.0.0.1:8080/p", Some("1.2.3")).is_ok());
        assert!(remote("http://localhost/p", Some("1.2.3")).is_ok());
    }

    #[test]
    fn local_sources_are_directories_or_archives() {
        let dir = tempfile::tempdir().unwrap();
        let spec = dir.path().to_str().unwrap();
        assert!(matches!(Source::parse(spec, None), Ok(Source::Directory(_))));
        let archive = dir.path().join("pack.tar.gz");
        std::fs::write(&archive, b"x").unwrap();
        assert!(matches!(Source::parse(archive.to_str().unwrap(), None), Ok(Source::Archive(_))));
        let other = dir.path().join("pack.zip");
        std::fs::write(&other, b"x").unwrap();
        assert!(Source::parse(other.to_str().unwrap(), None).is_err());
        assert!(Source::parse("/nonexistent/path/pack", None).is_err());
    }
}
