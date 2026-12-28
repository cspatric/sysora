use std::fmt::Write as _;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use sysora_protocol::Limits;
use sysora_transport::{ALPN_HTTP, ClientSettings, Fingerprint, Identity, open_stream};

use crate::error::HubError;

pub(crate) const MAX_HEAD_BYTES: usize = 16 * 1024;
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024;
pub(crate) const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}

fn decode_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let pair = text.get(index + 1..index + 3)?;
                out.push(u8::from_str_radix(pair, 16).ok()?);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn encode_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn parse_head(head: &[u8]) -> Result<(Request, usize), HubError> {
    let text = std::str::from_utf8(head)
        .map_err(|_| HubError::Request("the request head is not text".to_owned()))?;
    let mut lines = text.split("\r\n");
    let line = lines.next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HubError::Request("malformed request line".to_owned()));
    };
    if !matches!(method, "GET" | "POST") || !version.starts_with("HTTP/1.") {
        return Err(HubError::Request("unsupported method or version".to_owned()));
    }
    let (path, query_text) = target.split_once('?').unwrap_or((target, ""));
    if !path.starts_with('/') {
        return Err(HubError::Request("the path must start with a slash".to_owned()));
    }
    let mut query = Vec::new();
    for pair in query_text.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(key), Some(value)) = (decode_component(key), decode_component(value)) else {
            return Err(HubError::Request("malformed query".to_owned()));
        };
        query.push((key, value));
    }
    let mut length = 0_usize;
    for header in lines.filter(|line| !line.is_empty()) {
        let Some((name, value)) = header.split_once(':') else {
            return Err(HubError::Request("malformed header".to_owned()));
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value
                .trim()
                .parse()
                .map_err(|_| HubError::Request("malformed content length".to_owned()))?;
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(HubError::Request("transfer encodings are not supported".to_owned()));
        }
    }
    if length > MAX_BODY_BYTES {
        return Err(HubError::Request("the body is too large".to_owned()));
    }
    Ok((
        Request { method: method.to_owned(), path: path.to_owned(), query, body: Vec::new() },
        length,
    ))
}

pub(crate) fn read_request(stream: &mut impl Read) -> Result<Request, HubError> {
    let mut data = Vec::with_capacity(512);
    let mut chunk = [0_u8; 1024];
    let end = loop {
        if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }
        if data.len() > MAX_HEAD_BYTES {
            return Err(HubError::Request("the request head is too large".to_owned()));
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(HubError::Request("the connection closed early".to_owned()));
        }
        data.extend_from_slice(&chunk[..read]);
    };
    let (mut request, length) = parse_head(&data[..end])?;
    let mut body = data[end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(HubError::Request("the body is incomplete".to_owned()));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    request.body = body;
    Ok(request)
}

pub(crate) fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    }
}

pub(crate) fn write_response(
    stream: &mut impl Write,
    status: u16,
    body: &Value,
) -> std::io::Result<()> {
    let text = body.to_string();
    write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        reason(status),
        text.len()
    )?;
    stream.flush()
}

pub fn request_unix(
    socket: &Path,
    method: &str,
    target: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(u16, Value), HubError> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let payload = body.map(Value::to_string).unwrap_or_default();
    write!(
        stream,
        "{method} {target} HTTP/1.1\r\nHost: sysora-hub\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )?;
    let mut response = Vec::new();
    let mut limited = stream.take(MAX_RESPONSE_BYTES as u64);
    limited.read_to_end(&mut response)?;
    parse_response(&response)
}

pub fn request_remote(
    identity: &Identity,
    address: &str,
    server_name: &str,
    target: &str,
    timeout: Duration,
) -> Result<(u16, Value), HubError> {
    let pin = Fingerprint::from_hex(&identity.info().hub_pin)
        .map_err(|error| HubError::Config(format!("the Hub pin in the identity: {error}")))?;
    let settings = ClientSettings {
        address: address.to_owned(),
        server_name: server_name.to_owned(),
        pin,
        connect_timeout: timeout,
        io_timeout: timeout,
        limits: Limits::default(),
    };
    let mut stream = open_stream(&settings, Some(identity), ALPN_HTTP)?;
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: {server_name}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()?;
    let mut response = Vec::new();
    let mut limited = (&mut stream).take(MAX_RESPONSE_BYTES as u64);
    let outcome = limited.read_to_end(&mut response);
    match outcome {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof && !response.is_empty() => {
        }
        Err(error) => return Err(error.into()),
    }
    parse_response(&response)
}

fn parse_response(response: &[u8]) -> Result<(u16, Value), HubError> {
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| HubError::Request("the Hub sent an incomplete response".to_owned()))?;
    let head = std::str::from_utf8(&response[..split])
        .map_err(|_| HubError::Request("the Hub sent a non-text response head".to_owned()))?;
    let status: u16 = head
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| HubError::Request("the Hub sent an invalid status line".to_owned()))?;
    let value = serde_json::from_slice(&response[split + 4..])
        .map_err(|error| HubError::Request(format!("the Hub sent invalid JSON: {error}")))?;
    Ok((status, value))
}

#[cfg(test)]
mod tests {
    use super::{decode_component, encode_component, parse_head, read_request};

    #[test]
    fn a_get_with_a_query_parses() {
        let (request, length) =
            parse_head(b"GET /v1/hosts?tenant=acme&open=1 HTTP/1.1\r\nHost: x").unwrap();
        assert_eq!(request.path, "/v1/hosts");
        assert_eq!(request.param("tenant"), Some("acme"));
        assert_eq!(request.param("open"), Some("1"));
        assert_eq!(length, 0);
    }

    #[test]
    fn percent_encoding_round_trips() {
        for text in ["plain", "a b", "é/ü?&=%", "tenant-1.x_y"] {
            assert_eq!(decode_component(&encode_component(text)).unwrap(), text);
        }
        assert!(decode_component("%zz").is_none());
        assert!(decode_component("%4").is_none());
    }

    #[test]
    fn malformed_requests_are_rejected() {
        for head in [
            &b"BREW /pot HTTP/1.1"[..],
            b"GET / HTTP/2.0",
            b"GET nopath HTTP/1.1",
            b"GET / HTTP/1.1\r\nbroken header",
            b"GET / HTTP/1.1\r\nContent-Length: nan",
            b"GET / HTTP/1.1\r\nContent-Length: 999999",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked",
            b"GET /?a=%zz HTTP/1.1",
            b"GET",
        ] {
            assert!(parse_head(head).is_err(), "{}", String::from_utf8_lossy(head));
        }
    }

    #[test]
    fn a_body_is_read_to_its_length() {
        let mut input: &[u8] = b"POST /v1/revoke HTTP/1.1\r\nContent-Length: 5\r\n\r\nhelloEXTRA";
        let request = read_request(&mut input).unwrap();
        assert_eq!(request.body, b"hello");
    }

    #[test]
    fn an_oversized_head_is_refused() {
        let mut input = vec![b'a'; 40_000];
        let mut reader: &[u8] = &mut input;
        assert!(read_request(&mut reader).is_err());
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state = 99_u64;
        for _ in 0..3000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let length = usize::try_from(state % 120).unwrap();
            let bytes: Vec<u8> = (0..length)
                .map(|index| u8::try_from((state >> (index % 7 * 8)) & 0xFF).unwrap())
                .collect();
            let _ = parse_head(&bytes);
        }
    }
}
