#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::PathBuf;
use std::sync::Once;

use support::{from_hex, samples, to_hex};
use sysora_protocol::{FRAME_HEADER_LEN, FrameHeader, Limits, Message};

const UPDATE_VARIABLE: &str = "SYSORA_UPDATE_GOLDEN";

static REGENERATE: Once = Once::new();

fn regenerate() {
    REGENERATE.call_once(|| {
        if std::env::var_os(UPDATE_VARIABLE).is_none() {
            return;
        }
        let limits = Limits::default();
        for (name, message) in samples() {
            let frame = message.encode(&limits).unwrap();
            fs::write(path(name), format!("{}\n", to_hex(&frame))).unwrap();
        }
    });
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(format!("{name}.hex"))
}

#[test]
fn committed_frames_match_the_encoder() {
    let limits = Limits::default();
    for (name, message) in samples() {
        regenerate();
        let frame = message.encode(&limits).unwrap();
        let stored = from_hex(&fs::read_to_string(path(name)).unwrap());
        assert_eq!(to_hex(&frame), to_hex(&stored), "the {name} frame changed on the wire");
    }
}

#[test]
fn committed_frames_still_decode_to_the_samples() {
    let limits = Limits::default();
    for (name, message) in samples() {
        regenerate();
        let stored = from_hex(&fs::read_to_string(path(name)).unwrap());
        let mut header = [0u8; FRAME_HEADER_LEN];
        header.copy_from_slice(&stored[..FRAME_HEADER_LEN]);
        let header = FrameHeader::decode(header);
        assert_eq!(usize::try_from(header.length).unwrap(), stored.len() - FRAME_HEADER_LEN);
        let frame_type = header.validate(&limits).unwrap();
        let decoded = Message::decode(frame_type, &stored[FRAME_HEADER_LEN..], &limits).unwrap();
        assert_eq!(decoded, message, "the {name} frame no longer decodes to its sample");
    }
}

#[test]
fn every_message_has_a_committed_frame() {
    regenerate();
    let names: Vec<_> = samples().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names.len(), 12);
    for name in names {
        assert!(path(name).exists(), "tests/golden/{name}.hex is missing");
    }
}

#[test]
fn the_encoder_is_deterministic() {
    let limits = Limits::default();
    for (_, message) in samples() {
        assert_eq!(message.encode(&limits).unwrap(), message.encode(&limits).unwrap());
    }
}
