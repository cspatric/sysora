use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use sysora_transport::ClientStream;

use crate::error::SdkError;
use crate::limits::Limits;

const READ_CHUNK: usize = 8192;
const MAX_HEADERS: usize = 100;
const ERROR_MESSAGE_CHARS: usize = 200;

pub(crate) trait Timed {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

impl Timed for UnixStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        UnixStream::set_read_timeout(self, timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        UnixStream::set_write_timeout(self, timeout)
    }
}

impl Timed for ClientStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_write_timeout(timeout)
    }
}

#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
struct Head {
    status: u16,
    length: Option<usize>,
}

fn protocol(message: &str) -> SdkError {
    SdkError::Protocol(message.to_owned())
}

fn visible_ascii(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| (0x21..=0x7E).contains(&byte))
}

fn request_bytes(target: &str, authority: &str) -> Result<Vec<u8>, SdkError> {
    if !target.starts_with('/') || !visible_ascii(target) || !visible_ascii(authority) {
        return Err(SdkError::Config(
            "the request target or host name is not plain ASCII".to_owned(),
        ));
    }
    Ok(format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    )
    .into_bytes())
}

fn remaining(deadline: Instant, phase: &'static str) -> Result<Duration, SdkError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(SdkError::Timeout(phase)) } else { Ok(left) }
}

fn send<S: Write + Timed>(
    stream: &mut S,
    request: &[u8],
    deadline: Instant,
) -> Result<(), SdkError> {
    stream.set_write_timeout(Some(remaining(deadline, "request")?)).map_err(SdkError::Io)?;
    stream
        .write_all(request)
        .and_then(|()| stream.flush())
        .map_err(|error| SdkError::from_read(error, "request"))
}

fn read_some<S: Read + Timed>(
    stream: &mut S,
    buffer: &mut [u8],
    deadline: Instant,
    phase: &'static str,
) -> Result<usize, SdkError> {
    loop {
        stream.set_read_timeout(Some(remaining(deadline, phase)?)).map_err(SdkError::Io)?;
        match stream.read(buffer) {
            Ok(read) => return Ok(read),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(SdkError::from_read(error, phase)),
        }
    }
}

fn read_head<S: Read + Timed>(
    stream: &mut S,
    max_head_bytes: usize,
    deadline: Instant,
) -> Result<(Vec<u8>, Vec<u8>), SdkError> {
    let mut data: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            if end + 4 > max_head_bytes {
                return Err(SdkError::TooLarge { limit: max_head_bytes });
            }
            let rest = data.split_off(end + 4);
            data.truncate(end);
            return Ok((data, rest));
        }
        if data.len() >= max_head_bytes {
            return Err(SdkError::TooLarge { limit: max_head_bytes });
        }
        let read = read_some(stream, &mut chunk, deadline, "request")?;
        if read == 0 {
            return Err(protocol("the connection closed before the end of the response head"));
        }
        data.extend_from_slice(&chunk[..read]);
    }
}

fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn parse_length(value: &str) -> Result<usize, SdkError> {
    let value = value.trim_matches([' ', '\t']);
    if value.is_empty() || value.len() > 19 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(protocol("the Content-Length is not a plain number"));
    }
    value.parse().map_err(|_| protocol("the Content-Length is not a plain number"))
}

fn parse_head(head: &[u8]) -> Result<Head, SdkError> {
    let text = std::str::from_utf8(head).map_err(|_| protocol("the response head is not text"))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    let code = parts.next().unwrap_or_default();
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(protocol("the status line does not name HTTP/1.0 or HTTP/1.1"));
    }
    if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(protocol("the status code is not three digits"));
    }
    let status: u16 = code.parse().map_err(|_| protocol("the status code is not three digits"))?;
    let mut length = None;
    for (count, line) in lines.enumerate() {
        if count >= MAX_HEADERS {
            return Err(protocol("the response has too many headers"));
        }
        if line.starts_with([' ', '\t']) {
            return Err(protocol("a folded header line is not accepted"));
        }
        let (name, value) =
            line.split_once(':').ok_or_else(|| protocol("a header line has no colon"))?;
        if !is_token(name) {
            return Err(protocol("a header name is not a token"));
        }
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "content-length" => {
                if length.is_some() {
                    return Err(protocol("the response repeats Content-Length"));
                }
                length = Some(parse_length(value)?);
            }
            "transfer-encoding" => return Err(protocol("a transfer encoding is not supported")),
            "content-encoding" if !value.trim().eq_ignore_ascii_case("identity") => {
                return Err(protocol("a content encoding is not supported"));
            }
            _ => {}
        }
    }
    Ok(Head { status, length })
}

fn read_body<S: Read + Timed>(
    stream: &mut S,
    length: usize,
    mut body: Vec<u8>,
    deadline: Instant,
) -> Result<Vec<u8>, SdkError> {
    body.truncate(length);
    let mut chunk = [0_u8; READ_CHUNK];
    while body.len() < length {
        let want = (length - body.len()).min(READ_CHUNK);
        let read = read_some(stream, &mut chunk[..want], deadline, "body")?;
        if read == 0 {
            return Err(protocol("the body is shorter than its Content-Length"));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Ok(body)
}

pub(crate) fn get<S: Read + Write + Timed>(
    stream: &mut S,
    target: &str,
    authority: &str,
    limits: &Limits,
) -> Result<Reply, SdkError> {
    let request = request_bytes(target, authority)?;
    let head_deadline = Instant::now() + limits.request_timeout;
    send(stream, &request, head_deadline)?;
    let (head, rest) = read_head(stream, limits.max_head_bytes, head_deadline)?;
    let head = parse_head(&head)?;
    if (300..400).contains(&head.status) {
        return Err(SdkError::Redirect { status: head.status });
    }
    if head.status < 200 {
        return Err(protocol("an interim response is not supported"));
    }
    let length = head.length.ok_or_else(|| protocol("the reply has no Content-Length"))?;
    if length > limits.max_body_bytes {
        return Err(SdkError::TooLarge { limit: limits.max_body_bytes });
    }
    let body = read_body(stream, length, rest, Instant::now() + limits.body_timeout)?;
    Ok(Reply { status: head.status, body })
}

pub(crate) fn error_message(body: &[u8]) -> String {
    let text = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("error").and_then(|error| error.as_str().map(str::to_owned)))
        .unwrap_or_default();
    text.chars().filter(|character| !character.is_control()).take(ERROR_MESSAGE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::{Head, error_message, parse_head, request_bytes};

    fn head(text: &str) -> Result<Head, crate::SdkError> {
        parse_head(text.as_bytes())
    }

    #[test]
    fn a_plain_reply_head_is_read() {
        assert_eq!(
            head("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 12\r\nConnection: close")
                .unwrap(),
            Head { status: 200, length: Some(12) }
        );
        assert_eq!(head("HTTP/1.0 404 Not Found\r\ncontent-length:0").unwrap().status, 404);
        assert_eq!(head("HTTP/1.1 204 No Content").unwrap().length, None);
    }

    #[test]
    fn heads_a_hostile_server_could_send_are_refused() {
        let many = format!("HTTP/1.1 200 OK{}", "\r\nX-A: b".repeat(101));
        for text in [
            "",
            "garbage",
            "HTTP/2 200 OK",
            "HTTP/1.1 20 OK",
            "HTTP/1.1 2000 OK",
            "HTTP/1.1 abc OK",
            "HTTP/1.1 200 OK\r\nContent-Length: -1",
            "HTTP/1.1 200 OK\r\nContent-Length: 1e3",
            "HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999",
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip",
            "HTTP/1.1 200 OK\r\nno colon here",
            "HTTP/1.1 200 OK\r\n bad: folded",
            "HTTP/1.1 200 OK\r\nbad name: x",
            many.as_str(),
        ] {
            assert!(head(text).is_err(), "{text:?}");
        }
        assert!(parse_head(b"HTTP/1.1 200 OK\r\nX: \xFF\xFE").is_err());
    }

    #[test]
    fn a_request_cannot_be_forged_through_the_target_or_the_host() {
        assert!(request_bytes("/v1/hosts?tenant=acme", "sysora-hub").is_ok());
        for target in ["v1/hosts", "/a b", "/a\r\nX: y", "/a\nb", "", "/é"] {
            assert!(request_bytes(target, "hub").is_err(), "{target:?}");
        }
        for authority in ["", "hub\r\nX: y", "a b", "hub\n"] {
            assert!(request_bytes("/v1/hosts", authority).is_err(), "{authority:?}");
        }
    }

    #[test]
    fn an_error_message_is_cut_and_loses_control_characters() {
        let body = format!("{{\"error\":\"{}\\u001b[31m{}\"}}", "a".repeat(150), "b".repeat(500));
        let message = error_message(body.as_bytes());
        assert_eq!(message.chars().count(), 200);
        assert!(!message.contains('\u{1b}'));
        assert_eq!(error_message(b"not json"), "");
        assert_eq!(error_message(br#"{"error": 5}"#), "");
    }
}
