#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeSet;

use prost::Message as ProstMessage;
use support::{Rng, random_message, samples};
use sysora_protocol::{FrameType, Limits, Message, RecordKind, SpoolStats};

#[derive(Clone, PartialEq, ProstMessage)]
struct PPair {
    #[prost(string, tag = "1")]
    key: String,
    #[prost(string, tag = "2")]
    value: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PSpoolStats {
    #[prost(uint64, tag = "1")]
    pending_records: u64,
    #[prost(uint64, tag = "2")]
    pending_bytes: u64,
    #[prost(uint64, tag = "3")]
    dropped_records: u64,
    #[prost(uint64, tag = "4")]
    dropped_bytes: u64,
    #[prost(uint64, tag = "5")]
    oldest_pending_ms: u64,
    #[prost(uint64, tag = "6")]
    rejected_records: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
#[allow(clippy::struct_field_names)]
struct PLimits {
    #[prost(uint32, tag = "1")]
    max_frame_bytes: u32,
    #[prost(uint32, tag = "2")]
    max_batch_records: u32,
    #[prost(uint32, tag = "3")]
    max_record_bytes: u32,
    #[prost(uint32, tag = "4")]
    max_case_file_bytes: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PHello {
    #[prost(uint32, tag = "1")]
    protocol_min: u32,
    #[prost(uint32, tag = "2")]
    protocol_max: u32,
    #[prost(string, tag = "3")]
    agent_version: String,
    #[prost(string, tag = "4")]
    boot_id: String,
    #[prost(uint64, tag = "5")]
    sent_at_ms: u64,
    #[prost(message, repeated, tag = "6")]
    resource: Vec<PPair>,
    #[prost(string, repeated, tag = "7")]
    capabilities: Vec<String>,
    #[prost(message, optional, tag = "8")]
    spool: Option<PSpoolStats>,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PWelcome {
    #[prost(uint32, tag = "1")]
    protocol: u32,
    #[prost(string, tag = "2")]
    hub_version: String,
    #[prost(uint64, tag = "3")]
    session_id: u64,
    #[prost(uint64, tag = "4")]
    server_time_ms: u64,
    #[prost(message, optional, tag = "5")]
    limits: Option<PLimits>,
    #[prost(uint32, tag = "6")]
    window: u32,
    #[prost(uint32, tag = "7")]
    keepalive_ms: u32,
    #[prost(bool, tag = "8")]
    renew_recommended: bool,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PErrorFrame {
    #[prost(uint32, tag = "1")]
    code: u32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(uint32, tag = "3")]
    retry_after_ms: u32,
    #[prost(uint32, tag = "4")]
    supported_min: u32,
    #[prost(uint32, tag = "5")]
    supported_max: u32,
    #[prost(bool, tag = "6")]
    fatal: bool,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PRecord {
    #[prost(uint32, tag = "1")]
    kind: u32,
    #[prost(uint32, tag = "2")]
    schema: u32,
    #[prost(string, tag = "3")]
    boot_id: String,
    #[prost(uint64, tag = "4")]
    seq: u64,
    #[prost(uint64, tag = "5")]
    at_ms: u64,
    #[prost(string, tag = "6")]
    content_type: String,
    #[prost(bytes = "vec", tag = "7")]
    payload: Vec<u8>,
    #[prost(string, tag = "8")]
    id: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PBatch {
    #[prost(uint64, tag = "1")]
    batch_id: u64,
    #[prost(message, repeated, tag = "2")]
    records: Vec<PRecord>,
    #[prost(message, optional, tag = "3")]
    spool: Option<PSpoolStats>,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PRejection {
    #[prost(uint32, tag = "1")]
    index: u32,
    #[prost(uint32, tag = "2")]
    code: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PAck {
    #[prost(uint64, tag = "1")]
    batch_id: u64,
    #[prost(uint32, tag = "2")]
    outcome: u32,
    #[prost(uint32, tag = "3")]
    accepted: u32,
    #[prost(uint32, tag = "4")]
    duplicates: u32,
    #[prost(message, repeated, tag = "5")]
    rejected: Vec<PRejection>,
    #[prost(uint32, tag = "6")]
    retry_after_ms: u32,
    #[prost(uint32, tag = "7")]
    window: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PHeartbeat {
    #[prost(uint64, tag = "1")]
    nonce: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PGoodbye {
    #[prost(string, tag = "1")]
    reason: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PRenewRequest {
    #[prost(bytes = "vec", tag = "1")]
    public_key: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    proof: Vec<u8>,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PRenewResponse {
    #[prost(bytes = "vec", tag = "1")]
    certificate: Vec<u8>,
    #[prost(uint64, tag = "2")]
    not_after_ms: u64,
    #[prost(uint64, tag = "3")]
    renew_after_ms: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PEnrollRequest {
    #[prost(bytes = "vec", tag = "1")]
    token: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    public_key: Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    proof: Vec<u8>,
    #[prost(string, tag = "4")]
    agent_version: String,
    #[prost(string, tag = "5")]
    display_name: String,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct PEnrollResponse {
    #[prost(bytes = "vec", tag = "1")]
    certificate: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    ca_certificate: Vec<u8>,
    #[prost(string, tag = "3")]
    host_id: String,
    #[prost(string, tag = "4")]
    tenant: String,
    #[prost(uint64, tag = "5")]
    not_after_ms: u64,
    #[prost(uint64, tag = "6")]
    renew_after_ms: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct FutureRecord {
    #[prost(uint32, tag = "1")]
    kind: u32,
    #[prost(uint64, tag = "4")]
    seq: u64,
    #[prost(bytes = "vec", tag = "7")]
    payload: Vec<u8>,
    #[prost(string, tag = "30")]
    future_text: String,
    #[prost(fixed64, tag = "31")]
    future_fixed64: u64,
    #[prost(fixed32, tag = "32")]
    future_fixed32: u32,
    #[prost(uint64, tag = "33")]
    future_varint: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct FutureBatch {
    #[prost(uint64, tag = "1")]
    batch_id: u64,
    #[prost(message, repeated, tag = "2")]
    records: Vec<FutureRecord>,
    #[prost(string, tag = "40")]
    future_text: String,
    #[prost(message, optional, tag = "41")]
    future_nested: Option<PPair>,
    #[prost(fixed64, tag = "42")]
    future_fixed64: u64,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct OnlyKind {
    #[prost(uint32, tag = "1")]
    kind: u32,
}

#[derive(Clone, PartialEq, ProstMessage)]
struct OnlyPayload {
    #[prost(bytes = "vec", tag = "7")]
    payload: Vec<u8>,
}

fn no_limits() -> Limits {
    Limits { max_frame_bytes: 0, max_batch_records: 0, max_record_bytes: 0, max_case_file_bytes: 0 }
}

fn spool(stats: &SpoolStats) -> Option<PSpoolStats> {
    (*stats != SpoolStats::default()).then_some(PSpoolStats {
        pending_records: stats.pending_records,
        pending_bytes: stats.pending_bytes,
        dropped_records: stats.dropped_records,
        dropped_bytes: stats.dropped_bytes,
        oldest_pending_ms: stats.oldest_pending_ms,
        rejected_records: stats.rejected_records,
    })
}

fn record(record: &sysora_protocol::Record) -> PRecord {
    PRecord {
        kind: record.kind.code(),
        schema: record.schema,
        boot_id: record.boot_id.clone(),
        seq: record.seq,
        at_ms: record.at_ms,
        content_type: record.content_type.clone(),
        payload: record.payload.clone(),
        id: record.id.clone(),
    }
}

fn prost_payload(message: &Message) -> Vec<u8> {
    match message {
        Message::Hello(m) => PHello {
            protocol_min: m.protocol_min,
            protocol_max: m.protocol_max,
            agent_version: m.agent_version.clone(),
            boot_id: m.boot_id.clone(),
            sent_at_ms: m.sent_at_ms,
            resource: m
                .resource
                .iter()
                .map(|(key, value)| PPair { key: key.clone(), value: value.clone() })
                .collect(),
            capabilities: m.capabilities.clone(),
            spool: spool(&m.spool),
        }
        .encode_to_vec(),
        Message::Welcome(m) => PWelcome {
            protocol: m.protocol,
            hub_version: m.hub_version.clone(),
            session_id: m.session_id,
            server_time_ms: m.server_time_ms,
            limits: (m.limits != no_limits()).then_some(PLimits {
                max_frame_bytes: m.limits.max_frame_bytes,
                max_batch_records: m.limits.max_batch_records,
                max_record_bytes: m.limits.max_record_bytes,
                max_case_file_bytes: m.limits.max_case_file_bytes,
            }),
            window: m.window,
            keepalive_ms: m.keepalive_ms,
            renew_recommended: m.renew_recommended,
        }
        .encode_to_vec(),
        Message::Error(m) => PErrorFrame {
            code: m.code.code(),
            message: m.message.clone(),
            retry_after_ms: m.retry_after_ms,
            supported_min: m.supported_min,
            supported_max: m.supported_max,
            fatal: m.fatal,
        }
        .encode_to_vec(),
        Message::Batch(m) => PBatch {
            batch_id: m.batch_id,
            records: m.records.iter().map(record).collect(),
            spool: spool(&m.spool),
        }
        .encode_to_vec(),
        Message::Ack(m) => PAck {
            batch_id: m.batch_id,
            outcome: m.outcome.code(),
            accepted: m.accepted,
            duplicates: m.duplicates,
            rejected: m
                .rejected
                .iter()
                .map(|rejection| PRejection { index: rejection.index, code: rejection.code.code() })
                .collect(),
            retry_after_ms: m.retry_after_ms,
            window: m.window,
        }
        .encode_to_vec(),
        Message::Ping(m) | Message::Pong(m) => PHeartbeat { nonce: m.nonce }.encode_to_vec(),
        Message::Goodbye(m) => PGoodbye { reason: m.reason.clone() }.encode_to_vec(),
        Message::RenewRequest(m) => {
            PRenewRequest { public_key: m.public_key.clone(), proof: m.proof.clone() }
                .encode_to_vec()
        }
        Message::RenewResponse(m) => PRenewResponse {
            certificate: m.certificate.clone(),
            not_after_ms: m.not_after_ms,
            renew_after_ms: m.renew_after_ms,
        }
        .encode_to_vec(),
        Message::EnrollRequest(m) => PEnrollRequest {
            token: m.token.clone(),
            public_key: m.public_key.clone(),
            proof: m.proof.clone(),
            agent_version: m.agent_version.clone(),
            display_name: m.display_name.clone(),
        }
        .encode_to_vec(),
        Message::EnrollResponse(m) => PEnrollResponse {
            certificate: m.certificate.clone(),
            ca_certificate: m.ca_certificate.clone(),
            host_id: m.host_id.clone(),
            tenant: m.tenant.clone(),
            not_after_ms: m.not_after_ms,
            renew_after_ms: m.renew_after_ms,
        }
        .encode_to_vec(),
    }
}

#[test]
fn the_samples_encode_to_the_bytes_an_independent_implementation_produces() {
    let limits = Limits::default();
    for (name, message) in samples() {
        assert_eq!(
            message.encode_payload(&limits).unwrap(),
            prost_payload(&message),
            "{name} differs from the independent encoding"
        );
    }
}

#[test]
fn random_messages_encode_to_the_bytes_an_independent_implementation_produces() {
    let limits = Limits::default();
    let mut rng = Rng::new(0x5eed_0001);
    for round in 0..600 {
        let message = random_message(&mut rng, &limits);
        assert_eq!(
            message.encode_payload(&limits).unwrap(),
            prost_payload(&message),
            "round {round}: {message:?}"
        );
    }
}

#[test]
fn bytes_from_the_independent_implementation_decode_to_the_same_messages() {
    let limits = Limits::default();
    let mut rng = Rng::new(0x5eed_0002);
    for round in 0..600 {
        let message = random_message(&mut rng, &limits);
        let bytes = prost_payload(&message);
        let decoded = Message::decode(message.frame_type(), &bytes, &limits).unwrap();
        assert_eq!(decoded, message, "round {round}");
    }
}

#[test]
fn fields_from_a_future_version_are_skipped() {
    let limits = Limits::default();
    let future = FutureBatch {
        batch_id: 5,
        records: vec![FutureRecord {
            kind: 1,
            seq: 300,
            payload: b"{}".to_vec(),
            future_text: "later".to_owned(),
            future_fixed64: 0xdead_beef_dead_beef,
            future_fixed32: 7,
            future_varint: u64::MAX,
        }],
        future_text: "ignored".to_owned(),
        future_nested: Some(PPair { key: "a".to_owned(), value: "b".to_owned() }),
        future_fixed64: 9,
    };
    let decoded = Message::decode(FrameType::Batch, &future.encode_to_vec(), &limits).unwrap();
    let Message::Batch(batch) = decoded else { panic!("not a batch") };
    assert_eq!(batch.batch_id, 5);
    assert_eq!(batch.records.len(), 1);
    assert_eq!(batch.records[0].kind, RecordKind::Finding);
    assert_eq!(batch.records[0].seq, 300);
    assert_eq!(batch.records[0].payload, b"{}");
}

fn length_delimited(field: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![(field << 3) | 2];
    let mut length = body.len();
    while length >= 0x80 {
        out.push(u8::try_from(length & 0x7f).unwrap() | 0x80);
        length >>= 7;
    }
    out.push(u8::try_from(length).unwrap());
    out.extend_from_slice(body);
    out
}

#[test]
fn the_payload_cap_follows_the_kind_whatever_the_field_order() {
    let limits = Limits::default();
    let big = vec![7u8; 100 * 1024];
    let batch_with = |kind: u32| {
        let mut record = OnlyPayload { payload: big.clone() }.encode_to_vec();
        record.extend(OnlyKind { kind }.encode_to_vec());
        length_delimited(2, &record)
    };
    assert!(Message::decode(FrameType::Batch, &batch_with(4), &limits).is_ok());
    assert!(Message::decode(FrameType::Batch, &batch_with(1), &limits).is_err());
}

fn proto_fields() -> BTreeSet<(String, String, u32)> {
    let text = include_str!("../proto/sysora_hub_v1.proto");
    let mut fields = BTreeSet::new();
    let mut current = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("message ") {
            rest.trim_end_matches('{').trim().clone_into(&mut current);
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let tokens = if tokens.first() == Some(&"repeated") { &tokens[1..] } else { &tokens[..] };
        if tokens.len() == 4 && tokens[2] == "=" {
            let number = tokens[3].trim_end_matches(';').parse().unwrap();
            fields.insert((current.clone(), tokens[1].to_owned(), number));
        }
    }
    fields
}

fn prost_fields() -> BTreeSet<(String, String, u32)> {
    let text = include_str!("interop.rs");
    let mut fields = BTreeSet::new();
    let mut current = None;
    let mut tag = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("struct ") {
            let name = rest.trim_end_matches('{').trim();
            current = name.strip_prefix('P').map(str::to_owned);
            continue;
        }
        if line.starts_with("#[prost(") {
            let start = line.find("tag = \"").unwrap() + 7;
            let end = line[start..].find('"').unwrap() + start;
            tag = Some(line[start..end].parse::<u32>().unwrap());
            continue;
        }
        if let (Some(message), Some(number)) = (&current, tag.take()) {
            let name = line.split(':').next().unwrap().trim().to_owned();
            fields.insert((message.clone(), name, number));
        }
    }
    fields
}

#[test]
fn the_proto_file_and_the_interoperability_structs_describe_the_same_fields() {
    let proto = proto_fields();
    let prost = prost_fields();
    assert!(proto.len() > 60, "the parser found only {} fields", proto.len());
    assert_eq!(proto, prost);
}
