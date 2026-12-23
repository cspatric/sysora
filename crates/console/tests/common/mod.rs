#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn has(&self, text: &str) -> bool {
        self.body.contains(text)
    }
}

pub fn parse_reply(raw: &[u8]) -> Reply {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("no head in {:?}", String::from_utf8_lossy(raw)));
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let body = String::from_utf8_lossy(&raw[split + 4..]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap();
    let status = status_line.split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines
        .map(|line| {
            let (name, value) = line.split_once(':').unwrap();
            (name.trim().to_owned(), value.trim().to_owned())
        })
        .collect();
    Reply { status, headers, body }
}

fn exchange(mut stream: impl Read + Write, raw: &[u8]) -> Reply {
    let _ = stream.write_all(raw);
    let mut data = Vec::new();
    let mut chunk = [0_u8; 16384];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(count) => data.extend_from_slice(&chunk[..count]),
        }
    }
    parse_reply(&data)
}

pub fn send_tcp(address: SocketAddr, raw: &[u8]) -> Reply {
    let stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    exchange(stream, raw)
}

pub fn get_tcp(address: SocketAddr, path: &str) -> Reply {
    let raw = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nAccept: text/html\r\n\r\n");
    send_tcp(address, raw.as_bytes())
}

pub fn send_unix(path: &Path, raw: &[u8]) -> Reply {
    let stream = UnixStream::connect(path).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    exchange(stream, raw)
}

pub fn get_unix(path: &Path, target: &str) -> Reply {
    let raw = format!("GET {target} HTTP/1.1\r\nHost: console\r\nAccept: text/html\r\n\r\n");
    send_unix(path, raw.as_bytes())
}

pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

const ALLOWED_TAGS: &[&str] = &[
    "html", "head", "meta", "title", "style", "body", "a", "header", "nav", "p", "main", "footer",
    "h1", "h2", "h3", "table", "caption", "thead", "tbody", "tr", "th", "td", "dl", "dt", "dd",
    "ul", "ol", "li", "code", "strong", "time", "details", "summary",
];
const ALLOWED_ATTRIBUTES: &[&str] = &[
    "href",
    "class",
    "id",
    "lang",
    "charset",
    "name",
    "content",
    "datetime",
    "scope",
    "aria-label",
];

#[derive(Debug, Default)]
pub struct Structure {
    pub tags: BTreeSet<String>,
    pub attributes: BTreeSet<String>,
    pub hrefs: Vec<String>,
    pub problems: Vec<String>,
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub fn scan(html: &str) -> Structure {
    let mut found = Structure::default();
    let bytes = html.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            if bytes[index] == b'>' {
                found.problems.push(format!("stray > at {index}"));
            }
            index += 1;
            continue;
        }
        let rest = &html[index..];
        if rest.starts_with("<!doctype html>") {
            index += "<!doctype html>".len();
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = if closing { 2 } else { 1 };
        let name: String =
            rest[name_start..].chars().take_while(char::is_ascii_alphanumeric).collect();
        if name.is_empty() {
            found.problems.push(format!("stray < at {index}: {:?}", &rest[..rest.len().min(30)]));
            index += 1;
            continue;
        }
        found.tags.insert(name.clone());
        let mut cursor = index + name_start + name.len();
        loop {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= bytes.len() {
                found.problems.push("unterminated tag".to_owned());
                break;
            }
            if bytes[cursor] == b'>' {
                cursor += 1;
                break;
            }
            let start = cursor;
            while cursor < bytes.len() && !matches!(bytes[cursor], b'=' | b'>' | b' ') {
                cursor += 1;
            }
            let attribute = html[start..cursor].to_owned();
            found.attributes.insert(attribute.clone());
            if bytes.get(cursor) == Some(&b'=') {
                cursor += 1;
                if bytes.get(cursor) != Some(&b'"') {
                    found.problems.push(format!("unquoted attribute {attribute}"));
                    break;
                }
                cursor += 1;
                let value_start = cursor;
                while cursor < bytes.len() && bytes[cursor] != b'"' {
                    cursor += 1;
                }
                let value = unescape(&html[value_start..cursor.min(bytes.len())]);
                if attribute == "href" {
                    found.hrefs.push(value);
                }
                cursor += 1;
            }
        }
        index = cursor;
        if name == "style" && !closing {
            index = html[index..].find("</style>").map_or(bytes.len(), |end| index + end);
        }
    }
    found
}

pub fn assert_structure(html: &str) {
    let found = scan(html);
    assert!(found.problems.is_empty(), "{:?}", found.problems);
    for tag in &found.tags {
        assert!(ALLOWED_TAGS.contains(&tag.as_str()), "tag {tag}");
    }
    for attribute in &found.attributes {
        assert!(ALLOWED_ATTRIBUTES.contains(&attribute.as_str()), "attribute {attribute}");
    }
    for href in found.hrefs.iter().filter(|href| href.as_str() != "#main") {
        assert!(href.starts_with('/') && !href.starts_with("//"), "href {href}");
        assert!(
            href.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/_.~%?&=-".contains(&byte)),
            "href {href}"
        );
    }
}

pub fn visible_part(html: &str) -> &str {
    html.split_once("</style>").map_or(html, |(_, after)| after)
}

pub fn assert_no_invisible(html: &str) {
    for character in visible_part(html).chars() {
        let code = u32::from(character);
        assert!(
            !character.is_control()
                && !matches!(code, 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xFEFF | 0xE0000..=0xE0FFF),
            "U+{code:04X}"
        );
    }
}

pub fn assert_headers(reply: &Reply) {
    let policy = reply.header("content-security-policy").unwrap();
    assert!(policy.starts_with("default-src 'none'; style-src 'sha256-"), "{policy}");
    assert!(policy.ends_with("base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
    assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    assert_eq!(reply.header("x-frame-options"), Some("DENY"));
    assert_eq!(reply.header("connection"), Some("close"));
    assert!(reply.header("set-cookie").is_none());
    assert!(reply.header("access-control-allow-origin").is_none());
    assert_eq!(
        reply.header("content-length").map(|value| value.parse::<usize>().unwrap()),
        Some(reply.body.len()),
        "the declared length differs from the body"
    );
}
