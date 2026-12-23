use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::style::csp;
use crate::text::decode_component;

pub(crate) const MAX_TARGET_BYTES: usize = 2048;
const MAX_HEADERS: usize = 64;
const MAX_QUERY_PAIRS: usize = 8;
const READ_CHUNK: usize = 2048;

#[derive(Debug)]
pub(crate) enum Conn {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl Conn {
    pub(crate) fn peer_ip(&self) -> Option<IpAddr> {
        match self {
            Self::Tcp(stream) => stream.peer_addr().ok().map(|address| address.ip()),
            Self::Unix(_) => None,
        }
    }

    pub(crate) fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_read_timeout(timeout),
            Self::Unix(stream) => stream.set_read_timeout(timeout),
        }
    }

    pub(crate) fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.set_write_timeout(timeout),
            Self::Unix(stream) => stream.set_write_timeout(timeout),
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.read(buffer),
            Self::Unix(stream) => stream.read(buffer),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => stream.write(buffer),
            Self::Unix(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.flush(),
            Self::Unix(stream) => stream.flush(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) path: String,
    pub(crate) query: Vec<(String, String)>,
    pub(crate) host: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    BadRequest,
    MethodNotAllowed,
    UriTooLong,
    HeadTooLarge,
    Version,
    Timeout,
    Closed,
}

impl Refusal {
    pub(crate) fn status(self) -> u16 {
        match self {
            Self::BadRequest | Self::Closed => 400,
            Self::MethodNotAllowed => 405,
            Self::UriTooLong => 414,
            Self::HeadTooLarge => 431,
            Self::Version => 505,
            Self::Timeout => 408,
        }
    }
}

fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn visible_ascii(text: &str) -> bool {
    text.bytes().all(|byte| (0x21..=0x7E).contains(&byte))
}

pub(crate) fn read_head(
    conn: &mut Conn,
    max_bytes: usize,
    deadline: Instant,
) -> Result<Vec<u8>, Refusal> {
    let mut data: Vec<u8> = Vec::with_capacity(512);
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            if end + 4 > max_bytes {
                return Err(Refusal::HeadTooLarge);
            }
            data.truncate(end);
            return Ok(data);
        }
        if data.len() >= max_bytes {
            return Err(Refusal::HeadTooLarge);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Refusal::Timeout);
        }
        if conn.set_read_timeout(Some(left)).is_err() {
            return Err(Refusal::Closed);
        }
        match conn.read(&mut chunk) {
            Ok(0) if data.is_empty() => return Err(Refusal::Closed),
            Ok(0) => return Err(Refusal::BadRequest),
            Ok(count) => data.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error)
                if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
            {
                return Err(Refusal::Timeout);
            }
            Err(_) => return Err(Refusal::Closed),
        }
    }
}

fn parse_query(raw: &str) -> Result<Vec<(String, String)>, Refusal> {
    let mut pairs = Vec::new();
    for part in raw.split('&').filter(|part| !part.is_empty()) {
        if pairs.len() >= MAX_QUERY_PAIRS {
            return Err(Refusal::BadRequest);
        }
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let key = decode_component(key).ok_or(Refusal::BadRequest)?;
        let value = decode_component(value).ok_or(Refusal::BadRequest)?;
        pairs.push((key, value));
    }
    Ok(pairs)
}

pub(crate) fn parse_head(head: &[u8]) -> Result<Request, Refusal> {
    let text = std::str::from_utf8(head).map_err(|_| Refusal::BadRequest)?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::BadRequest);
    };
    if !is_token(method) {
        return Err(Refusal::BadRequest);
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(Refusal::Version);
    }
    if target.len() > MAX_TARGET_BYTES {
        return Err(Refusal::UriTooLong);
    }
    if !target.starts_with('/') || !visible_ascii(target) || target.contains('#') {
        return Err(Refusal::BadRequest);
    }
    let mut host: Option<String> = None;
    for (count, line) in lines.enumerate() {
        if count >= MAX_HEADERS || line.starts_with([' ', '\t']) {
            return Err(Refusal::BadRequest);
        }
        let (name, value) = line.split_once(':').ok_or(Refusal::BadRequest)?;
        if !is_token(name) {
            return Err(Refusal::BadRequest);
        }
        let value = value.trim_matches([' ', '\t']);
        match name.to_ascii_lowercase().as_str() {
            "host" => {
                if host.is_some() || !visible_ascii(value) {
                    return Err(Refusal::BadRequest);
                }
                host = Some(value.to_owned());
            }
            "content-length" if value != "0" => return Err(Refusal::BadRequest),
            "transfer-encoding" => return Err(Refusal::BadRequest),
            _ => {}
        }
    }
    if method != "GET" {
        return Err(Refusal::MethodNotAllowed);
    }
    if version == "HTTP/1.1" && host.is_none() {
        return Err(Refusal::BadRequest);
    }
    let (path, raw_query) = target.split_once('?').unwrap_or((target, ""));
    Ok(Request { path: path.to_owned(), query: parse_query(raw_query)?, host })
}

pub(crate) fn host_allowed(host: &str, bound: SocketAddr) -> bool {
    let Some((name, port)) = host.rsplit_once(':') else {
        return false;
    };
    if port != bound.port().to_string() {
        return false;
    }
    let name = name.to_ascii_lowercase();
    name == "localhost"
        || name == "127.0.0.1"
        || name == "[::1]"
        || name == bound.ip().to_string()
        || name == format!("[{}]", bound.ip())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Html,
    Text,
}

#[derive(Debug)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) kind: Kind,
    pub(crate) body: Vec<u8>,
    pub(crate) timing: Option<String>,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        414 => "URI Too Long",
        421 => "Misdirected Request",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Internal Server Error",
    }
}

pub(crate) fn render_head(response: &Response) -> String {
    let content_type = match response.kind {
        Kind::Html => "text/html; charset=utf-8",
        Kind::Text => "text/plain; charset=utf-8",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\nX-Frame-Options: DENY\r\nPermissions-Policy: camera=(), microphone=(), geolocation=()\r\n",
        response.status,
        reason(response.status),
        response.body.len(),
        csp(),
    );
    if response.status == 405 {
        head.push_str("Allow: GET\r\n");
    }
    if let Some(timing) = &response.timing {
        head.push_str("Server-Timing: ");
        head.push_str(timing);
        head.push_str("\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    head
}

pub(crate) fn write_response(
    conn: &mut Conn,
    response: &Response,
    timeout: Duration,
) -> io::Result<()> {
    conn.set_write_timeout(Some(timeout))?;
    conn.write_all(render_head(response).as_bytes())?;
    conn.write_all(&response.body)?;
    conn.flush()
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::{Kind, MAX_TARGET_BYTES, Refusal, Response, host_allowed, parse_head, render_head};

    fn get(target: &str) -> Vec<u8> {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:8787\r\nAccept: text/html").into_bytes()
    }

    #[test]
    fn a_plain_get_is_parsed_with_its_path_and_decoded_query() {
        let request = parse_head(&get("/incidents?host=h%201&state=open&empty&x=")).unwrap();
        assert_eq!(request.path, "/incidents");
        assert_eq!(
            request.query,
            [
                ("host".to_owned(), "h 1".to_owned()),
                ("state".to_owned(), "open".to_owned()),
                ("empty".to_owned(), String::new()),
                ("x".to_owned(), String::new())
            ]
        );
        assert_eq!(request.host.as_deref(), Some("127.0.0.1:8787"));
        assert!(parse_head(b"GET / HTTP/1.0").is_ok());
    }

    #[test]
    fn everything_but_a_plain_get_is_refused_with_its_own_status() {
        let long = format!("/{}", "a".repeat(MAX_TARGET_BYTES));
        let cases: Vec<(Vec<u8>, Refusal)> = vec![
            (b"POST / HTTP/1.1\r\nHost: h".to_vec(), Refusal::MethodNotAllowed),
            (b"DELETE /hosts/x HTTP/1.1\r\nHost: h".to_vec(), Refusal::MethodNotAllowed),
            (b"HEAD / HTTP/1.1\r\nHost: h".to_vec(), Refusal::MethodNotAllowed),
            (b"GET / HTTP/2\r\nHost: h".to_vec(), Refusal::Version),
            (b"GET / HTTP/0.9\r\nHost: h".to_vec(), Refusal::Version),
            (get(&long), Refusal::UriTooLong),
            (b"GET / HTTP/1.1".to_vec(), Refusal::BadRequest),
            (b"GET /".to_vec(), Refusal::BadRequest),
            (b"GET  / HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET / HTTP/1.1 extra\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET http://h/ HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET * HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET /a#frag HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET /a\x00b HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET /\xff HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET / HTTP/1.1\r\nHost: a\r\nHost: b".to_vec(), Refusal::BadRequest),
            (b"GET / HTTP/1.1\r\nHost: h\r\nContent-Length: 5".to_vec(), Refusal::BadRequest),
            (
                b"GET / HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked".to_vec(),
                Refusal::BadRequest,
            ),
            (b"GET / HTTP/1.1\r\nHost: h\r\n folded: x".to_vec(), Refusal::BadRequest),
            (b"GET / HTTP/1.1\r\nHost: h\r\nbad name: x".to_vec(), Refusal::BadRequest),
            (b"GET / HTTP/1.1\r\nHost: h\r\nno colon".to_vec(), Refusal::BadRequest),
            (b"GET /?a=%zz HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (b"GET /?a=%00 HTTP/1.1\r\nHost: h".to_vec(), Refusal::BadRequest),
            (
                b"GET /?a=1&b=2&c=3&d=4&e=5&f=6&g=7&h=8&i=9 HTTP/1.1\r\nHost: h".to_vec(),
                Refusal::BadRequest,
            ),
            (b"GET / HTTP/1.1\r\nHost: h\x01".to_vec(), Refusal::BadRequest),
        ];
        for (head, expected) in cases {
            assert_eq!(parse_head(&head), Err(expected), "{}", String::from_utf8_lossy(&head));
        }
        assert_eq!(Refusal::MethodNotAllowed.status(), 405);
        assert_eq!(Refusal::UriTooLong.status(), 414);
        assert_eq!(Refusal::HeadTooLarge.status(), 431);
        assert_eq!(Refusal::Version.status(), 505);
        assert_eq!(Refusal::Timeout.status(), 408);
    }

    #[test]
    fn a_request_with_a_foreign_host_name_is_not_for_this_console() {
        let bound: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        for host in ["127.0.0.1:8787", "localhost:8787", "LocalHost:8787", "[::1]:8787"] {
            assert!(host_allowed(host, bound), "{host}");
        }
        for host in [
            "evil.example:8787",
            "127.0.0.1:8788",
            "127.0.0.1",
            "localhost",
            "evil.example",
            "127.0.0.1.evil.example:8787",
            "192.0.2.1:8787",
            "",
        ] {
            assert!(!host_allowed(host, bound), "{host}");
        }
    }

    #[test]
    fn every_response_carries_the_security_headers_and_no_cookie() {
        for (status, kind) in
            [(200, Kind::Html), (404, Kind::Html), (405, Kind::Html), (200, Kind::Text)]
        {
            let head = render_head(&Response { status, kind, body: vec![0; 7], timing: None });
            assert!(head.contains("Content-Length: 7\r\n"));
            assert!(
                head.contains("Content-Security-Policy: default-src 'none'; style-src 'sha256-")
            );
            assert!(head.contains("X-Content-Type-Options: nosniff\r\n"));
            assert!(head.contains("Referrer-Policy: no-referrer\r\n"));
            assert!(head.contains("Cache-Control: no-store\r\n"));
            assert!(head.contains("X-Frame-Options: DENY\r\n"));
            assert!(head.contains("Connection: close\r\n"));
            assert!(head.ends_with("\r\n\r\n"));
            assert!(!head.to_ascii_lowercase().contains("set-cookie"));
            assert!(!head.contains("Access-Control-Allow"));
            assert_eq!(head.contains("Allow: GET\r\n"), status == 405);
        }
    }
}
