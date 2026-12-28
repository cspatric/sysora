use std::io::Write;
use std::time::Duration;

use ureq::Agent;
use ureq::http::Response;

use crate::source::{Remote, is_loopback};
use crate::{Fetcher, PullError, copy_capped};

pub const MAX_REDIRECTS: usize = 3;

#[derive(Debug)]
pub struct HttpFetcher {
    agent: Agent,
    remote: Remote,
    allowed_hosts: Vec<String>,
}

fn split(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let (authority, path) =
        rest.split_once('/').map_or((rest, ""), |(authority, path)| (authority, path));
    Some((scheme, authority, path))
}

fn host_of(authority: &str) -> &str {
    authority
        .rsplit_once(':')
        .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(authority, |(host, _)| host)
}

impl HttpFetcher {
    pub fn new(remote: Remote, allowed_hosts: Vec<String>, timeout: Duration) -> Self {
        let agent: Agent = Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .user_agent(format!("sysora/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { agent, remote, allowed_hosts }
    }

    fn follow(&self, current: &str, location: &str) -> Result<String, PullError> {
        let next = if location.starts_with('/') && !location.starts_with("//") {
            format!("{}{location}", self.remote.origin())
        } else if location.starts_with("https://") || location.starts_with("http://") {
            location.to_owned()
        } else {
            return Err(PullError::Redirect(format!(
                "{location:?} is not an absolute URL or an absolute path"
            )));
        };
        let (scheme, authority, path) = split(&next)
            .ok_or_else(|| PullError::Redirect("the target is not a URL".to_owned()))?;
        if authority.contains('@') || path.contains('\\') || next.contains(['\r', '\n', ' ']) {
            return Err(PullError::Redirect(
                "the target carries user information or unsafe characters".to_owned(),
            ));
        }
        let host = host_of(authority);
        if current.starts_with("https://") && scheme != "https" {
            return Err(PullError::Redirect(
                "a redirect from https to http is a downgrade".to_owned(),
            ));
        }
        if scheme != "https" && !(scheme == "http" && is_loopback(host)) {
            return Err(PullError::Redirect(format!("{scheme} is not accepted")));
        }
        let same = host == self.remote.host();
        if !same && !self.allowed_hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(host)) {
            return Err(PullError::Redirect(format!(
                "{host} is not the host of the source and is not allowed: add --allow-host {host} to follow it"
            )));
        }
        Ok(next)
    }

    fn request(&self, name: &str, head: bool) -> Result<Response<ureq::Body>, PullError> {
        let mut url = self.remote.url(name);
        for _ in 0..=MAX_REDIRECTS {
            let outcome =
                if head { self.agent.head(&url).call() } else { self.agent.get(&url).call() };
            let response = outcome.map_err(|error| PullError::Fetch {
                name: name.to_owned(),
                message: error.to_string(),
            })?;
            let status = response.status().as_u16();
            match status {
                200..=299 => return Ok(response),
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .headers()
                        .get("location")
                        .and_then(|value| value.to_str().ok())
                        .ok_or_else(|| {
                            PullError::Redirect("a redirect has no Location header".to_owned())
                        })?
                        .to_owned();
                    url = self.follow(&url, &location)?;
                }
                404 | 410 => return Err(PullError::NotFound { name: name.to_owned() }),
                other => {
                    return Err(PullError::Fetch {
                        name: name.to_owned(),
                        message: format!("the server answered {other}"),
                    });
                }
            }
        }
        Err(PullError::Redirect(format!("more than {MAX_REDIRECTS} redirects")))
    }
}

impl Fetcher for HttpFetcher {
    fn size(&mut self, name: &str) -> Result<Option<u64>, PullError> {
        let response = self.request(name, true)?;
        Ok(response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok()))
    }

    fn fetch(&mut self, name: &str, limit: u64, out: &mut dyn Write) -> Result<u64, PullError> {
        let mut response = self.request(name, false)?;
        let declared = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        let mut reader = response.body_mut().with_config().limit(limit.saturating_add(1)).reader();
        copy_capped(name, &mut reader, out, limit, declared)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::HttpFetcher;
    use crate::{PullError, Source};

    fn fetcher(allowed: &[&str]) -> HttpFetcher {
        let Source::Remote(remote) =
            Source::parse("https://models.example.com/packs", Some("1.0.0")).unwrap()
        else {
            panic!()
        };
        HttpFetcher::new(
            remote,
            allowed.iter().map(|host| (*host).to_owned()).collect(),
            Duration::from_secs(1),
        )
    }

    const CURRENT: &str = "https://models.example.com/packs/1.0.0/manifest.toml";

    #[test]
    fn a_redirect_is_followed_only_within_the_rules() {
        let plain = fetcher(&[]);
        assert_eq!(
            plain.follow(CURRENT, "/mirror/manifest.toml").unwrap(),
            "https://models.example.com/mirror/manifest.toml"
        );
        assert_eq!(
            plain.follow(CURRENT, "https://models.example.com/other").unwrap(),
            "https://models.example.com/other"
        );
        for location in [
            "http://models.example.com/x",
            "https://cdn.example.net/x",
            "https://user@models.example.com/x",
            "//cdn.example.net/x",
            "relative/x",
            "ftp://models.example.com/x",
        ] {
            assert!(
                matches!(plain.follow(CURRENT, location), Err(PullError::Redirect(_))),
                "{location}"
            );
        }
    }

    #[test]
    fn an_allowed_host_is_followed_and_a_downgrade_never_is() {
        let allowing = fetcher(&["cdn.example.net"]);
        assert_eq!(
            allowing.follow(CURRENT, "https://CDN.example.net:8443/x").unwrap(),
            "https://CDN.example.net:8443/x"
        );
        assert!(allowing.follow(CURRENT, "http://127.0.0.1/x").is_err());
        assert!(allowing.follow(CURRENT, "http://cdn.example.net/x").is_err());
    }
}
