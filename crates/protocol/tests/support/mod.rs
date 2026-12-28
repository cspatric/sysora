#![allow(dead_code, clippy::unwrap_used)]

use sysora_protocol::{
    Ack, Batch, EnrollRequest, EnrollResponse, ErrorCode, ErrorFrame, Goodbye, Heartbeat, Hello,
    Limits, Message, Outcome, Record, RecordKind, Rejection, RenewRequest, RenewResponse,
    SpoolStats, Welcome,
};

pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

pub fn from_hex(text: &str) -> Vec<u8> {
    let text = text.trim();
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    pub fn range(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low + 1)
    }

    pub fn chance(&mut self, one_in: u64) -> bool {
        self.next().checked_rem(one_in) == Some(0)
    }

    pub fn byte(&mut self) -> u8 {
        u8::try_from(self.next() & 0xff).unwrap()
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.byte()).collect()
    }

    pub fn blob(&mut self, max: usize) -> Vec<u8> {
        let len = self.below(max + 1);
        self.bytes(len)
    }

    pub fn number(&mut self) -> u64 {
        match self.below(4) {
            0 => self.next() % 200,
            1 => self.next() % 100_000,
            2 => self.next(),
            _ => u64::from(u32::try_from(self.next() & 0xffff_ffff).unwrap()),
        }
    }

    pub fn small(&mut self) -> u32 {
        u32::try_from(self.number() & 0xffff_ffff).unwrap()
    }

    pub fn text(&mut self, max_bytes: usize) -> String {
        const ALPHABET: [char; 12] = ['a', 'Z', '0', '-', '_', '.', '/', ' ', 'é', 'ß', '漢', '😀'];
        let mut out = String::new();
        let target = self.below(max_bytes + 1);
        while out.len() < target {
            let next = ALPHABET[self.below(ALPHABET.len())];
            if out.len() + next.len_utf8() > max_bytes {
                break;
            }
            out.push(next);
        }
        out
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

pub fn spool() -> SpoolStats {
    SpoolStats {
        pending_records: 12,
        pending_bytes: 5_400,
        dropped_records: 300,
        dropped_bytes: 131_072,
        oldest_pending_ms: 1_700_000_000_000,
        rejected_records: 2,
    }
}

pub fn hello() -> Hello {
    Hello {
        protocol_min: 1,
        protocol_max: 2,
        agent_version: "0.1.0-alpha.3".to_owned(),
        boot_id: "19b2c3d4e5f-1a2b-0".to_owned(),
        sent_at_ms: 1_700_000_000_000,
        resource: [
            ("host.name".to_owned(), "node-1".to_owned()),
            ("os.type".to_owned(), "linux".to_owned()),
        ]
        .into(),
        capabilities: vec!["case_file".to_owned(), "status".to_owned()],
        spool: spool(),
    }
}

pub fn welcome() -> Welcome {
    Welcome {
        protocol: 1,
        hub_version: "0.1.0-alpha.3".to_owned(),
        session_id: 77,
        server_time_ms: 1_700_000_000_250,
        limits: Limits::default(),
        window: 4,
        keepalive_ms: 15_000,
        renew_recommended: true,
    }
}

pub fn record(kind: RecordKind, seq: u64, payload: &[u8]) -> Record {
    Record {
        kind,
        schema: 2,
        boot_id: "19b2c3d4e5f-1a2b-0".to_owned(),
        seq,
        at_ms: 1_700_000_000_000 + seq,
        content_type: "application/json".to_owned(),
        payload: payload.to_vec(),
        id: String::new(),
    }
}

pub fn batch() -> Batch {
    let mut status = record(RecordKind::Status, 0, br#"{"state":"ok"}"#);
    "status".clone_into(&mut status.id);
    let mut case_file = record(RecordKind::CaseFile, 0, &[0, 1, 2, 254, 255]);
    "application/octet-stream".clone_into(&mut case_file.content_type);
    "case-7".clone_into(&mut case_file.id);
    Batch {
        batch_id: 9,
        records: vec![
            record(RecordKind::Finding, 41, br#"{"rule":"memory.available.low"}"#),
            record(RecordKind::Incident, 300, br#"{"change":"opened"}"#),
            status,
            case_file,
        ],
        spool: spool(),
    }
}

pub fn ack() -> Ack {
    Ack {
        batch_id: 9,
        outcome: Outcome::Accepted,
        accepted: 2,
        duplicates: 1,
        rejected: vec![Rejection { index: 3, code: ErrorCode::UnsupportedSchema }],
        retry_after_ms: 0,
        window: 4,
    }
}

pub fn error_frame() -> ErrorFrame {
    ErrorFrame {
        code: ErrorCode::VersionUnsupported,
        message: "no common protocol version".to_owned(),
        retry_after_ms: 60_000,
        supported_min: 1,
        supported_max: 1,
        fatal: true,
    }
}

pub fn samples() -> Vec<(&'static str, Message)> {
    vec![
        ("hello", Message::Hello(hello())),
        ("welcome", Message::Welcome(welcome())),
        ("error", Message::Error(error_frame())),
        ("batch", Message::Batch(batch())),
        ("ack", Message::Ack(ack())),
        ("ping", Message::Ping(Heartbeat { nonce: 4_000_000_000 })),
        ("pong", Message::Pong(Heartbeat { nonce: 4_000_000_000 })),
        ("goodbye", Message::Goodbye(Goodbye { reason: "shutting down".to_owned() })),
        (
            "renew-request",
            Message::RenewRequest(RenewRequest { public_key: vec![4; 65], proof: vec![48; 71] }),
        ),
        (
            "renew-response",
            Message::RenewResponse(RenewResponse {
                certificate: vec![48; 300],
                not_after_ms: 1_702_592_000_000,
                renew_after_ms: 1_701_700_000_000,
            }),
        ),
        (
            "enroll-request",
            Message::EnrollRequest(EnrollRequest {
                token: vec![171; 32],
                public_key: vec![4; 65],
                proof: vec![48; 71],
                agent_version: "0.1.0-alpha.3".to_owned(),
                display_name: "node-1".to_owned(),
            }),
        ),
        (
            "enroll-response",
            Message::EnrollResponse(EnrollResponse {
                certificate: vec![48; 400],
                ca_certificate: vec![48; 380],
                host_id: "h-4f2a9c".to_owned(),
                tenant: "acme".to_owned(),
                not_after_ms: 1_702_592_000_000,
                renew_after_ms: 1_701_700_000_000,
            }),
        ),
    ]
}

pub fn random_record(rng: &mut Rng, limits: &Limits) -> Record {
    let kind = rng.pick(&[
        RecordKind::Unspecified,
        RecordKind::Finding,
        RecordKind::Incident,
        RecordKind::Status,
        RecordKind::CaseFile,
        RecordKind::Unknown(77),
    ]);
    let cap = usize::try_from(limits.max_record_bytes).unwrap().min(400);
    Record {
        kind,
        schema: rng.small(),
        boot_id: rng.text(40),
        seq: rng.number(),
        at_ms: rng.number(),
        content_type: rng.text(30),
        payload: rng.blob(cap),
        id: rng.text(40),
    }
}

pub fn random_message(rng: &mut Rng, limits: &Limits) -> Message {
    match rng.below(12) {
        0 => Message::Hello(Hello {
            protocol_min: rng.small(),
            protocol_max: rng.small(),
            agent_version: rng.text(64),
            boot_id: rng.text(128),
            sent_at_ms: rng.number(),
            resource: (0..rng.below(12)).map(|_| (rng.text(60), rng.text(200))).collect(),
            capabilities: (0..rng.below(10)).map(|_| rng.text(60)).collect(),
            spool: SpoolStats {
                pending_records: rng.number(),
                pending_bytes: rng.number(),
                dropped_records: rng.number(),
                dropped_bytes: rng.number(),
                oldest_pending_ms: rng.number(),
                rejected_records: rng.number(),
            },
        }),
        1 => Message::Welcome(Welcome {
            protocol: rng.small(),
            hub_version: rng.text(64),
            session_id: rng.number(),
            server_time_ms: rng.number(),
            limits: Limits {
                max_frame_bytes: rng.small(),
                max_batch_records: rng.small(),
                max_record_bytes: rng.small(),
                max_case_file_bytes: rng.small(),
            },
            window: rng.small(),
            keepalive_ms: rng.small(),
            renew_recommended: rng.chance(2),
        }),
        2 => Message::Error(ErrorFrame {
            code: ErrorCode::from_code(rng.small() % 20),
            message: rng.text(500),
            retry_after_ms: rng.small(),
            supported_min: rng.small(),
            supported_max: rng.small(),
            fatal: rng.chance(2),
        }),
        3 => Message::Batch(Batch {
            batch_id: rng.number(),
            records: (0..rng.below(9)).map(|_| random_record(rng, limits)).collect(),
            spool: SpoolStats { pending_records: rng.number(), ..SpoolStats::default() },
        }),
        4 => Message::Ack(Ack {
            batch_id: rng.number(),
            outcome: Outcome::from_code(rng.small() % 6),
            accepted: rng.small(),
            duplicates: rng.small(),
            rejected: (0..rng.below(9))
                .map(|_| Rejection {
                    index: rng.small(),
                    code: ErrorCode::from_code(rng.small() % 20),
                })
                .collect(),
            retry_after_ms: rng.small(),
            window: rng.small(),
        }),
        5 => Message::Ping(Heartbeat { nonce: rng.number() }),
        6 => Message::Pong(Heartbeat { nonce: rng.number() }),
        7 => Message::Goodbye(Goodbye { reason: rng.text(256) }),
        8 => {
            Message::RenewRequest(RenewRequest { public_key: rng.blob(256), proof: rng.blob(256) })
        }
        9 => Message::RenewResponse(RenewResponse {
            certificate: rng.blob(599),
            not_after_ms: rng.number(),
            renew_after_ms: rng.number(),
        }),
        10 => Message::EnrollRequest(EnrollRequest {
            token: rng.blob(128),
            public_key: rng.blob(256),
            proof: rng.blob(256),
            agent_version: rng.text(64),
            display_name: rng.text(64),
        }),
        _ => Message::EnrollResponse(EnrollResponse {
            certificate: rng.blob(599),
            ca_certificate: rng.blob(599),
            host_id: rng.text(64),
            tenant: rng.text(64),
            not_after_ms: rng.number(),
            renew_after_ms: rng.number(),
        }),
    }
}
