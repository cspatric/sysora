use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use sysora_telemetry::Timestamp;
use thiserror::Error;

use crate::digest::{Digest, Tag};
use crate::error::AuditError;
use crate::event::{Actor, Event};
use crate::key::Key;

pub const SCHEMA: u32 = 1;
pub const MAX_ENTRY_BYTES: usize = 64 * 1024;

const ENVELOPE_OVERHEAD: usize = 96;
const PREFIX: &[u8] = b"{\"entry\":";
const MAC_INTRO: &[u8] = b",\"mac\":\"";
const SUFFIX: &[u8] = b"\"}";

#[derive(Serialize)]
struct Body<'a> {
    schema: u32,
    chain: &'a str,
    segment: u32,
    seq: u64,
    at: Timestamp,
    prev: Digest,
    actor: &'a Actor,
    event: &'a Event,
}

pub(crate) struct Draft<'a> {
    pub chain: &'a str,
    pub segment: u32,
    pub seq: u64,
    pub at: Timestamp,
    pub prev: Digest,
    pub actor: &'a Actor,
    pub event: &'a Event,
}

pub(crate) fn encode(draft: &Draft<'_>, key: &Key) -> Result<(Vec<u8>, Tag), AuditError> {
    let body = Body {
        schema: SCHEMA,
        chain: draft.chain,
        segment: draft.segment,
        seq: draft.seq,
        at: draft.at,
        prev: draft.prev,
        actor: draft.actor,
        event: draft.event,
    };
    let entry = serde_json::to_string(&body).map_err(AuditError::Encode)?;
    if entry.len() > MAX_ENTRY_BYTES {
        return Err(AuditError::EntryTooLarge { size: entry.len(), limit: MAX_ENTRY_BYTES });
    }
    let tag = key.sign(draft.chain, entry.as_bytes())?;
    let mut line = Vec::with_capacity(entry.len() + ENVELOPE_OVERHEAD);
    line.extend_from_slice(PREFIX);
    line.extend_from_slice(entry.as_bytes());
    line.extend_from_slice(MAC_INTRO);
    line.extend_from_slice(tag.to_hex().as_bytes());
    line.extend_from_slice(SUFFIX);
    line.push(b'\n');
    Ok((line, tag))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    #[serde(borrow)]
    entry: &'a RawValue,
    mac: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Header {
    pub schema: u32,
    pub chain: String,
    pub segment: u32,
    pub seq: u64,
    pub at: Timestamp,
    pub prev: Digest,
}

#[derive(Debug, Error)]
pub(crate) enum DecodeError {
    #[error("the line is not an audit envelope: {0}")]
    Envelope(serde_json::Error),
    #[error("the entry has no valid header: {0}")]
    Header(serde_json::Error),
    #[error("the line is not in the canonical form the writer produces")]
    Framing,
}

pub(crate) struct Decoded<'a> {
    pub entry: &'a str,
    pub mac: Tag,
    pub header: Header,
}

pub(crate) fn decode(line: &[u8]) -> Result<Decoded<'_>, DecodeError> {
    let envelope: Envelope<'_> = serde_json::from_slice(line).map_err(DecodeError::Envelope)?;
    let entry = envelope.entry.get();
    let header: Header = serde_json::from_str(entry).map_err(DecodeError::Header)?;
    if !is_canonical(line, entry, &envelope.mac) {
        return Err(DecodeError::Framing);
    }
    Ok(Decoded { entry, mac: envelope.mac, header })
}

fn is_canonical(line: &[u8], entry: &str, mac: &Tag) -> bool {
    let Some(rest) = line.strip_prefix(PREFIX) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(entry.as_bytes()) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(MAC_INTRO) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(mac.to_hex().as_bytes()) else {
        return false;
    };
    rest == SUFFIX
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntryView {
    pub schema: u32,
    pub chain: String,
    pub segment: u32,
    pub seq: u64,
    pub at: Timestamp,
    pub prev: Digest,
    pub actor: Actor,
    pub event: Value,
}

impl EntryView {
    pub fn kind(&self) -> &str {
        self.event.get("kind").and_then(Value::as_str).unwrap_or("unknown")
    }

    pub fn session(&self) -> Option<&str> {
        self.event.get("session").and_then(Value::as_str)
    }

    pub fn typed(&self) -> Option<Event> {
        serde_json::from_value(self.event.clone()).ok()
    }
}

pub(crate) fn view_of(entry: &str) -> Result<EntryView, serde_json::Error> {
    serde_json::from_str(entry)
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::Timestamp;

    use super::{Draft, MAX_ENTRY_BYTES, decode, encode, view_of};
    use crate::digest::Digest;
    use crate::error::AuditError;
    use crate::event::{Actor, Event};
    use crate::key::Key;

    fn key() -> Key {
        Key::from_hex(&"07".repeat(32)).unwrap()
    }

    fn draft<'a>(actor: &'a Actor, event: &'a Event, seq: u64) -> Draft<'a> {
        Draft {
            chain: "chain-1",
            segment: 1,
            seq,
            at: Timestamp::from_unix_millis(1_000),
            prev: Digest::ZERO,
            actor,
            event,
        }
    }

    #[test]
    fn an_encoded_line_decodes_and_its_tag_verifies() {
        let actor = Actor::system("test");
        let event = Event::ChainStarted { created_by: "t".to_owned() };
        let (line, tag) = encode(&draft(&actor, &event, 0), &key()).unwrap();
        assert!(line.ends_with(b"\n"));
        let decoded = decode(&line[..line.len() - 1]).unwrap();
        assert_eq!(decoded.mac, tag);
        assert_eq!(decoded.header.seq, 0);
        assert_eq!(decoded.header.chain, "chain-1");
        assert!(key().accepts("chain-1", decoded.entry.as_bytes(), &decoded.mac).unwrap());
        let view = view_of(decoded.entry).unwrap();
        assert_eq!(view.kind(), "chain_started");
        assert_eq!(view.typed(), Some(event));
    }

    #[test]
    fn an_envelope_with_an_extra_field_is_refused() {
        let actor = Actor::system("test");
        let event = Event::ChainStarted { created_by: "t".to_owned() };
        let (line, _) = encode(&draft(&actor, &event, 0), &key()).unwrap();
        let text = String::from_utf8(line).unwrap();
        let smuggled = text.trim_end().replacen("{\"entry\"", "{\"note\":\"x\",\"entry\"", 1);
        assert!(decode(smuggled.as_bytes()).is_err());
    }

    #[test]
    fn whitespace_around_the_entry_or_the_tag_is_refused() {
        let actor = Actor::system("test");
        let event = Event::ChainStarted { created_by: "t".to_owned() };
        let (line, _) = encode(&draft(&actor, &event, 0), &key()).unwrap();
        let text = String::from_utf8(line).unwrap();
        let text = text.trim_end();
        for variant in [
            text.replacen("{\"entry\":", "{\"entry\": ", 1),
            text.replacen(",\"mac\":", ", \"mac\":", 1),
            format!("{text} "),
            format!(" {text}"),
            text.replace("\"mac\":\"", "\"mac\": \""),
        ] {
            assert!(decode(variant.as_bytes()).is_err(), "{variant}");
        }
    }

    #[test]
    fn an_uppercase_tag_is_refused() {
        let actor = Actor::system("test");
        let event = Event::ChainStarted { created_by: "t".to_owned() };
        let (line, tag) = encode(&draft(&actor, &event, 0), &key()).unwrap();
        let text = String::from_utf8(line).unwrap();
        let shouted = text.trim_end().replace(&tag.to_hex(), &tag.to_hex().to_uppercase());
        assert!(decode(shouted.as_bytes()).is_err());
    }

    #[test]
    fn a_duplicate_key_inside_the_entry_is_refused() {
        let line = format!(
            "{{\"entry\":{{\"schema\":1,\"schema\":2,\"chain\":\"c\",\"segment\":1,\"seq\":0,\"at\":1,\"prev\":\"{}\"}},\"mac\":\"{}\"}}",
            "0".repeat(64),
            "0".repeat(64)
        );
        assert!(decode(line.as_bytes()).is_err());
    }

    #[test]
    fn an_entry_over_the_limit_is_refused_before_anything_is_written() {
        let actor = Actor::system("test");
        let event = Event::ChainStarted { created_by: "x".repeat(MAX_ENTRY_BYTES) };
        let error = encode(&draft(&actor, &event, 0), &key()).unwrap_err();
        assert!(matches!(error, AuditError::EntryTooLarge { .. }));
    }

    #[test]
    fn garbage_is_not_an_envelope() {
        for text in ["", "{}", "[]", "not json", "{\"entry\":1,\"mac\":\"00\"}"] {
            assert!(decode(text.as_bytes()).is_err(), "{text}");
        }
    }
}
