#![allow(clippy::unwrap_used)]

mod support;

use support::{Rng, random_message, samples};
use sysora_protocol::{
    DecodeError, EncodeError, EnrollRequest, FrameHeader, FrameType, Hello, Limits, LimitsError,
    Message, NegotiationError, Record, RecordKind, VersionRange, negotiate,
};

fn check(frame_type: FrameType, bytes: &[u8], limits: &Limits) -> bool {
    let Ok(message) = Message::decode(frame_type, bytes, limits) else {
        return false;
    };
    assert!(
        message.charged_bytes() <= limits.decode_budget(bytes.len()),
        "decoded {} bytes from {} input bytes",
        message.charged_bytes(),
        bytes.len()
    );
    let encoded = message.encode_payload(limits).unwrap();
    assert!(encoded.len() <= bytes.len(), "re-encoding grew {} to {}", bytes.len(), encoded.len());
    assert_eq!(Message::decode(frame_type, &encoded, limits).unwrap(), message);
    true
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while value >= 0x80 {
        out.push(u8::try_from(value & 0x7f).unwrap() | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap());
    out
}

fn varint_field(field: u64, value: u64) -> Vec<u8> {
    let mut out = varint(field << 3);
    out.extend(varint(value));
    out
}

fn bytes_field(field: u64, body: &[u8]) -> Vec<u8> {
    let mut out = varint((field << 3) | 2);
    out.extend(varint(u64::try_from(body.len()).unwrap()));
    out.extend_from_slice(body);
    out
}

fn soup(rng: &mut Rng, depth: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..rng.below(8) {
        let field = u64::try_from(rng.range(1, 9)).unwrap();
        match rng.below(6) {
            0 | 1 => out.extend(varint_field(field, rng.number())),
            2 => out.extend(bytes_field(field, &rng.text(40).into_bytes())),
            3 if depth < 3 => {
                let inner = soup(rng, depth + 1);
                out.extend(bytes_field(field, &inner));
            }
            4 => {
                out.extend(varint((field << 3) | 1));
                out.extend(rng.bytes(8));
            }
            _ => {
                out.extend(varint((field << 3) | 5));
                out.extend(rng.bytes(4));
            }
        }
    }
    out
}

fn mutate(rng: &mut Rng, original: &[u8]) -> Vec<u8> {
    let mut bytes = original.to_vec();
    for _ in 0..=rng.below(4) {
        match rng.below(8) {
            0 if !bytes.is_empty() => {
                let index = rng.below(bytes.len());
                bytes[index] ^= 1u8 << rng.below(8);
            }
            1 if !bytes.is_empty() => {
                let index = rng.below(bytes.len());
                bytes[index] = rng.byte();
            }
            2 if !bytes.is_empty() => {
                let index = rng.below(bytes.len());
                bytes.truncate(index);
            }
            3 => {
                let index = rng.below(bytes.len() + 1);
                let extra = rng.blob(8);
                bytes.splice(index..index, extra);
            }
            4 if bytes.len() > 1 => {
                let start = rng.below(bytes.len());
                let end = rng.range(start, bytes.len());
                bytes.drain(start..end);
            }
            5 if !bytes.is_empty() => {
                let start = rng.below(bytes.len());
                let end = rng.range(start, bytes.len());
                let chunk = bytes[start..end].to_vec();
                let at = rng.below(bytes.len() + 1);
                bytes.splice(at..at, chunk);
            }
            6 if !bytes.is_empty() => {
                let index = rng.below(bytes.len());
                bytes[index] = 0xff;
            }
            _ => {
                let extra = rng.blob(16);
                bytes.extend(extra);
            }
        }
    }
    bytes
}

#[test]
fn random_bytes_never_panic_and_stay_inside_the_budget() {
    let limits = Limits::default();
    let mut rng = Rng::new(0xfeed_0001);
    for frame_type in FrameType::ALL {
        for _ in 0..3000 {
            let bytes = rng.blob(400);
            check(frame_type, &bytes, &limits);
        }
    }
}

#[test]
fn structured_noise_reaches_the_nested_decoders_without_panics() {
    let limits = Limits::default();
    let mut rng = Rng::new(0xfeed_0002);
    let mut accepted = 0;
    for frame_type in FrameType::ALL {
        for _ in 0..3000 {
            let bytes = soup(&mut rng, 0);
            if check(frame_type, &bytes, &limits) {
                accepted += 1;
            }
        }
    }
    assert!(accepted > 3000, "only {accepted} noisy inputs decoded, the noise is too hostile");
}

#[test]
fn mutated_valid_frames_never_panic_and_stay_inside_the_budget() {
    let limits = Limits::default();
    let mut rng = Rng::new(0xfeed_0003);
    let mut accepted = 0;
    for (_, message) in samples() {
        let payload = message.encode_payload(&limits).unwrap();
        for _ in 0..4000 {
            let mutated = mutate(&mut rng, &payload);
            if check(message.frame_type(), &mutated, &limits) {
                accepted += 1;
            }
        }
    }
    assert!(accepted > 1000, "only {accepted} mutations decoded");
}

#[test]
fn mutated_random_messages_never_panic_and_stay_inside_the_budget() {
    let limits = Limits::default();
    let mut rng = Rng::new(0xfeed_0004);
    for _ in 0..1500 {
        let message = random_message(&mut rng, &limits);
        let payload = message.encode_payload(&limits).unwrap();
        for _ in 0..4 {
            let mutated = mutate(&mut rng, &payload);
            check(message.frame_type(), &mutated, &limits);
        }
    }
}

#[test]
fn random_valid_messages_round_trip() {
    let limits = Limits::default();
    let mut rng = Rng::new(0xfeed_0005);
    for round in 0..3000 {
        let message = random_message(&mut rng, &limits);
        let frame = message.encode(&limits).unwrap();
        let mut header = [0u8; 6];
        header.copy_from_slice(&frame[..6]);
        let header = FrameHeader::decode(header);
        assert_eq!(usize::try_from(header.length).unwrap(), frame.len() - 6);
        let frame_type = header.validate(&limits).unwrap();
        assert_eq!(frame_type, message.frame_type());
        let decoded = Message::decode(frame_type, &frame[6..], &limits).unwrap();
        assert_eq!(decoded, message, "round {round}");
    }
}

#[test]
fn every_header_is_judged_from_its_six_bytes() {
    let limits = Limits::default();
    let lengths = [
        0u32,
        1,
        63,
        64,
        65,
        1023,
        1024,
        1025,
        16 * 1024,
        16 * 1024 + 1,
        64 * 1024,
        64 * 1024 + 1,
        1 << 20,
        (1 << 20) + 1,
        u32::MAX,
    ];
    for code in 0..=255u8 {
        for flags in [0u8, 1, 0x80, 0xff] {
            for length in lengths {
                let header = FrameHeader { frame_type: code, flags, length };
                assert_eq!(FrameHeader::decode(header.encode()), header);
                let known = FrameType::from_code(code);
                match header.validate(&limits) {
                    Ok(frame_type) => {
                        assert_eq!(known, Some(frame_type));
                        assert_eq!(flags, 0);
                        assert!(length <= frame_type.max_payload(&limits));
                    }
                    Err(DecodeError::UnknownFrameType(unknown)) => {
                        assert_eq!(unknown, code);
                        assert!(known.is_none());
                    }
                    Err(DecodeError::ReservedFlags(seen)) => {
                        assert_eq!(seen, flags);
                        assert!(known.is_some() && flags != 0);
                    }
                    Err(DecodeError::FrameTooLarge { max, .. }) => {
                        assert!(known.is_some() && flags == 0 && length > max);
                    }
                    Err(other) => panic!("unexpected header error {other}"),
                }
            }
        }
    }
}

#[test]
fn frame_type_codes_are_stable_and_unique() {
    let expected = [
        (FrameType::Hello, 1u8),
        (FrameType::Welcome, 2),
        (FrameType::Error, 3),
        (FrameType::Batch, 4),
        (FrameType::Ack, 5),
        (FrameType::Ping, 6),
        (FrameType::Pong, 7),
        (FrameType::Goodbye, 8),
        (FrameType::RenewRequest, 9),
        (FrameType::RenewResponse, 10),
        (FrameType::EnrollRequest, 16),
        (FrameType::EnrollResponse, 17),
    ];
    for (frame_type, code) in expected {
        assert_eq!(frame_type.code(), code);
        assert_eq!(FrameType::from_code(code), Some(frame_type));
    }
    let codes: std::collections::BTreeSet<u8> =
        FrameType::ALL.into_iter().map(FrameType::code).collect();
    assert_eq!(codes.len(), FrameType::ALL.len());
}

#[test]
fn hostile_lengths_are_refused_before_any_allocation() {
    let limits = Limits::default();
    for claimed in [u64::MAX, 1 << 40, 1 << 32, 1 << 20, 100] {
        let mut payload = varint((3 << 3) | 2);
        payload.extend(varint(claimed));
        payload.extend_from_slice(b"abc");
        let error = Message::decode(FrameType::Hello, &payload, &limits).unwrap_err();
        assert!(matches!(error, DecodeError::Truncated { .. }), "{claimed}: {error}");
    }
}

#[test]
fn malformed_varints_are_refused() {
    let limits = Limits::default();
    let mut eleven = vec![0x08];
    eleven.extend([0xff; 10]);
    eleven.push(0x01);
    assert_eq!(
        Message::decode(FrameType::Hello, &eleven, &limits).unwrap_err(),
        DecodeError::BadVarint
    );
    let mut overflow = vec![0x08];
    overflow.extend([0xff; 9]);
    overflow.push(0x02);
    assert_eq!(
        Message::decode(FrameType::Hello, &overflow, &limits).unwrap_err(),
        DecodeError::BadVarint
    );
    let truncated = [0x08, 0x80, 0x80];
    assert!(matches!(
        Message::decode(FrameType::Hello, &truncated, &limits).unwrap_err(),
        DecodeError::Truncated { .. }
    ));
}

#[test]
fn malformed_keys_are_refused() {
    let limits = Limits::default();
    assert_eq!(
        Message::decode(FrameType::Hello, &[0x00, 0x01], &limits).unwrap_err(),
        DecodeError::BadFieldNumber(0)
    );
    let beyond = varint((1u64 << 29) << 3);
    assert_eq!(
        Message::decode(FrameType::Hello, &beyond, &limits).unwrap_err(),
        DecodeError::BadFieldNumber(1 << 29)
    );
    for (key, wire) in [(0x0b_u8, 3u8), (0x0c, 4), (0x0e, 6), (0x0f, 7)] {
        assert_eq!(
            Message::decode(FrameType::Hello, &[key, 0], &limits).unwrap_err(),
            DecodeError::UnsupportedWireType(wire)
        );
    }
}

#[test]
fn typed_fields_reject_the_wrong_shape() {
    let limits = Limits::default();
    let wrong_wire = bytes_field(1, b"x");
    assert!(matches!(
        Message::decode(FrameType::Hello, &wrong_wire, &limits).unwrap_err(),
        DecodeError::WireTypeMismatch { field: "protocol_min", .. }
    ));
    let wrong_scalar = varint_field(3, 7);
    assert!(matches!(
        Message::decode(FrameType::Hello, &wrong_scalar, &limits).unwrap_err(),
        DecodeError::WireTypeMismatch { field: "agent_version", .. }
    ));
    let out_of_range = varint_field(1, 1 << 32);
    assert!(matches!(
        Message::decode(FrameType::Hello, &out_of_range, &limits).unwrap_err(),
        DecodeError::OutOfRange { field: "protocol_min" }
    ));
    let bad_text = bytes_field(3, &[0xff, 0xfe]);
    assert!(matches!(
        Message::decode(FrameType::Hello, &bad_text, &limits).unwrap_err(),
        DecodeError::InvalidUtf8 { field: "agent_version" }
    ));
    let long_text = bytes_field(3, &[b'a'; 65]);
    assert!(matches!(
        Message::decode(FrameType::Hello, &long_text, &limits).unwrap_err(),
        DecodeError::FieldTooLong { field: "agent_version", len: 65, max: 64 }
    ));
}

#[test]
fn field_order_does_not_matter_and_the_last_value_wins() {
    let limits = Limits::default();
    let mut payload = bytes_field(4, b"boot-b");
    payload.extend(varint_field(5, 9));
    payload.extend(varint_field(2, 3));
    payload.extend(bytes_field(4, b"boot-a"));
    let Message::Hello(hello) = Message::decode(FrameType::Hello, &payload, &limits).unwrap()
    else {
        panic!("not a hello")
    };
    assert_eq!(hello.boot_id, "boot-a");
    assert_eq!(hello.sent_at_ms, 9);
    assert_eq!(hello.protocol_max, 3);
}

#[test]
fn repeated_fields_are_counted() {
    let limits = Limits::default();
    let record = bytes_field(2, &[]);
    let batch = |count: usize| -> Vec<u8> { record.repeat(count) };
    let ok = Message::decode(FrameType::Batch, &batch(256), &limits).unwrap();
    assert!(ok.charged_bytes() <= limits.decode_budget(512));
    assert_eq!(
        Message::decode(FrameType::Batch, &batch(257), &limits).unwrap_err(),
        DecodeError::TooMany { field: "records", max: 256 }
    );
    let flood = batch(524_288);
    assert_eq!(flood.len(), 1 << 20);
    assert_eq!(
        Message::decode(FrameType::Batch, &flood, &limits).unwrap_err(),
        DecodeError::TooMany { field: "records", max: 256 }
    );
    let pair = |index: usize| bytes_field(6, &bytes_field(1, format!("key-{index}").as_bytes()));
    let resource = |count: usize| -> Vec<u8> { (0..count).flat_map(pair).collect() };
    assert!(Message::decode(FrameType::Hello, &resource(32), &limits).is_ok());
    assert_eq!(
        Message::decode(FrameType::Hello, &resource(33), &limits).unwrap_err(),
        DecodeError::TooMany { field: "resource", max: 32 }
    );
    let capabilities = |count: usize| -> Vec<u8> {
        (0..count).flat_map(|_| bytes_field(7, b"case_file")).collect()
    };
    assert!(Message::decode(FrameType::Hello, &capabilities(32), &limits).is_ok());
    assert_eq!(
        Message::decode(FrameType::Hello, &capabilities(33), &limits).unwrap_err(),
        DecodeError::TooMany { field: "capabilities", max: 32 }
    );
}

#[test]
fn record_payload_caps_follow_the_limits() {
    let limits = Limits::default();
    let batch_with = |kind: u64, size: usize| {
        let mut record = varint_field(1, kind);
        record.extend(bytes_field(7, &vec![1u8; size]));
        bytes_field(2, &record)
    };
    assert!(Message::decode(FrameType::Batch, &batch_with(1, 64 * 1024), &limits).is_ok());
    assert!(matches!(
        Message::decode(FrameType::Batch, &batch_with(1, 64 * 1024 + 1), &limits).unwrap_err(),
        DecodeError::FieldTooLong { field: "record.payload", .. }
    ));
    assert!(Message::decode(FrameType::Batch, &batch_with(4, 512 * 1024), &limits).is_ok());
    assert!(matches!(
        Message::decode(FrameType::Batch, &batch_with(4, 512 * 1024 + 1), &limits).unwrap_err(),
        DecodeError::FieldTooLong { field: "record.payload", .. }
    ));
    assert!(matches!(
        Message::decode(FrameType::Batch, &batch_with(99, 64 * 1024 + 1), &limits).unwrap_err(),
        DecodeError::FieldTooLong { .. }
    ));
}

#[test]
fn payloads_above_the_frame_cap_are_refused_up_front() {
    let limits = Limits::default();
    assert!(matches!(
        Message::decode(FrameType::Hello, &vec![0u8; 16 * 1024 + 1], &limits).unwrap_err(),
        DecodeError::FrameTooLarge { max: 16384, .. }
    ));
    assert!(matches!(
        Message::decode(FrameType::Ping, &[0u8; 65], &limits).unwrap_err(),
        DecodeError::FrameTooLarge { max: 64, .. }
    ));
    assert!(matches!(
        Message::decode(FrameType::Batch, &vec![0u8; (1 << 20) + 1], &limits).unwrap_err(),
        DecodeError::FrameTooLarge { .. }
    ));
}

#[test]
fn the_decode_budget_tracks_the_limits_not_the_input() {
    let small = Limits { max_batch_records: 8, ..Limits::default() };
    let large = Limits::default();
    assert!(small.decode_budget(1000) < large.decode_budget(1000));
    assert!(large.decode_budget(1 << 20) < (1 << 20) + 256 * 400 + 4096);
    let record = bytes_field(2, &[]);
    assert!(matches!(
        Message::decode(FrameType::Batch, &record.repeat(9), &small).unwrap_err(),
        DecodeError::TooMany { max: 8, .. }
    ));
}

#[test]
fn the_encoder_refuses_what_the_decoder_would_refuse() {
    let limits = Limits::default();
    let hello = |edit: fn(&mut Hello)| {
        let mut hello = Hello::default();
        edit(&mut hello);
        Message::Hello(hello).encode(&limits)
    };
    assert!(matches!(
        hello(|h| h.agent_version = "a".repeat(65)).unwrap_err(),
        EncodeError::FieldTooLong { field: "agent_version", .. }
    ));
    assert!(matches!(
        hello(|h| h.resource = (0..33).map(|i| (format!("k{i}"), String::new())).collect())
            .unwrap_err(),
        EncodeError::TooMany { field: "resource", count: 33, max: 32 }
    ));
    let oversize =
        Record { kind: RecordKind::Finding, payload: vec![0; 64 * 1024 + 1], ..Record::default() };
    let batch = sysora_protocol::Batch { records: vec![oversize], ..Default::default() };
    assert!(matches!(
        Message::Batch(batch).encode(&limits).unwrap_err(),
        EncodeError::FieldTooLong { field: "record.payload", .. }
    ));
    let many =
        sysora_protocol::Batch { records: vec![Record::default(); 257], ..Default::default() };
    assert!(matches!(
        Message::Batch(many).encode(&limits).unwrap_err(),
        EncodeError::TooMany { field: "records", .. }
    ));
    let tight = Limits {
        max_frame_bytes: 70_000,
        max_batch_records: 16,
        max_record_bytes: 65_536,
        max_case_file_bytes: 65_536,
    };
    tight.validate().unwrap();
    let heavy = Record { kind: RecordKind::Finding, payload: vec![0; 40_000], ..Record::default() };
    let two = sysora_protocol::Batch { records: vec![heavy.clone(), heavy], ..Default::default() };
    assert!(matches!(
        Message::Batch(two).encode(&tight).unwrap_err(),
        EncodeError::PayloadTooLarge { frame_type: "batch", .. }
    ));
}

#[test]
fn limits_are_validated() {
    assert!(Limits::default().validate().is_ok());
    let zero = Limits { max_batch_records: 0, ..Limits::default() };
    assert_eq!(zero.validate().unwrap_err(), LimitsError::Zero { field: "max_batch_records" });
    let huge = Limits { max_frame_bytes: 32 << 20, ..Limits::default() };
    assert!(matches!(
        huge.validate().unwrap_err(),
        LimitsError::AboveCeiling { field: "max_frame_bytes", .. }
    ));
    let small_frame = Limits { max_frame_bytes: 64 * 1024, ..Limits::default() };
    assert!(matches!(small_frame.validate().unwrap_err(), LimitsError::FrameTooSmall { .. }));
    let limited = huge.clamp_to(Limits::default());
    assert_eq!(limited.max_frame_bytes, Limits::default().max_frame_bytes);
    assert!(Limits::CEILING.validate().is_ok());
}

#[test]
fn versions_are_negotiated_to_the_highest_common_one() {
    let range = |min, max| VersionRange { min, max };
    assert_eq!(negotiate(range(1, 1), range(1, 1)), Ok(1));
    assert_eq!(negotiate(range(1, 3), range(2, 5)), Ok(3));
    assert_eq!(negotiate(range(2, 3), range(1, 2)), Ok(2));
    assert_eq!(
        negotiate(range(1, 1), range(2, 3)),
        Err(NegotiationError::NoCommonVersion {
            local_min: 1,
            local_max: 1,
            remote_min: 2,
            remote_max: 3
        })
    );
    assert_eq!(
        negotiate(range(1, 1), range(0, 2)),
        Err(NegotiationError::InvalidRange { min: 0, max: 2 })
    );
    assert_eq!(
        negotiate(range(1, 1), range(3, 2)),
        Err(NegotiationError::InvalidRange { min: 3, max: 2 })
    );
    assert_eq!(negotiate(VersionRange::SUPPORTED, VersionRange::SUPPORTED), Ok(1));
}

#[test]
fn the_enrollment_token_never_reaches_a_debug_string() {
    let request = EnrollRequest {
        token: vec![0xde, 0xad, 0xbe, 0xef, 0x12, 0x34],
        public_key: vec![4; 65],
        proof: vec![9; 70],
        agent_version: "0.1.0".to_owned(),
        display_name: "node-1".to_owned(),
    };
    for text in [format!("{request:?}"), format!("{:?}", Message::EnrollRequest(request.clone()))] {
        assert!(!text.contains("222"), "{text}");
        assert!(!text.contains("173"), "{text}");
        assert!(!text.to_lowercase().contains("dead"), "{text}");
        assert!(text.contains("6 bytes withheld"), "{text}");
    }
}
