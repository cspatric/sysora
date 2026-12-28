use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::error::McpError;

pub const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct HttpLimits {
    pub max_body_bytes: usize,
    pub timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

fn transport(message: impl Into<String>) -> McpError {
    McpError::Transport(message.into())
}

fn read_line(reader: &mut BufReader<TcpStream>, budget: &mut usize) -> Result<String, McpError> {
    let mut line = Vec::new();
    let read = reader
        .by_ref()
        .take(*budget as u64 + 1)
        .read_until(b'\n', &mut line)
        .map_err(|error| transport(error.to_string()))?;
    if read == 0 {
        return Err(McpError::Closed);
    }
    if read > *budget {
        return Err(transport("the header section is too large"));
    }
    *budget -= read;
    if !line.ends_with(b"\n") {
        return Err(transport("a header line was cut off"));
    }
    let text = String::from_utf8(line).map_err(|_| transport("a header is not valid UTF-8"))?;
    Ok(text.trim_end_matches(['\r', '\n']).to_owned())
}

fn read_head(
    reader: &mut BufReader<TcpStream>,
) -> Result<(String, BTreeMap<String, String>), McpError> {
    let mut budget = MAX_HEAD_BYTES;
    let first = read_line(reader, &mut budget)?;
    let mut headers = BTreeMap::new();
    loop {
        let line = read_line(reader, &mut budget)?;
        if line.is_empty() {
            break;
        }
        let (name, value) =
            line.split_once(':').ok_or_else(|| transport("a header has no colon"))?;
        if name.is_empty() || name.contains(' ') || headers.len() >= MAX_HEADERS {
            return Err(transport("a header is not acceptable"));
        }
        if headers.insert(name.to_ascii_lowercase(), value.trim().to_owned()).is_some() {
            return Err(transport("a header is repeated"));
        }
    }
    Ok((first, headers))
}

fn read_exact_bounded(
    reader: &mut BufReader<TcpStream>,
    length: usize,
) -> Result<Vec<u8>, McpError> {
    let mut body = Vec::with_capacity(length.min(64 * 1024));
    reader
        .by_ref()
        .take(length as u64)
        .read_to_end(&mut body)
        .map_err(|error| transport(error.to_string()))?;
    if body.len() != length {
        return Err(McpError::Closed);
    }
    Ok(body)
}

fn read_chunked(reader: &mut BufReader<TcpStream>, limit: usize) -> Result<Vec<u8>, McpError> {
    let mut body = Vec::new();
    loop {
        let mut budget = 64;
        let size_line = read_line(reader, &mut budget)?;
        let size_text = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| transport("a chunk size is invalid"))?;
        if size == 0 {
            let mut trailer_budget = MAX_HEAD_BYTES;
            while !read_line(reader, &mut trailer_budget)?.is_empty() {}
            return Ok(body);
        }
        if body.len().saturating_add(size) > limit {
            return Err(McpError::MessageTooLarge { size: body.len().saturating_add(size), limit });
        }
        body.extend(read_exact_bounded(reader, size)?);
        let mut end = 4;
        if !read_line(reader, &mut end)?.is_empty() {
            return Err(transport("a chunk is not terminated"));
        }
    }
}

fn parse_length(
    headers: &BTreeMap<String, String>,
    limit: usize,
) -> Result<Option<usize>, McpError> {
    let Some(value) = headers.get("content-length") else {
        return Ok(None);
    };
    let length: usize = value.parse().map_err(|_| transport("the content length is invalid"))?;
    if length > limit {
        return Err(McpError::MessageTooLarge { size: length, limit });
    }
    Ok(Some(length))
}

pub fn post(
    host: &str,
    port: u16,
    path: &str,
    extra_headers: &[(String, String)],
    body: &[u8],
    limits: &HttpLimits,
) -> Result<HttpResponse, McpError> {
    let started = Instant::now();
    let address = (host, port)
        .to_socket_addrs()
        .map_err(|error| transport(format!("cannot resolve {host}: {error}")))?
        .next()
        .ok_or_else(|| transport("no address found"))?;
    let mut stream = TcpStream::connect_timeout(&address, limits.timeout)
        .map_err(|error| transport(format!("cannot connect: {error}")))?;
    stream.set_read_timeout(Some(limits.timeout)).map_err(|error| transport(error.to_string()))?;
    stream.set_write_timeout(Some(limits.timeout)).map_err(|error| transport(error.to_string()))?;
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra_headers {
        if name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n']) {
            return Err(transport("a header contains a line break"));
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .map_err(|error| transport(error.to_string()))?;
    let mut reader = BufReader::new(stream);
    let (status_line, headers) = read_head(&mut reader)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| transport("the status line is invalid"))?;
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        read_chunked(&mut reader, limits.max_body_bytes)?
    } else if let Some(length) = parse_length(&headers, limits.max_body_bytes)? {
        read_exact_bounded(&mut reader, length)?
    } else {
        let mut data = Vec::new();
        reader
            .by_ref()
            .take(limits.max_body_bytes as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|error| transport(error.to_string()))?;
        if data.len() > limits.max_body_bytes {
            return Err(McpError::MessageTooLarge {
                size: data.len(),
                limit: limits.max_body_bytes,
            });
        }
        data
    };
    if started.elapsed() > limits.timeout.saturating_mul(2) {
        return Err(McpError::Timeout(limits.timeout.as_secs()));
    }
    Ok(HttpResponse { status, headers, body })
}

pub fn read_request(
    stream: TcpStream,
    limits: &HttpLimits,
) -> Result<(HttpRequest, TcpStream), McpError> {
    stream.set_read_timeout(Some(limits.timeout)).map_err(|error| transport(error.to_string()))?;
    stream.set_write_timeout(Some(limits.timeout)).map_err(|error| transport(error.to_string()))?;
    let mut reader = BufReader::new(stream);
    let (line, headers) = read_head(&mut reader)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(path), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(transport("the request line is invalid"));
    };
    if !version.starts_with("HTTP/1.") || !path.starts_with('/') {
        return Err(transport("the request line is invalid"));
    }
    if headers.contains_key("transfer-encoding") {
        return Err(transport("chunked requests are not supported"));
    }
    let length = parse_length(&headers, limits.max_body_bytes)?.unwrap_or(0);
    let body = read_exact_bounded(&mut reader, length)?;
    let request = HttpRequest { method: method.to_owned(), path: path.to_owned(), headers, body };
    Ok((request, reader.into_inner()))
}

pub fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> Result<(), McpError> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .and_then(|()| stream.flush())
        .map_err(|error| transport(error.to_string()))
}

pub fn sse_messages(body: &[u8]) -> Vec<Vec<u8>> {
    let text = String::from_utf8_lossy(body);
    let mut events = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            if !current.is_empty() {
                events.push(current.join("\n").into_bytes());
                current.clear();
            }
        } else if let Some(data) = line.strip_prefix("data:") {
            current.push(data.strip_prefix(' ').unwrap_or(data));
        }
    }
    if !current.is_empty() {
        events.push(current.join("\n").into_bytes());
    }
    events
}

#[cfg(test)]
mod tests {
    use super::sse_messages;

    #[test]
    fn server_sent_events_are_split_into_data_payloads() {
        let body = b"event: message\ndata: {\"a\":1}\n\ndata: {\"b\":\ndata: 2}\n\n: comment\n\ndata: last";
        let events = sse_messages(body);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], b"{\"a\":1}");
        assert_eq!(events[1], b"{\"b\":\n2}");
        assert_eq!(events[2], b"last");
    }
}
