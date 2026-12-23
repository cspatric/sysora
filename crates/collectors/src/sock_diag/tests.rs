use std::collections::VecDeque;
use std::io;
use std::os::unix::net::UnixDatagram;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sysora_telemetry::{CapabilityState, Reason, ReasonCode, Sample};

use super::parse::{DiagError, Progress, STATES, Tally, absorb};
use super::wire::{AF_INET, AF_INET6, KernelWire, RECEIVE_BUFFER, Wire, request};
use super::{SockDiagCollector, SockDiagSettings};
use crate::testing::{FakeHost, has, value, value_where};
use crate::{CollectContext, CollectError, Collector, Note};

const ESTABLISHED: usize = 0;
const TIME_WAIT: usize = 5;
const LISTEN: usize = 9;

const GOLDEN_LISTEN: &str = "740000001400020001000000ed7d2200020a0000bc8f00007f00000100000000000000000000000000000000000000000000000000000000000000000260000000000000000000000000000005000000e803000020436b0005000800000000000c0015006a4e0000000000000600160052000000";
const GOLDEN_CLIENT: &str = "740000001400020001000000ed7d220002010000b2d2bc8f7f0000010000000000000000000000007f000001000000000000000000000000000000005260000000000000000000000000000000000000e803000021436b0005000800000000000c0015006a4e0000000000000600160052000000";
const GOLDEN_SERVER: &str = "740000001400020001000000ed7d220002010000bc8fb2d27f0000010000000000000000000000007f000001000000000000000000000000000000005f60000000000000000000006400000000000000e803000022436b0005000800000000000c0015006a4e0000000000000600160052000000";
const GOLDEN_TIME_WAIT: &str = "580000001400020001000000ed7d220002060300d76abc8f7f0000010000000000000000000000007f000001000000000000000000000000000000005d6000000000000088e9000000000000000000000000000000000000";
const GOLDEN_DONE: &str = "140000000300020001000000ed7d220000000000";
const GOLDEN_DONE_NO_ENTRY: &str = "14000000030002000100000078802200feffffff";
const GOLDEN_ERROR: &str =
    "5c000000020000000100000078802200eaffffff4800000014000103010000000000000063060000ffffffff";

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

fn golden_error() -> Vec<u8> {
    let mut message = bytes(GOLDEN_ERROR);
    message.extend_from_slice(&[0_u8; 48]);
    message
}

fn golden_stream() -> Vec<u8> {
    [GOLDEN_LISTEN, GOLDEN_CLIENT, GOLDEN_SERVER, GOLDEN_TIME_WAIT, GOLDEN_DONE]
        .iter()
        .flat_map(|hex| bytes(hex))
        .collect()
}

fn message(kind: u16, flags: u16, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(16 + payload.len()).unwrap();
    let mut message = Vec::new();
    message.extend_from_slice(&length.to_ne_bytes());
    message.extend_from_slice(&kind.to_ne_bytes());
    message.extend_from_slice(&flags.to_ne_bytes());
    message.extend_from_slice(&1_u32.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(payload);
    message.resize(message.len().next_multiple_of(4), 0);
    message
}

fn record_with(state: u8, retrans: u8, rqueue: u32, wqueue: u32, flags: u16) -> Vec<u8> {
    let mut payload = vec![0_u8; 72];
    payload[0] = 2;
    payload[1] = state;
    payload[3] = retrans;
    payload[56..60].copy_from_slice(&rqueue.to_ne_bytes());
    payload[60..64].copy_from_slice(&wqueue.to_ne_bytes());
    message(20, flags, &payload)
}

fn record(state: u8, rqueue: u32, wqueue: u32) -> Vec<u8> {
    record_with(state, 0, rqueue, wqueue, 2)
}

fn done() -> Vec<u8> {
    message(3, 2, &0_i32.to_ne_bytes())
}

fn done_with_errno(errno: i32) -> Vec<u8> {
    message(3, 2, &(-errno).to_ne_bytes())
}

fn error_with_errno(errno: i32) -> Vec<u8> {
    let mut payload = (-errno).to_ne_bytes().to_vec();
    payload.extend_from_slice(&[0_u8; 16]);
    message(2, 0, &payload)
}

fn tally_of(data: &[u8]) -> (Result<Progress, DiagError>, Tally) {
    let mut tally = Tally::default();
    let progress = absorb(data, &mut tally, 1_000_000);
    (progress, tally)
}

fn states(counts: &[(usize, u64)]) -> [u64; STATES] {
    let mut states = [0_u64; STATES];
    for (index, count) in counts {
        states[*index] = *count;
    }
    states
}

#[cfg(target_endian = "little")]
#[test]
fn messages_captured_from_the_kernel_are_counted_by_state() {
    assert_eq!(bytes(GOLDEN_LISTEN).len(), 116);
    assert_eq!(bytes(GOLDEN_TIME_WAIT).len(), 88);
    assert_eq!(golden_error().len(), 92);
    let (progress, tally) = tally_of(&bytes(GOLDEN_LISTEN));
    assert_eq!(progress, Ok(Progress::More));
    assert_eq!(tally, Tally { states: states(&[(LISTEN, 1)]), sockets: 1, ..Tally::default() });
    let (_, tally) = tally_of(&bytes(GOLDEN_CLIENT));
    assert_eq!(
        tally,
        Tally { states: states(&[(ESTABLISHED, 1)]), sockets: 1, ..Tally::default() }
    );
    let (_, tally) = tally_of(&bytes(GOLDEN_SERVER));
    assert_eq!(
        tally,
        Tally {
            states: states(&[(ESTABLISHED, 1)]),
            recv_bytes: 100,
            max_recv: 100,
            sockets: 1,
            ..Tally::default()
        }
    );
    let (_, tally) = tally_of(&bytes(GOLDEN_TIME_WAIT));
    assert_eq!(tally, Tally { states: states(&[(TIME_WAIT, 1)]), sockets: 1, ..Tally::default() });
}

#[cfg(target_endian = "little")]
#[test]
fn a_whole_dump_captured_from_the_kernel_ends_at_its_done_message() {
    let (progress, tally) = tally_of(&golden_stream());
    assert_eq!(progress, Ok(Progress::Done));
    assert_eq!(
        tally,
        Tally {
            states: states(&[(ESTABLISHED, 2), (TIME_WAIT, 1), (LISTEN, 1)]),
            recv_bytes: 100,
            max_recv: 100,
            sockets: 4,
            ..Tally::default()
        }
    );
}

#[cfg(target_endian = "little")]
#[test]
fn errors_captured_from_the_kernel_carry_their_error_number() {
    let (progress, tally) = tally_of(&golden_error());
    assert_eq!(progress, Err(DiagError::Kernel(22)));
    assert_eq!(tally, Tally::default());
    let (progress, _) = tally_of(&bytes(GOLDEN_DONE_NO_ENTRY));
    assert_eq!(progress, Err(DiagError::Kernel(2)));
}

#[test]
fn the_query_names_the_family_asks_for_tcp_and_every_state() {
    let query = request(AF_INET6, 7);
    assert_eq!(query.len(), 72);
    assert_eq!(u32::from_ne_bytes(query[0..4].try_into().unwrap()), 72);
    assert_eq!(u16::from_ne_bytes(query[4..6].try_into().unwrap()), 20);
    assert_eq!(u16::from_ne_bytes(query[6..8].try_into().unwrap()), 0x0301);
    assert_eq!(u32::from_ne_bytes(query[8..12].try_into().unwrap()), 7);
    assert_eq!(u32::from_ne_bytes(query[12..16].try_into().unwrap()), 0);
    assert_eq!(query[16..20], [10, 6, 0, 0]);
    assert_eq!(u32::from_ne_bytes(query[20..24].try_into().unwrap()), u32::MAX);
    assert!(query[24..].iter().all(|byte| *byte == 0));
    assert_eq!(request(AF_INET, 1)[16], 2);
}

#[test]
fn a_listener_with_a_full_accept_queue_is_counted_apart_from_the_byte_queues() {
    let mut data = record(10, 128, 128);
    data.extend(record(10, 3, 128));
    data.extend(record(10, 0, 0));
    data.extend(record(1, 40, 50));
    let (progress, tally) = tally_of(&data);
    assert_eq!(progress, Ok(Progress::More));
    assert_eq!(tally.states, states(&[(LISTEN, 3), (ESTABLISHED, 1)]));
    assert_eq!(tally.listen_full, 1);
    assert_eq!((tally.recv_bytes, tally.send_bytes), (40, 50));
    assert_eq!((tally.max_recv, tally.max_send), (40, 50));
}

#[test]
fn a_pending_retransmission_marks_a_socket_as_retransmitting() {
    let mut data = record_with(1, 3, 0, 900, 2);
    data.extend(record_with(1, 0, 0, 0, 2));
    data.extend(record_with(4, 1, 0, 10, 2));
    let (_, tally) = tally_of(&data);
    assert_eq!(tally.retransmitting, 2);
    assert_eq!(tally.send_bytes, 910);
    assert_eq!(tally.max_send, 900);
}

#[test]
fn queue_sizes_add_up_without_wrapping() {
    let mut data = record(1, u32::MAX, u32::MAX);
    data.extend(record(1, u32::MAX, u32::MAX));
    let (_, tally) = tally_of(&data);
    assert_eq!(tally.recv_bytes, 2 * u64::from(u32::MAX));
    assert_eq!(tally.max_recv, u64::from(u32::MAX));
}

#[test]
fn records_that_cannot_be_trusted_are_dropped_and_counted() {
    let mut data = Vec::new();
    data.extend(record(0, 1, 1));
    data.extend(record(12, 1, 1));
    data.extend(record(255, 1, 1));
    data.extend(message(20, 2, &[0_u8; 71]));
    data.extend(message(20, 2, &[]));
    data.extend(message(99, 2, &[0_u8; 72]));
    data.extend(record(1, 5, 6));
    let (progress, tally) = tally_of(&data);
    assert_eq!(progress, Ok(Progress::More));
    assert_eq!(tally.dropped, 6);
    assert_eq!(tally.sockets, 1);
    assert_eq!(tally.states, states(&[(ESTABLISHED, 1)]));
    assert_eq!((tally.recv_bytes, tally.send_bytes), (5, 6));
}

#[test]
fn a_noop_and_a_positive_acknowledgement_change_nothing() {
    let mut data = message(1, 0, &[]);
    data.extend(message(2, 0, &0_i32.to_ne_bytes()));
    data.extend(record(1, 0, 0));
    let (progress, tally) = tally_of(&data);
    assert_eq!(progress, Ok(Progress::More));
    assert_eq!(tally.sockets, 1);
    assert_eq!(tally.dropped, 0);
}

#[test]
fn an_error_message_or_a_done_message_with_an_error_number_stops_the_dump() {
    let mut data = record(1, 0, 0);
    data.extend(error_with_errno(1));
    data.extend(record(1, 0, 0));
    let (progress, tally) = tally_of(&data);
    assert_eq!(progress, Err(DiagError::Kernel(1)));
    assert_eq!(tally.sockets, 1);
    let (progress, _) = tally_of(&done_with_errno(95));
    assert_eq!(progress, Err(DiagError::Kernel(95)));
    let (progress, _) = tally_of(&done());
    assert_eq!(progress, Ok(Progress::Done));
    let (progress, _) = tally_of(&message(3, 2, &[]));
    assert_eq!(progress, Ok(Progress::Done));
    let (progress, _) = tally_of(&message(2, 0, &[1, 2]));
    assert_eq!(progress, Err(DiagError::Truncated));
}

#[test]
fn lengths_that_cannot_be_right_are_refused() {
    let mut zero = record(1, 0, 0);
    zero[0..4].copy_from_slice(&0_u32.to_ne_bytes());
    assert_eq!(tally_of(&zero).0, Err(DiagError::BadLength));
    let mut short = record(1, 0, 0);
    short[0..4].copy_from_slice(&15_u32.to_ne_bytes());
    assert_eq!(tally_of(&short).0, Err(DiagError::BadLength));
    let mut beyond = record(1, 0, 0);
    beyond[0..4].copy_from_slice(&89_u32.to_ne_bytes());
    assert_eq!(tally_of(&beyond).0, Err(DiagError::Truncated));
    let mut huge = record(1, 0, 0);
    huge[0..4].copy_from_slice(&u32::MAX.to_ne_bytes());
    assert_eq!(tally_of(&huge).0, Err(DiagError::Truncated));
    for cut in 1..16 {
        let mut data = record(1, 0, 0);
        data.extend_from_slice(&record(1, 0, 0)[..cut]);
        assert_eq!(tally_of(&data).0, Err(DiagError::Truncated), "{cut} stray bytes");
    }
    let mut zeros = record(1, 0, 0);
    zeros.extend_from_slice(&[0_u8; 8]);
    assert_eq!(tally_of(&zeros).0, Err(DiagError::BadLength));
    assert_eq!(tally_of(&[]).0, Ok(Progress::More));
}

#[test]
fn a_dump_that_the_kernel_marks_as_interrupted_is_remembered() {
    let mut data = record_with(1, 0, 0, 0, 2);
    data.extend(record_with(1, 0, 0, 0, 2 | 0x10));
    let (progress, tally) = tally_of(&data);
    assert_eq!(progress, Ok(Progress::More));
    assert!(tally.interrupted);
    assert_eq!(tally.sockets, 2);
    assert!(!tally_of(&record(1, 0, 0)).1.interrupted);
}

#[test]
fn the_limit_stops_the_walk_before_the_record_that_would_exceed_it() {
    let mut data = Vec::new();
    for _ in 0..5 {
        data.extend(record(1, 1, 1));
    }
    let mut tally = Tally::default();
    assert_eq!(absorb(&data, &mut tally, 3), Ok(Progress::Stop));
    assert!(tally.limit_hit);
    assert_eq!(tally.sockets, 3);
    let mut exact = Tally::default();
    assert_eq!(absorb(&data[..3 * 88], &mut exact, 3), Ok(Progress::More));
    assert!(!exact.limit_hit);
    assert_eq!(exact.sockets, 3);
}

#[test]
fn messages_that_are_dropped_count_toward_the_limit_too() {
    let mut data = Vec::new();
    for _ in 0..10 {
        data.extend(message(77, 2, &[0_u8; 4]));
    }
    let mut tally = Tally::default();
    assert_eq!(absorb(&data, &mut tally, 4), Ok(Progress::Stop));
    assert_eq!(tally.dropped, 4);
    assert!(tally.limit_hit);
}

struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn mangled_and_random_input_never_panics_or_counts_more_than_it_holds() {
    let stream = golden_stream();
    for cut in 0..=stream.len() {
        let (_, tally) = tally_of(&stream[..cut]);
        assert!(usize::try_from(tally.sockets).unwrap() <= cut / 16);
    }
    for index in 0..stream.len() {
        for byte in [0x00, 0x01, 0x7f, 0x80, 0xff] {
            let mut data = stream.clone();
            data[index] = byte;
            let (_, tally) = tally_of(&data);
            assert!(usize::try_from(tally.sockets).unwrap() <= data.len() / 16);
        }
    }
    let mut generator = Generator(0x2545_f491_4f6c_dd1d);
    for _ in 0..3_000 {
        let length = usize::try_from(generator.next() % 400).unwrap();
        let data: Vec<u8> =
            (0..length).map(|_| u8::try_from(generator.next() & 0xff).unwrap()).collect();
        let (_, tally) = tally_of(&data);
        assert!(usize::try_from(tally.sockets).unwrap() <= length / 16);
    }
}

type Reply = io::Result<Vec<u8>>;

struct Script {
    replies: VecDeque<Reply>,
    sent: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Wire for Script {
    fn send(&mut self, request: &[u8]) -> io::Result<()> {
        self.sent.lock().unwrap().push(request.to_vec());
        Ok(())
    }

    fn receive(&mut self, buffer: &mut [u8], _deadline: Instant) -> io::Result<usize> {
        match self.replies.pop_front() {
            Some(Ok(data)) => {
                buffer[..data.len()].copy_from_slice(&data);
                Ok(data.len())
            }
            Some(Err(error)) => Err(error),
            None => Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    }
}

struct Rig {
    collector: SockDiagCollector,
    sent: Arc<Mutex<Vec<Vec<u8>>>>,
    opened: Arc<AtomicUsize>,
}

fn rigged(rounds: Vec<Vec<Reply>>, change: impl FnOnce(&mut SockDiagSettings)) -> Rig {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let opened = Arc::new(AtomicUsize::new(0));
    let mut queue: VecDeque<Vec<Reply>> = rounds.into();
    let (log, counter) = (Arc::clone(&sent), Arc::clone(&opened));
    let open = Box::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        let replies =
            queue.pop_front().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        Ok(Box::new(Script { replies: replies.into(), sent: Arc::clone(&log) }) as Box<dyn Wire>)
    });
    let mut settings = SockDiagSettings::default();
    change(&mut settings);
    Rig { collector: SockDiagCollector::with_opener(settings, open), sent, opened }
}

fn failing_to_open(error: io::ErrorKind) -> SockDiagCollector {
    SockDiagCollector::with_opener(
        SockDiagSettings::default(),
        Box::new(move || Err(io::Error::from(error))),
    )
}

fn dumped(records: &[Vec<u8>]) -> Vec<u8> {
    let mut data = records.concat();
    data.extend(done());
    data
}

#[derive(Default)]
struct Taken {
    signals: Vec<String>,
    degradations: Vec<Reason>,
}

fn taken(context: &CollectContext<'_>) -> Taken {
    let mut found = Taken::default();
    for note in context.notes().take() {
        match note {
            Note::Signal { key, .. } => found.signals.push(key.name().to_owned()),
            Note::Degrade(reason) => found.degradations.push(reason),
            Note::Interrupt { .. } => {}
        }
    }
    found
}

fn run(rig: &mut Rig, host: &FakeHost, seconds: u64) -> (Vec<Sample>, Taken) {
    let context = host.context(seconds);
    let samples = rig.collector.collect(&context).unwrap();
    (samples, taken(&context))
}

fn failure(collector: &mut SockDiagCollector) -> CollectError {
    let host = FakeHost::new();
    collector.collect(&host.context(0)).unwrap_err()
}

fn same(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} is not {expected}");
}

fn sockets(samples: &[Sample], state: &str) -> f64 {
    value_where(samples, "net.tcp_diag_sockets", "state", state)
}

#[test]
fn a_complete_round_reports_every_state_the_queues_and_both_families() {
    let v4 = Ok(dumped(&[record(1, 10, 20), record(1, 5, 0), record(10, 0, 128), record(6, 0, 0)]));
    let v6 = Ok(dumped(&[record(1, 1, 2), record_with(10, 2, 128, 128, 2)]));
    let mut rig = rigged(vec![vec![v4, v6]], |_| {});
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 3.0);
    same(sockets(&samples, "listen"), 2.0);
    same(sockets(&samples, "time_wait"), 1.0);
    same(sockets(&samples, "syn_sent"), 0.0);
    same(sockets(&samples, "closing"), 0.0);
    assert_eq!(
        samples.iter().filter(|sample| sample.metric.name() == "net.tcp_diag_sockets").count(),
        11
    );
    same(value(&samples, "net.tcp_diag_recv_queue_bytes"), 16.0);
    same(value(&samples, "net.tcp_diag_send_queue_bytes"), 22.0);
    same(value(&samples, "net.tcp_diag_recv_queue_max_bytes"), 10.0);
    same(value(&samples, "net.tcp_diag_send_queue_max_bytes"), 20.0);
    same(value(&samples, "net.tcp_diag_listen_queues_full"), 1.0);
    same(value(&samples, "net.tcp_diag_retransmitting_sockets"), 1.0);
    same(value(&samples, "net.tcp_diag_dropped_total"), 0.0);
    assert_eq!(notes.degradations, Vec::<Reason>::new());
    assert_eq!(notes.signals, Vec::<String>::new());
    let sent = rig.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0][16], AF_INET);
    assert_eq!(sent[1][16], AF_INET6);
}

#[test]
fn a_dump_that_spans_several_datagrams_is_read_to_its_done_message() {
    let first = Ok([record(1, 1, 1), record(1, 1, 1)].concat());
    let second = Ok([record(10, 0, 5), record(6, 0, 0)].concat());
    let third = Ok(dumped(&[record(1, 1, 1)]));
    let mut rig = rigged(vec![vec![first, second, third, Ok(dumped(&[]))]], |_| {});
    let host = FakeHost::new();
    let (samples, _) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 3.0);
    same(sockets(&samples, "listen"), 1.0);
    same(sockets(&samples, "time_wait"), 1.0);
}

#[test]
fn a_large_dump_is_walked_without_keeping_the_sockets() {
    let mut replies: Vec<Reply> = Vec::new();
    let batch: Vec<u8> =
        (0..500).flat_map(|index| record(if index % 2 == 0 { 1 } else { 6 }, 1, 2)).collect();
    for _ in 0..40 {
        replies.push(Ok(batch.clone()));
    }
    replies.push(Ok(dumped(&[])));
    replies.push(Ok(dumped(&[])));
    let mut rig = rigged(vec![replies], |_| {});
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 10_000.0);
    same(sockets(&samples, "time_wait"), 10_000.0);
    same(value(&samples, "net.tcp_diag_recv_queue_bytes"), 20_000.0);
    same(value(&samples, "net.tcp_diag_send_queue_bytes"), 40_000.0);
    assert_eq!(notes.degradations, Vec::<Reason>::new());
}

#[test]
fn a_kernel_without_ipv6_still_reports_the_ipv4_sockets() {
    let v4 = Ok(dumped(&[record(1, 0, 0)]));
    let v6 = Ok(done_with_errno(2));
    let mut rig = rigged(vec![vec![v4, v6]], |_| {});
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 1.0);
    assert_eq!(notes.degradations, Vec::<Reason>::new());
    assert_eq!(rig.sent.lock().unwrap().len(), 2);
}

#[test]
fn a_refusal_of_the_ipv6_dump_that_is_not_about_support_fails_the_round() {
    let v4 = Ok(dumped(&[record(1, 0, 0)]));
    let v6 = Ok(done_with_errno(1));
    let mut rig = rigged(vec![vec![v4, v6]], |_| {});
    let error = failure(&mut rig.collector);
    assert_eq!(error.capability(), (CapabilityState::Denied, ReasonCode::PermissionDenied));
}

#[test]
fn the_error_number_of_a_refused_query_decides_the_capability() {
    let cases = [
        (1, CapabilityState::Denied, ReasonCode::PermissionDenied),
        (13, CapabilityState::Denied, ReasonCode::PermissionDenied),
        (2, CapabilityState::Unsupported, ReasonCode::NotPresent),
        (22, CapabilityState::Unsupported, ReasonCode::NotPresent),
        (95, CapabilityState::Unsupported, ReasonCode::NotPresent),
        (12, CapabilityState::Degraded, ReasonCode::Faulted),
        (100_000, CapabilityState::Degraded, ReasonCode::Faulted),
    ];
    for (errno, state, code) in cases {
        let mut rig = rigged(vec![vec![Ok(done_with_errno(errno))]], |_| {});
        assert_eq!(failure(&mut rig.collector).capability(), (state, code), "errno {errno}");
        let mut rig = rigged(vec![vec![Ok(error_with_errno(errno))]], |_| {});
        assert_eq!(failure(&mut rig.collector).capability(), (state, code), "errno {errno}");
    }
}

#[test]
fn a_socket_that_cannot_be_opened_is_reported_as_the_open_error_says() {
    assert_eq!(
        failure(&mut failing_to_open(io::ErrorKind::PermissionDenied)).capability(),
        (CapabilityState::Denied, ReasonCode::PermissionDenied)
    );
    assert_eq!(
        failure(&mut failing_to_open(io::ErrorKind::Unsupported)).capability(),
        (CapabilityState::Unsupported, ReasonCode::NotPresent)
    );
    assert_eq!(
        failure(&mut failing_to_open(io::ErrorKind::OutOfMemory)).capability(),
        (CapabilityState::Degraded, ReasonCode::Faulted)
    );
}

#[test]
fn a_dump_that_does_not_finish_in_time_is_stuck_and_never_zero() {
    let mut rig = rigged(
        vec![vec![Ok(record(1, 0, 0)), Err(io::Error::from(io::ErrorKind::TimedOut))]],
        |_| {},
    );
    assert_eq!(
        failure(&mut rig.collector).capability(),
        (CapabilityState::Stuck, ReasonCode::DeadlineExceeded)
    );
}

#[test]
fn malformed_data_is_reported_as_malformed() {
    let mut cut = record(1, 0, 0);
    cut.truncate(60);
    let mut rig = rigged(vec![vec![Ok(cut)]], |_| {});
    assert_eq!(
        failure(&mut rig.collector).capability(),
        (CapabilityState::Degraded, ReasonCode::Malformed)
    );
    let mut rig = rigged(vec![vec![Ok(vec![0_u8; 16])]], |_| {});
    assert_eq!(
        failure(&mut rig.collector).capability(),
        (CapabilityState::Degraded, ReasonCode::Malformed)
    );
}

#[test]
fn an_empty_datagram_is_refused_instead_of_waited_for() {
    let mut rig = rigged(vec![vec![Ok(Vec::new())]], |_| {});
    assert_eq!(
        failure(&mut rig.collector).capability(),
        (CapabilityState::Degraded, ReasonCode::Faulted)
    );
}

#[test]
fn a_dump_over_the_limit_reports_partial_counts_as_limited() {
    let v4 =
        Ok([record(1, 1, 1), record(1, 1, 1), record(1, 1, 1), record(1, 1, 1), record(1, 1, 1)]
            .concat());
    let mut rig = rigged(vec![vec![v4]], |settings| settings.max_sockets = 3);
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 3.0);
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("only part"));
    assert_eq!(rig.sent.lock().unwrap().len(), 1);
}

#[test]
fn a_table_that_changed_during_the_dump_is_reported_as_limited() {
    let v4 = Ok(dumped(&[record_with(1, 0, 0, 0, 2 | 0x10)]));
    let mut rig = rigged(vec![vec![v4, Ok(dumped(&[]))]], |_| {});
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    same(sockets(&samples, "established"), 1.0);
    assert_eq!(notes.degradations.len(), 1);
    assert_eq!(notes.degradations[0].code, ReasonCode::Limited);
    assert!(notes.degradations[0].detail.contains("changed"));
}

#[test]
fn records_that_were_dropped_accumulate_from_round_to_round() {
    let first = Ok(dumped(&[record(0, 0, 0), record(1, 0, 0)]));
    let second = Ok(dumped(&[record(0, 0, 0), record(12, 0, 0)]));
    let mut rig = rigged(
        vec![
            vec![first, Ok(dumped(&[]))],
            vec![second, Ok(dumped(&[]))],
            vec![Ok(dumped(&[])), Ok(dumped(&[]))],
        ],
        |_| {},
    );
    let host = FakeHost::new();
    same(value(&run(&mut rig, &host, 0).0, "net.tcp_diag_dropped_total"), 1.0);
    same(value(&run(&mut rig, &host, 10).0, "net.tcp_diag_dropped_total"), 3.0);
    same(value(&run(&mut rig, &host, 20).0, "net.tcp_diag_dropped_total"), 3.0);
}

#[test]
fn every_round_opens_its_own_socket_and_asks_with_a_new_sequence_number() {
    let rounds = vec![
        vec![Ok(dumped(&[record(1, 0, 0)])), Ok(dumped(&[]))],
        vec![Ok(dumped(&[record(1, 0, 0), record(1, 0, 0)])), Ok(dumped(&[]))],
    ];
    let mut rig = rigged(rounds, |_| {});
    let host = FakeHost::new();
    same(sockets(&run(&mut rig, &host, 0).0, "established"), 1.0);
    same(sockets(&run(&mut rig, &host, 10).0, "established"), 2.0);
    assert_eq!(rig.opened.load(Ordering::SeqCst), 2);
    let sent = rig.sent.lock().unwrap();
    let sequences: Vec<u32> =
        sent.iter().map(|query| u32::from_ne_bytes(query[8..12].try_into().unwrap())).collect();
    assert_eq!(sequences, vec![1, 1, 2, 2]);
}

#[test]
fn the_collector_is_named_after_its_kind() {
    let rig = rigged(Vec::new(), |_| {});
    assert_eq!(rig.collector.name(), "sock-diag");
    assert!(format!("{:?}", rig.collector).contains("SockDiagCollector"));
}

#[test]
fn a_round_that_finds_no_sockets_reports_zero_for_every_state() {
    let mut rig = rigged(vec![vec![Ok(dumped(&[])), Ok(dumped(&[]))]], |_| {});
    let host = FakeHost::new();
    let (samples, notes) = run(&mut rig, &host, 0);
    for name in ["established", "listen", "time_wait"] {
        same(sockets(&samples, name), 0.0);
    }
    assert!(has(&samples, "net.tcp_diag_retransmitting_sockets"));
    assert_eq!(notes.degradations.len(), 0);
}

fn wire_pair() -> (KernelWire, UnixDatagram) {
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    (KernelWire::from_descriptor(ours.into()), theirs)
}

#[test]
fn a_datagram_that_fits_is_returned_whole() {
    let (mut wire, peer) = wire_pair();
    peer.send(&[7_u8; 100]).unwrap();
    let mut buffer = vec![0_u8; RECEIVE_BUFFER];
    let length = wire.receive(&mut buffer, Instant::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(length, 100);
    assert!(buffer[..100].iter().all(|byte| *byte == 7));
}

#[test]
fn a_datagram_larger_than_the_buffer_is_refused_and_never_cut() {
    let (mut wire, peer) = wire_pair();
    peer.send(&[7_u8; 100]).unwrap();
    let mut buffer = vec![0_u8; 64];
    let error = wire.receive(&mut buffer, Instant::now() + Duration::from_secs(5)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn waiting_for_a_silent_kernel_ends_at_the_deadline() {
    let (mut wire, _peer) = wire_pair();
    let mut buffer = vec![0_u8; 64];
    let started = Instant::now();
    let error = wire.receive(&mut buffer, Instant::now() + Duration::from_millis(60)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() >= Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(5));
    let past = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
    assert_eq!(wire.receive(&mut buffer, past).unwrap_err().kind(), io::ErrorKind::TimedOut);
}
