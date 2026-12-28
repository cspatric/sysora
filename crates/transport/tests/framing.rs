#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use support::Rng;
use sysora_protocol::{Ack, Batch, FrameType, Hello, Limits, Message, Outcome, Record, RecordKind};
use sysora_transport::fault::{Direction, Fault, FaultyLink};
use sysora_transport::memory::memory_pair;
use sysora_transport::proxy::FaultProxy;
use sysora_transport::{Link, StreamLink, TransportError};

fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    (client, server)
}

fn batch(id: u64, payload: usize) -> Message {
    Message::Batch(Batch {
        batch_id: id,
        records: vec![Record {
            kind: RecordKind::Finding,
            seq: id,
            payload: vec![7; payload],
            ..Record::default()
        }],
        ..Batch::default()
    })
}

#[test]
fn a_frame_split_across_reads_and_timeouts_is_reassembled() {
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    let frame = batch(5, 3000).encode(&Limits::default()).unwrap();
    for cut in [0, 3, 6, 100, frame.len() - 1] {
        if cut > 0 {
            writer.write_all(&frame[..cut]).unwrap();
            writer.flush().unwrap();
            assert!(matches!(
                link.receive(Some(Duration::from_millis(60))),
                Err(TransportError::Timeout)
            ));
            writer.write_all(&frame[cut..]).unwrap();
        } else {
            assert!(matches!(
                link.receive(Some(Duration::from_millis(30))),
                Err(TransportError::Timeout)
            ));
            writer.write_all(&frame).unwrap();
        }
        let message = link.receive(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(message, batch(5, 3000));
    }
    assert_eq!(link.received_bytes(), u64::try_from(frame.len() * 5).unwrap());
}

#[test]
fn many_frames_in_one_write_are_read_one_by_one() {
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    let mut bytes = Vec::new();
    for id in 1..=20 {
        bytes.extend(
            batch(id, usize::try_from(id).unwrap() * 10).encode(&Limits::default()).unwrap(),
        );
    }
    writer.write_all(&bytes).unwrap();
    for id in 1..=20 {
        assert_eq!(
            link.receive(Some(Duration::from_secs(2))).unwrap(),
            batch(id, usize::try_from(id).unwrap() * 10)
        );
    }
}

#[test]
fn an_oversized_header_is_refused_before_the_payload_is_read() {
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    let header = sysora_protocol::FrameHeader {
        frame_type: FrameType::Batch.code(),
        flags: 0,
        length: 2 << 20,
    };
    writer.write_all(&header.encode()).unwrap();
    let error = link.receive(Some(Duration::from_secs(2))).unwrap_err();
    assert!(
        matches!(error, TransportError::Decode(sysora_protocol::DecodeError::FrameTooLarge { .. })),
        "{error}"
    );
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    writer.write_all(&[250, 0, 0, 0, 0, 1, 0]).unwrap();
    assert!(matches!(link.receive(Some(Duration::from_secs(2))), Err(TransportError::Decode(_))));
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    writer.write_all(&[FrameType::Ping.code(), 1, 0, 0, 0, 0]).unwrap();
    assert!(matches!(link.receive(Some(Duration::from_secs(2))), Err(TransportError::Decode(_))));
}

#[test]
fn a_peer_that_closes_mid_frame_ends_the_link() {
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    let frame = batch(1, 500).encode(&Limits::default()).unwrap();
    writer.write_all(&frame[..frame.len() / 2]).unwrap();
    drop(writer);
    assert!(matches!(link.receive(Some(Duration::from_secs(2))), Err(TransportError::Closed)));
}

#[test]
fn random_garbage_on_the_wire_never_panics_the_reader() {
    let mut rng = Rng::new(0xabcd_0001);
    for _ in 0..40 {
        let (mut writer, reader) = tcp_pair();
        let mut link = StreamLink::new(reader, Limits::default());
        let len = rng.below(300);
        let garbage = rng.bytes(len);
        let _ = writer.write_all(&garbage);
        drop(writer);
        while link.receive(Some(Duration::from_millis(200))).is_ok() {}
    }
}

#[test]
fn the_receive_buffer_grows_only_with_the_bytes_that_arrive() {
    let (mut writer, reader) = tcp_pair();
    let mut link = StreamLink::new(reader, Limits::default());
    let header = sysora_protocol::FrameHeader {
        frame_type: FrameType::Batch.code(),
        flags: 0,
        length: 1 << 20,
    };
    writer.write_all(&header.encode()).unwrap();
    writer.write_all(&[0; 100]).unwrap();
    assert!(matches!(link.receive(Some(Duration::from_millis(100))), Err(TransportError::Timeout)));
    drop(writer);
    assert!(matches!(link.receive(Some(Duration::from_secs(2))), Err(TransportError::Closed)));
}

#[test]
fn memory_links_carry_messages_through_the_codec() {
    let (mut left, mut right) = memory_pair(Limits::default());
    left.send(&Message::Hello(Hello { boot_id: "boot".to_owned(), ..Hello::default() })).unwrap();
    assert!(
        matches!(right.receive(Some(Duration::from_secs(1))).unwrap(), Message::Hello(hello) if hello.boot_id == "boot")
    );
    assert!(matches!(right.receive(Some(Duration::from_millis(10))), Err(TransportError::Timeout)));
    let tight = Limits {
        max_frame_bytes: 70_000,
        max_batch_records: 8,
        max_record_bytes: 65_536,
        max_case_file_bytes: 65_536,
    };
    left.set_limits(tight);
    assert!(left.send(&batch(1, 60_000)).is_ok());
    assert!(
        left.send(&Message::Batch(Batch {
            records: vec![Record { payload: vec![0; 65_537], ..Record::default() }; 1],
            ..Batch::default()
        }))
        .is_err()
    );
    left.close();
    assert!(matches!(right.receive(Some(Duration::from_secs(1))).unwrap(), Message::Batch(_)));
    assert!(matches!(right.receive(Some(Duration::from_secs(1))), Err(TransportError::Closed)));
    assert!(matches!(left.send(&batch(2, 1)), Err(TransportError::Closed)));
}

fn ack(id: u64) -> Message {
    Message::Ack(Ack { batch_id: id, outcome: Outcome::Accepted, accepted: 1, ..Ack::default() })
}

fn ids(link: &mut impl Link, count: usize) -> Vec<u64> {
    (0..count)
        .map(|_| match link.receive(Some(Duration::from_millis(200))).unwrap() {
            Message::Batch(batch) => batch.batch_id,
            Message::Ack(ack) => ack.batch_id,
            other => panic!("unexpected {}", other.frame_type().name()),
        })
        .collect()
}

#[test]
fn the_fault_link_drops_duplicates_holds_and_disconnects() {
    let script = |direction: Direction, index: u64, _: &Message| match (direction, index) {
        (Direction::Outgoing, 2) => Fault::Drop,
        (Direction::Outgoing, 3) => Fault::Duplicate,
        (Direction::Outgoing, 4) => Fault::Hold,
        (Direction::Outgoing, 7) => Fault::Disconnect,
        _ => Fault::Pass,
    };
    let (left, mut right) = memory_pair(Limits::default());
    let mut faulty = FaultyLink::new(left, script);
    for id in 1..=6 {
        faulty.send(&batch(id, 1)).unwrap();
    }
    assert_eq!(ids(&mut right, 6), vec![1, 3, 3, 5, 4, 6]);
    assert!(faulty.send(&batch(7, 1)).is_err());
    assert!(matches!(faulty.send(&batch(8, 1)), Err(TransportError::Closed)));
    assert!(matches!(right.receive(Some(Duration::from_millis(100))), Err(TransportError::Closed)));
}

#[test]
fn the_fault_link_reorders_and_drops_incoming_messages() {
    let script = |direction: Direction, index: u64, _: &Message| match (direction, index) {
        (Direction::Incoming, 1) => Fault::Hold,
        (Direction::Incoming, 3) => Fault::Drop,
        (Direction::Incoming, 4) => Fault::Duplicate,
        _ => Fault::Pass,
    };
    let (mut left, right) = memory_pair(Limits::default());
    let mut faulty = FaultyLink::new(right, script);
    for id in 1..=5 {
        left.send(&ack(id)).unwrap();
    }
    assert_eq!(ids(&mut faulty, 5), vec![2, 1, 4, 4, 5]);
}

#[test]
fn the_proxy_forwards_delays_holds_and_cuts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = listener.local_addr().unwrap();
    let echo = thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            thread::spawn(move || {
                let mut buffer = [0_u8; 256];
                loop {
                    match std::io::Read::read(&mut stream, &mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if stream.write_all(&buffer[..read]).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    let proxy = FaultProxy::start(target).unwrap();
    let round_trip = |bytes: &[u8], wait: Duration| -> Option<Vec<u8>> {
        let mut stream = TcpStream::connect(proxy.address()).unwrap();
        stream.set_read_timeout(Some(wait)).unwrap();
        stream.write_all(bytes).unwrap();
        let mut out = vec![0_u8; bytes.len()];
        std::io::Read::read_exact(&mut stream, &mut out).ok().map(|()| out)
    };
    assert_eq!(round_trip(b"hello", Duration::from_secs(2)).unwrap(), b"hello");
    proxy.set_partitioned(true);
    assert!(round_trip(b"held", Duration::from_millis(300)).is_none());
    proxy.set_partitioned(false);
    proxy.set_cut_after(Some(4));
    assert!(round_trip(b"too long to pass", Duration::from_millis(500)).is_none());
    assert_eq!(proxy.connections(), 3);
    assert!(proxy.forwarded_bytes() >= 5);
    drop(proxy);
    drop(echo);
}
