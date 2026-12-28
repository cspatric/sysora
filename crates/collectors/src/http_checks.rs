use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::optional_metric::{HTTP_CHECK_LATENCY_SECONDS, HTTP_CHECK_STATUS, HTTP_CHECK_UP};
use crate::{CollectContext, CollectError, Collector};

pub const MAX_ENDPOINTS: usize = 8;
pub const MAX_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_HEAD_BYTES: usize = 8_192;
const MAX_NAME: usize = 32;

fn default_timeout() -> Duration {
    DEFAULT_TIMEOUT
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpEndpoint {
    pub name: String,
    pub url: String,
    #[serde(with = "sysora_telemetry::duration::text", default = "default_timeout")]
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub timeout: Duration,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpChecksSettings {
    pub endpoints: Vec<HttpEndpoint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) address: SocketAddr,
    pub(crate) host: String,
    pub(crate) path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EndpointError {
    #[error("the name must be 1 to {MAX_NAME} letters, digits, '_' or '-'")]
    Name,
    #[error("the url must start with http:// and has no user information, query or fragment")]
    Scheme,
    #[error("the host must be an IP address or localhost, so that no name lookup is made")]
    Host,
    #[error("the port is not a number")]
    Port,
    #[error("the path must start with / and hold only printable ASCII without spaces")]
    Path,
    #[error("the timeout must be above zero and at most 5 s")]
    Timeout,
    #[error("at most {MAX_ENDPOINTS} endpoints are allowed, and names must be unique")]
    Count,
}

impl HttpEndpoint {
    pub(crate) fn target(&self) -> Result<Target, EndpointError> {
        let name_ok = !self.name.is_empty()
            && self.name.len() <= MAX_NAME
            && self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !name_ok {
            return Err(EndpointError::Name);
        }
        if self.timeout.is_zero() || self.timeout > MAX_TIMEOUT {
            return Err(EndpointError::Timeout);
        }
        let rest = self.url.strip_prefix("http://").ok_or(EndpointError::Scheme)?;
        if rest.contains(['?', '#', '@']) {
            return Err(EndpointError::Scheme);
        }
        let (authority, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
        if !path.chars().all(|c| c.is_ascii_graphic()) {
            return Err(EndpointError::Path);
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => {
                (host, port.parse::<u16>().map_err(|_| EndpointError::Port)?)
            }
            _ => (authority, 80),
        };
        let ip = if host == "localhost" {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            host.trim_matches(['[', ']']).parse().map_err(|_| EndpointError::Host)?
        };
        Ok(Target {
            address: SocketAddr::new(ip, port),
            host: authority.to_owned(),
            path: path.to_owned(),
        })
    }
}

impl HttpChecksSettings {
    pub fn validate(&self) -> Result<(), (usize, EndpointError)> {
        if self.endpoints.len() > MAX_ENDPOINTS {
            return Err((MAX_ENDPOINTS, EndpointError::Count));
        }
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            endpoint.target().map_err(|error| (index, error))?;
            if self.endpoints[..index].iter().any(|other| other.name == endpoint.name) {
                return Err((index, EndpointError::Count));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Outcome {
    Answered { status: u16, seconds: f64 },
    Unreachable,
    Malformed,
}

pub(crate) fn status_line(head: &[u8]) -> Option<u16> {
    let line = head.split(|byte| *byte == b'\n').next()?;
    let text = std::str::from_utf8(line).ok()?.trim_end();
    let mut parts = text.split(' ');
    let version = parts.next()?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return None;
    }
    let code = parts.next()?;
    if code.len() != 3 {
        return None;
    }
    code.parse().ok().filter(|code| (100..600).contains(code))
}

pub(crate) fn probe(target: &Target, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let Ok(mut stream) = TcpStream::connect_timeout(&target.address, timeout) else {
        return Outcome::Unreachable;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: sysora\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        target.path, target.host
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return Outcome::Unreachable;
    }
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    while head.len() < MAX_HEAD_BYTES && !head.contains(&b'\n') {
        if started.elapsed() >= timeout {
            return Outcome::Unreachable;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(length) => head.extend_from_slice(&chunk[..length]),
            Err(_) => return Outcome::Unreachable,
        }
    }
    match status_line(&head) {
        Some(status) => Outcome::Answered { status, seconds: started.elapsed().as_secs_f64() },
        None => Outcome::Malformed,
    }
}

#[derive(Clone, Debug, Default)]
pub struct HttpChecksCollector {
    settings: HttpChecksSettings,
}

impl HttpChecksCollector {
    pub fn new(settings: HttpChecksSettings) -> Self {
        Self { settings }
    }
}

impl Collector for HttpChecksCollector {
    fn name(&self) -> &'static str {
        "http-checks"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        if self.settings.endpoints.is_empty() {
            return Err(CollectError::Unsupported("no endpoint is listed".to_owned()));
        }
        self.settings.validate().map_err(|(index, error)| {
            CollectError::Unsupported(format!("endpoint {index}: {error}"))
        })?;
        let targets: Vec<(&HttpEndpoint, Target)> = self
            .settings
            .endpoints
            .iter()
            .filter_map(|endpoint| Some((endpoint, endpoint.target().ok()?)))
            .collect();
        let outcomes: Vec<Outcome> = thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .map(|(endpoint, target)| scope.spawn(move || probe(target, endpoint.timeout)))
                .collect();
            handles.into_iter().map(|handle| handle.join().unwrap_or(Outcome::Malformed)).collect()
        });
        let mut buffer = SampleBuffer::new(context.at);
        let mut malformed = 0;
        for ((endpoint, _), outcome) in targets.iter().zip(outcomes) {
            let labels = Labels::single("endpoint", endpoint.name.clone());
            match outcome {
                Outcome::Answered { status, seconds } => {
                    buffer.labeled(&HTTP_CHECK_UP, &labels, f64::from(u8::from(status < 400)));
                    buffer.labeled(&HTTP_CHECK_STATUS, &labels, f64::from(status));
                    buffer.labeled(&HTTP_CHECK_LATENCY_SECONDS, &labels, seconds);
                }
                Outcome::Unreachable => buffer.labeled(&HTTP_CHECK_UP, &labels, 0.0),
                Outcome::Malformed => malformed += 1,
            }
        }
        if malformed > 0 {
            let detail = format!("{malformed} endpoints did not answer with an HTTP status line");
            context.notes().degrade(Reason::new(ReasonCode::Malformed, detail));
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use sysora_telemetry::CapabilityState;

    use super::{
        EndpointError, HttpChecksCollector, HttpChecksSettings, HttpEndpoint, Outcome, probe,
        status_line,
    };
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, value_where};

    fn endpoint(name: &str, url: &str) -> HttpEndpoint {
        HttpEndpoint { name: name.to_owned(), url: url.to_owned(), timeout: Duration::from_secs(1) }
    }

    fn server(reply: &'static [u8]) -> (u16, thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = vec![0_u8; 2048];
            let length = stream.read(&mut request).unwrap();
            request.truncate(length);
            stream.write_all(reply).unwrap();
            request
        });
        (port, handle)
    }

    #[test]
    fn status_lines_are_read_strictly() {
        assert_eq!(status_line(b"HTTP/1.1 200 OK\r\nx: y\r\n"), Some(200));
        assert_eq!(status_line(b"HTTP/1.0 503 Busy\r\n"), Some(503));
        for bad in [
            &b"HTTP/2 200 OK\r\n"[..],
            b"HTTP/1.1 20 OK\r\n",
            b"HTTP/1.1 999 X\r\n",
            b"SSH-2.0\r\n",
            b"",
            &[0xff, 0xfe, b'\n'],
        ] {
            assert_eq!(status_line(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn urls_are_checked_before_anything_is_sent() {
        let ok = endpoint("web", "http://127.0.0.1:8080/health").target().unwrap();
        assert_eq!((ok.address.port(), ok.path.as_str()), (8080, "/health"));
        assert_eq!(endpoint("web", "http://localhost/").target().unwrap().address.port(), 80);
        assert!(endpoint("web", "http://[::1]:9000/x").target().is_ok());
        assert_eq!(endpoint("web", "https://127.0.0.1/").target(), Err(EndpointError::Scheme));
        assert_eq!(endpoint("web", "http://user@127.0.0.1/").target(), Err(EndpointError::Scheme));
        assert_eq!(endpoint("web", "http://127.0.0.1/a?b=c").target(), Err(EndpointError::Scheme));
        assert_eq!(endpoint("web", "http://example.com/").target(), Err(EndpointError::Host));
        assert_eq!(endpoint("web", "http://127.0.0.1:x/").target(), Err(EndpointError::Port));
        assert_eq!(endpoint("web", "http://127.0.0.1/a b").target(), Err(EndpointError::Path));
        assert_eq!(endpoint("", "http://127.0.0.1/").target(), Err(EndpointError::Name));
        assert_eq!(endpoint("a b", "http://127.0.0.1/").target(), Err(EndpointError::Name));
        let mut slow = endpoint("web", "http://127.0.0.1/");
        slow.timeout = Duration::from_secs(6);
        assert_eq!(slow.target(), Err(EndpointError::Timeout));
        slow.timeout = Duration::ZERO;
        assert_eq!(slow.target(), Err(EndpointError::Timeout));
    }

    #[test]
    fn at_most_eight_unique_endpoints_are_allowed() {
        let many = HttpChecksSettings {
            endpoints: (0..9).map(|n| endpoint(&format!("e{n}"), "http://127.0.0.1/")).collect(),
        };
        assert!(many.validate().is_err());
        let twice = HttpChecksSettings {
            endpoints: vec![endpoint("a", "http://127.0.0.1/"), endpoint("a", "http://127.0.0.1/")],
        };
        assert_eq!(twice.validate(), Err((1, EndpointError::Count)));
    }

    #[test]
    fn the_settings_are_strict_toml_with_a_default_timeout() {
        let text = "[[endpoints]]\nname = \"web\"\nurl = \"http://127.0.0.1:8080/\"\n";
        let settings: HttpChecksSettings = toml::from_str(text).unwrap();
        assert_eq!(settings.endpoints[0].timeout, Duration::from_secs(1));
        let bad = "[[endpoints]]\nname = \"web\"\nurl = \"http://127.0.0.1/\"\nheaders = []\n";
        assert!(toml::from_str::<HttpChecksSettings>(bad).is_err());
    }

    #[test]
    fn a_probe_sends_one_plain_get_and_reads_only_the_status() {
        let (port, handle) = server(b"HTTP/1.1 204 No Content\r\n\r\n");
        let target = endpoint("web", &format!("http://127.0.0.1:{port}/ready")).target().unwrap();
        let outcome = probe(&target, Duration::from_secs(1));
        assert!(matches!(outcome, Outcome::Answered { status: 204, .. }));
        let request = String::from_utf8(handle.join().unwrap()).unwrap();
        assert!(request.starts_with("GET /ready HTTP/1.1\r\nHost: 127.0.0.1:"));
        assert!(request.contains("Connection: close"));
    }

    #[test]
    fn a_closed_port_is_down_and_garbage_is_malformed() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let target = endpoint("web", &format!("http://127.0.0.1:{closed}/")).target().unwrap();
        assert_eq!(probe(&target, Duration::from_secs(1)), Outcome::Unreachable);
        let (port, handle) = server(b"not http at all\r\n");
        let target = endpoint("web", &format!("http://127.0.0.1:{port}/")).target().unwrap();
        assert_eq!(probe(&target, Duration::from_secs(1)), Outcome::Malformed);
        handle.join().unwrap();
    }

    #[test]
    fn a_server_that_never_answers_is_down_after_the_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = endpoint("web", &format!("http://127.0.0.1:{port}/")).target().unwrap();
        let started = std::time::Instant::now();
        assert_eq!(probe(&target, Duration::from_millis(200)), Outcome::Unreachable);
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(listener);
    }

    #[test]
    fn the_collector_reports_up_status_and_latency_per_endpoint() {
        let (good, first) = server(b"HTTP/1.1 200 OK\r\n\r\n");
        let (bad, second) = server(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let settings = HttpChecksSettings {
            endpoints: vec![
                endpoint("good", &format!("http://127.0.0.1:{good}/")),
                endpoint("bad", &format!("http://127.0.0.1:{bad}/")),
                endpoint("down", &format!("http://127.0.0.1:{closed}/")),
            ],
        };
        let host = FakeHost::new();
        let samples = HttpChecksCollector::new(settings).collect(&host.context(0)).unwrap();
        first.join().unwrap();
        second.join().unwrap();
        assert!((value_where(&samples, "http.check_up", "endpoint", "good") - 1.0).abs() < 1e-9);
        assert!(
            (value_where(&samples, "http.check_status", "endpoint", "good") - 200.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "http.check_up", "endpoint", "bad")).abs() < 1e-9);
        assert!(
            (value_where(&samples, "http.check_status", "endpoint", "bad") - 503.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "http.check_up", "endpoint", "down")).abs() < 1e-9);
        assert_eq!(samples.iter().filter(|s| s.metric.name() == "http.check_status").count(), 2);
        assert!(value_where(&samples, "http.check_latency_seconds", "endpoint", "good") < 1.0);
    }

    #[test]
    fn a_non_http_answer_degrades_the_round_without_a_value() {
        let (port, handle) = server(b"garbage\r\n");
        let settings = HttpChecksSettings {
            endpoints: vec![endpoint("odd", &format!("http://127.0.0.1:{port}/"))],
        };
        let host = FakeHost::new();
        let context = host.context(0);
        let samples = HttpChecksCollector::new(settings).collect(&context).unwrap();
        handle.join().unwrap();
        assert_eq!(samples, Vec::new());
        assert_eq!(degradations(&context).len(), 1);
    }

    #[test]
    fn no_endpoint_or_an_invalid_one_is_unsupported() {
        let host = FakeHost::new();
        let error = HttpChecksCollector::default().collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
        let invalid = HttpChecksSettings { endpoints: vec![endpoint("x", "http://example.com/")] };
        let error = HttpChecksCollector::new(invalid).collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }
}
