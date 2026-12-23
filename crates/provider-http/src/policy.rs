use std::fmt::Write as _;
use std::net::IpAddr;

use sysora_provider::{ErrorKind, ProviderError};
use ureq::http::Uri;

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Misconfigured, message)
}

pub fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

pub fn check_url(url: &str, carries_secret: bool) -> Result<(), ProviderError> {
    let uri: Uri = url.parse().map_err(|_| refuse("the endpoint URL is not valid"))?;
    let secure = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => false,
        _ => return Err(refuse("the endpoint URL must start with http:// or https://")),
    };
    let Some(authority) = uri.authority() else {
        return Err(refuse("the endpoint URL has no host"));
    };
    if authority.as_str().contains('@') {
        return Err(refuse(
            "the endpoint URL must not hold a user name or a password: use a secret reference",
        ));
    }
    if uri.query().is_some() || url.contains('#') {
        return Err(refuse(
            "the endpoint URL must not hold a query or a fragment: a credential does not belong in a URL",
        ));
    }
    if carries_secret && !secure && !is_loopback_host(authority.host()) {
        return Err(refuse(
            "a credential would cross the network in clear text: use https, or a host on this machine",
        ));
    }
    Ok(())
}

pub fn host_header(url: &str) -> Result<String, ProviderError> {
    let uri: Uri = url.parse().map_err(|_| refuse("the endpoint URL is not valid"))?;
    let default = match uri.scheme_str() {
        Some("https") => 443,
        Some("http") => 80,
        _ => return Err(refuse("the endpoint URL must start with http:// or https://")),
    };
    let Some(authority) = uri.authority() else {
        return Err(refuse("the endpoint URL has no host"));
    };
    Ok(match authority.port_u16() {
        Some(port) if port != default => format!("{}:{port}", authority.host()),
        _ => authority.host().to_owned(),
    })
}

pub fn encode_segment(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

pub fn join(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use sysora_provider::ErrorKind;

    use super::{check_url, encode_segment, host_header, is_loopback_host, join};

    #[test]
    fn the_host_header_carries_a_port_only_when_it_is_not_the_default_of_the_scheme() {
        let cases = [
            (
                "https://bedrock-runtime.us-east-1.amazonaws.com",
                "bedrock-runtime.us-east-1.amazonaws.com",
            ),
            ("https://example.com:443/v1", "example.com"),
            ("https://example.com:8443/v1", "example.com:8443"),
            ("http://example.com:80", "example.com"),
            ("http://127.0.0.1:11434", "127.0.0.1:11434"),
            ("http://[::1]:8080", "[::1]:8080"),
            ("http://[::1]", "[::1]"),
        ];
        for (url, expected) in cases {
            assert_eq!(host_header(url).unwrap(), expected, "{url}");
        }
        for url in ["ftp://example.com", "example.com", "/path", "https://"] {
            assert_eq!(host_header(url).unwrap_err().kind(), ErrorKind::Misconfigured, "{url}");
        }
    }

    #[test]
    fn a_path_segment_keeps_unreserved_characters_and_encodes_the_rest() {
        assert_eq!(encode_segment("claude-3.5_x~y"), "claude-3.5_x~y");
        assert_eq!(encode_segment("a b/c?d#e:f%"), "a%20b%2Fc%3Fd%23e%3Af%25");
        assert_eq!(encode_segment("caf\u{e9}"), "caf%C3%A9");
        assert_eq!(encode_segment(""), "");
        let hostile = encode_segment("../../etc?x=1#y\r\n");
        assert!(!hostile.contains(['/', '?', '#', '\r', '\n']), "{hostile}");
    }

    #[test]
    fn the_usual_endpoints_are_accepted() {
        for url in [
            "https://api.example.com/v1",
            "http://127.0.0.1:11434",
            "http://localhost:8080/v1/",
            "http://[::1]:8080",
            "http://192.0.2.10:8000/v1",
        ] {
            assert!(check_url(url, false).is_ok(), "{url}");
        }
        assert!(check_url("https://api.example.com", true).is_ok());
        assert!(check_url("http://127.0.0.1:8080", true).is_ok());
        assert!(check_url("http://localhost:8080", true).is_ok());
        assert!(check_url("http://[::1]:8080", true).is_ok());
    }

    #[test]
    fn a_credential_never_crosses_the_network_in_clear_text() {
        for url in ["http://192.0.2.10:8000", "http://example.com", "http://10.0.0.5"] {
            let error = check_url(url, true).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Misconfigured, "{url}");
            assert!(error.message().contains("clear text"), "{error}");
            assert!(check_url(url, false).is_ok(), "{url} without a credential");
        }
    }

    #[test]
    fn urls_with_a_password_a_query_or_another_scheme_are_refused_without_echo() {
        for url in [
            "https://user:hunter2-secret@example.com/v1",
            "https://example.com/v1?key=hunter2-secret",
            "https://example.com/v1#hunter2-secret",
            "ftp://example.com/hunter2-secret",
            "not a url hunter2-secret",
            "/relative/hunter2-secret",
        ] {
            let error = check_url(url, false).unwrap_err();
            assert!(!error.to_string().contains("hunter2"), "{url}: {error}");
        }
    }

    #[test]
    fn loopback_detection_covers_names_and_addresses() {
        for host in ["localhost", "LOCALHOST", "127.0.0.1", "127.9.9.9", "::1", "[::1]"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in
            ["example.com", "192.0.2.1", "10.1.1.1", "[2001:db8::1]", "localhost.example.com"]
        {
            assert!(!is_loopback_host(host), "{host}");
        }
    }

    #[test]
    fn joining_keeps_exactly_one_slash() {
        assert_eq!(join("http://h/v1", "chat"), "http://h/v1/chat");
        assert_eq!(join("http://h/v1/", "/chat"), "http://h/v1/chat");
        assert_eq!(join("http://h", "/api/tags"), "http://h/api/tags");
    }
}
