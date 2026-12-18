use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::server::{Body, Chunk, Exchange, Expect, Reply};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectSpec {
    method: Option<String>,
    path: Option<String>,
    json: Option<Value>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    headers_present: Vec<String>,
    #[serde(default)]
    headers_absent: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplySpec {
    #[serde(default = "ok")]
    status: u16,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    json: Option<Value>,
    text: Option<String>,
    sse: Option<Vec<String>>,
    ndjson: Option<Vec<Value>>,
    chunk_bytes: Option<usize>,
    pause_millis: Option<u64>,
}

fn ok() -> u16 {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExchangeSpec {
    #[serde(default)]
    expect: ExpectSpec,
    reply: ReplySpec,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transcript {
    exchanges: Vec<ExchangeSpec>,
}

#[derive(Debug)]
pub struct Transcripts {
    entries: BTreeMap<String, Transcript>,
}

impl Transcripts {
    pub fn parse(text: &str, substitutions: &[(&str, &str)]) -> Self {
        let mut text = text.to_owned();
        for (name, value) in substitutions {
            text = text.replace(&format!("${{{name}}}"), value);
        }
        let entries = serde_json::from_str(&text).expect("the transcripts are valid JSON");
        Self { entries }
    }

    pub fn names(&self) -> Vec<&str> {
        self.entries.keys().map(String::as_str).collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn script(&self, name: &str) -> Vec<Exchange> {
        let transcript = self
            .entries
            .get(name)
            .unwrap_or_else(|| panic!("no transcript named {name}, available: {:?}", self.names()));
        transcript.exchanges.iter().map(exchange).collect()
    }
}

fn exchange(spec: &ExchangeSpec) -> Exchange {
    Exchange {
        expect: Expect {
            method: spec.expect.method.clone(),
            path: spec.expect.path.clone(),
            json: spec.expect.json.clone(),
            headers: spec
                .expect
                .headers
                .iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
                .collect(),
            headers_present: spec.expect.headers_present.clone(),
            headers_absent: spec.expect.headers_absent.clone(),
        },
        reply: reply(&spec.reply),
    }
}

fn reply(spec: &ReplySpec) -> Reply {
    let (bytes, content_type) = if let Some(value) = &spec.json {
        (value.to_string().into_bytes(), "application/json")
    } else if let Some(frames) = &spec.sse {
        let mut text = frames.join("\n\n");
        text.push_str("\n\n");
        (text.into_bytes(), "text/event-stream")
    } else if let Some(lines) = &spec.ndjson {
        let mut text = String::new();
        for line in lines {
            let _ = writeln!(text, "{line}");
        }
        (text.into_bytes(), "application/x-ndjson")
    } else {
        (spec.text.clone().unwrap_or_default().into_bytes(), "text/plain")
    };
    let mut headers: Vec<(String, String)> = spec
        .headers
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
        .collect();
    if !headers.iter().any(|(name, _)| name == "content-type") {
        headers.push(("content-type".to_owned(), content_type.to_owned()));
    }
    let body = match spec.chunk_bytes {
        Some(size) if size > 0 => {
            let pause = Duration::from_millis(spec.pause_millis.unwrap_or(0));
            Body::Chunked(
                bytes.chunks(size).map(|piece| Chunk { data: piece.to_vec(), pause }).collect(),
            )
        }
        _ => Body::Bytes(bytes),
    };
    Reply { status: spec.status, headers, body }
}

#[cfg(test)]
mod tests {
    use super::Transcripts;
    use crate::server::Body;

    const SAMPLE: &str = r#"{
        "chat": {"exchanges": [
            {"expect": {"method": "POST", "headers": {"Authorization": "Bearer ${KEY}"}},
             "reply": {"json": {"ok": true}}}
        ]},
        "stream": {"exchanges": [
            {"reply": {"sse": ["data: one", "data: two"], "chunk_bytes": 5}}
        ]}
    }"#;

    #[test]
    fn a_transcript_becomes_scripted_exchanges_with_substitutions() {
        let transcripts = Transcripts::parse(SAMPLE, &[("KEY", "k-1")]);
        assert_eq!(transcripts.names(), ["chat", "stream"]);
        let chat = transcripts.script("chat");
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0].expect.headers, [("authorization".to_owned(), "Bearer k-1".to_owned())]);
        assert_eq!(chat[0].reply.status, 200);
        assert!(
            chat[0]
                .reply
                .headers
                .contains(&("content-type".to_owned(), "application/json".to_owned()))
        );
    }

    #[test]
    fn a_stream_is_split_into_the_chunks_the_transcript_asks_for() {
        let transcripts = Transcripts::parse(SAMPLE, &[("KEY", "k-1")]);
        let stream = transcripts.script("stream");
        let Body::Chunked(chunks) = &stream[0].reply.body else {
            panic!("expected chunks");
        };
        let joined: Vec<u8> = chunks.iter().flat_map(|chunk| chunk.data.clone()).collect();
        assert_eq!(String::from_utf8(joined).unwrap(), "data: one\n\ndata: two\n\n");
        assert!(chunks.iter().all(|chunk| chunk.data.len() <= 5));
    }

    #[test]
    #[should_panic(expected = "no transcript named missing")]
    fn asking_for_a_missing_transcript_lists_the_ones_there_are() {
        Transcripts::parse(SAMPLE, &[]).script("missing");
    }
}
