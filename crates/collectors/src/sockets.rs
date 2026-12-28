use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use sysora_telemetry::{Labels, Metric, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::error::is_absent_kind;
use crate::input::missing;
use crate::optional_metric::{
    NET_TCP_ACCEPT_QUEUE_MAX, NET_TCP_RECV_QUEUE_BYTES, NET_TCP_RECV_QUEUE_MAX_BYTES,
    NET_TCP_SEND_QUEUE_BYTES, NET_TCP_SEND_QUEUE_MAX_BYTES, NET_TCP_SOCKETS,
    NET_UDP_RECV_QUEUE_BYTES, NET_UDP_RECV_QUEUE_MAX_BYTES, NET_UDP_SOCKETS,
};
use crate::{CollectContext, CollectError, Collector};

pub(crate) const MAX_LINES: usize = 131_072;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const LISTEN: u8 = 0x0a;
const STATES: [(&str, u8); 12] = [
    ("established", 0x01),
    ("syn_sent", 0x02),
    ("syn_recv", 0x03),
    ("fin_wait1", 0x04),
    ("fin_wait2", 0x05),
    ("time_wait", 0x06),
    ("close", 0x07),
    ("close_wait", 0x08),
    ("last_ack", 0x09),
    ("listen", LISTEN),
    ("closing", 0x0b),
    ("new_syn_recv", 0x0c),
];
const TCP_FILES: [&str; 2] = ["net/tcp", "net/tcp6"];
const UDP_FILES: [&str; 2] = ["net/udp", "net/udp6"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) sockets: u64,
    pub(crate) by_state: [u64; 13],
    pub(crate) receive: u64,
    pub(crate) send: u64,
    pub(crate) receive_max: u64,
    pub(crate) send_max: u64,
    pub(crate) accept_max: u64,
    pub(crate) malformed: u64,
    pub(crate) truncated: bool,
}

impl Tally {
    fn add(&mut self, state: u8, send: u64, receive: u64) {
        self.sockets += 1;
        if let Some(slot) = self.by_state.get_mut(usize::from(state)) {
            *slot += 1;
        }
        if state == LISTEN {
            self.accept_max = self.accept_max.max(receive);
            return;
        }
        self.receive = self.receive.saturating_add(receive);
        self.send = self.send.saturating_add(send);
        self.receive_max = self.receive_max.max(receive);
        self.send_max = self.send_max.max(send);
    }

    fn merge(&mut self, other: &Self) {
        self.sockets += other.sockets;
        for (slot, more) in self.by_state.iter_mut().zip(other.by_state) {
            *slot += more;
        }
        self.receive = self.receive.saturating_add(other.receive);
        self.send = self.send.saturating_add(other.send);
        self.receive_max = self.receive_max.max(other.receive_max);
        self.send_max = self.send_max.max(other.send_max);
        self.accept_max = self.accept_max.max(other.accept_max);
        self.malformed += other.malformed;
        self.truncated |= other.truncated;
    }
}

fn socket(line: &str) -> Option<(u8, u64, u64)> {
    let mut tokens = line.split_whitespace();
    let first = tokens.next()?;
    if !first.ends_with(':') {
        return None;
    }
    tokens.next()?;
    tokens.next()?;
    let state = u8::from_str_radix(tokens.next()?, 16).ok()?;
    let (send, receive) = tokens.next()?.split_once(':')?;
    Some((state, u64::from_str_radix(send, 16).ok()?, u64::from_str_radix(receive, 16).ok()?))
}

pub(crate) fn tally(reader: impl BufRead) -> Tally {
    let mut found = Tally::default();
    let mut lines = 0;
    for line in reader.lines() {
        let Ok(line) = line else {
            found.malformed += 1;
            break;
        };
        let Some(first) = line.split_whitespace().next() else { continue };
        if !first.ends_with(':') {
            continue;
        }
        if lines >= MAX_LINES {
            found.truncated = true;
            break;
        }
        lines += 1;
        match socket(&line) {
            Some((state, send, receive)) => found.add(state, send, receive),
            None => found.malformed += 1,
        }
    }
    found
}

fn scan(path: &Path) -> Result<Option<Tally>, CollectError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(source) if is_absent_kind(source.kind()) => return Ok(None),
        Err(source) => return Err(CollectError::read(path, source)),
    };
    Ok(Some(tally(BufReader::new(file.take(MAX_BYTES)))))
}

fn family(context: &CollectContext<'_>, files: [&str; 2]) -> Result<Option<Tally>, CollectError> {
    let mut total: Option<Tally> = None;
    for file in files {
        if let Some(found) = scan(&context.paths.proc_path(file))? {
            total.get_or_insert_with(Tally::default).merge(&found);
        }
    }
    Ok(total)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SocketsCollector;

impl SocketsCollector {
    pub fn new() -> Self {
        Self
    }
}

fn note_quality(context: &CollectContext<'_>, found: &Tally) {
    if found.truncated {
        let detail = format!("more than {MAX_LINES} sockets in one file, the counts are partial");
        context.notes().degrade(Reason::new(ReasonCode::Limited, detail));
    }
    if found.malformed > 0 {
        let detail = format!("{} socket lines could not be read", found.malformed);
        context.notes().degrade(Reason::new(ReasonCode::Malformed, detail));
    }
}

fn withhold_all(context: &CollectContext<'_>, metrics: &[&Metric], files: [&str; 2]) {
    let detail = format!("neither /proc/{} nor /proc/{} exists on this host", files[0], files[1]);
    for metric in metrics {
        missing(context, metric, detail.clone());
    }
}

impl Collector for SocketsCollector {
    fn name(&self) -> &'static str {
        "sockets"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let mut buffer = SampleBuffer::new(context.at);
        let tcp = family(context, TCP_FILES)?;
        let udp = family(context, UDP_FILES)?;
        if tcp.is_none() && udp.is_none() {
            return Err(CollectError::Unsupported(
                "none of /proc/net/tcp, tcp6, udp and udp6 exists".to_owned(),
            ));
        }
        match tcp {
            Some(found) => {
                note_quality(context, &found);
                for (name, code) in STATES {
                    let labels = Labels::single("state", name);
                    buffer.labeled_count(
                        &NET_TCP_SOCKETS,
                        &labels,
                        found.by_state[usize::from(code)],
                    );
                }
                buffer.count(&NET_TCP_RECV_QUEUE_BYTES, found.receive);
                buffer.count(&NET_TCP_SEND_QUEUE_BYTES, found.send);
                buffer.count(&NET_TCP_RECV_QUEUE_MAX_BYTES, found.receive_max);
                buffer.count(&NET_TCP_SEND_QUEUE_MAX_BYTES, found.send_max);
                buffer.count(&NET_TCP_ACCEPT_QUEUE_MAX, found.accept_max);
            }
            None => withhold_all(
                context,
                &[
                    &NET_TCP_SOCKETS,
                    &NET_TCP_RECV_QUEUE_BYTES,
                    &NET_TCP_SEND_QUEUE_BYTES,
                    &NET_TCP_RECV_QUEUE_MAX_BYTES,
                    &NET_TCP_SEND_QUEUE_MAX_BYTES,
                    &NET_TCP_ACCEPT_QUEUE_MAX,
                ],
                TCP_FILES,
            ),
        }
        match udp {
            Some(found) => {
                note_quality(context, &found);
                buffer.count(&NET_UDP_SOCKETS, found.sockets);
                buffer.count(&NET_UDP_RECV_QUEUE_BYTES, found.receive);
                buffer.count(&NET_UDP_RECV_QUEUE_MAX_BYTES, found.receive_max);
            }
            None => withhold_all(
                context,
                &[&NET_UDP_SOCKETS, &NET_UDP_RECV_QUEUE_BYTES, &NET_UDP_RECV_QUEUE_MAX_BYTES],
                UDP_FILES,
            ),
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::CapabilityState;

    use super::{MAX_LINES, SocketsCollector, tally};
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, has, signals, value, value_where};

    const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn line(state: u8, send: u32, receive: u32) -> String {
        format!(
            "   0: 0100007F:1F90 00000000:0000 {state:02X} {send:08X}:{receive:08X} 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n"
        )
    }

    fn file(lines: &[String]) -> String {
        format!("{HEADER}{}", lines.concat())
    }

    #[test]
    fn states_and_queues_are_tallied_and_a_listener_reports_its_accept_queue() {
        let text = file(&[
            line(0x0a, 0, 7),
            line(0x0a, 0, 3),
            line(0x01, 100, 40),
            line(0x01, 50, 10),
            line(0x06, 0, 0),
            line(0x08, 0, 900),
        ]);
        let found = tally(text.as_bytes());
        assert_eq!(found.sockets, 6);
        assert_eq!(found.by_state[0x0a], 2);
        assert_eq!(found.by_state[0x01], 2);
        assert_eq!(found.by_state[0x06], 1);
        assert_eq!(found.by_state[0x08], 1);
        assert_eq!(found.accept_max, 7);
        assert_eq!(found.receive, 950);
        assert_eq!(found.send, 150);
        assert_eq!(found.receive_max, 900);
        assert_eq!(found.send_max, 100);
        assert_eq!((found.malformed, found.truncated), (0, false));
    }

    #[test]
    fn lines_that_cannot_be_read_are_counted_and_do_not_stop_the_count() {
        let text = format!(
            "{HEADER}{}   1: bad line\n   2: 0100007F:1F90 00000000:0000 ZZ 00000000:00000000\n{}",
            line(0x01, 1, 1),
            line(0x01, 1, 1)
        );
        let found = tally(text.as_bytes());
        assert_eq!(found.sockets, 2);
        assert_eq!(found.malformed, 2);
    }

    #[test]
    fn a_file_with_more_lines_than_the_limit_is_cut_and_marked() {
        let text = file(&vec![line(0x01, 0, 0); MAX_LINES + 5]);
        let found = tally(text.as_bytes());
        assert_eq!(found.sockets, u64::try_from(MAX_LINES).unwrap());
        assert!(found.truncated);
        let exact = file(&vec![line(0x01, 0, 0); MAX_LINES]);
        assert!(!tally(exact.as_bytes()).truncated);
    }

    #[test]
    fn damaged_and_random_text_never_panics() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..300 {
            let text: String = (0..120)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    b" :\n0aF9z-"[usize::try_from(seed % 9).unwrap()] as char
                })
                .collect();
            let _ = tally(text.as_bytes());
        }
        let _ = tally([0xff, 0xfe, b'\n', b' ', b':'].as_slice());
    }

    #[test]
    fn the_collector_reports_every_state_and_sums_the_two_address_families() {
        let host = FakeHost::new();
        host.proc("net/tcp", &file(&[line(0x0a, 0, 2), line(0x01, 10, 20)]));
        host.proc("net/tcp6", &file(&[line(0x01, 30, 40), line(0x06, 0, 0)]));
        host.proc("net/udp", &file(&[line(0x07, 0, 500), line(0x01, 0, 100)]));
        host.proc("net/udp6", &file(&[line(0x07, 0, 50)]));
        let samples = SocketsCollector::new().collect(&host.context(0)).unwrap();
        assert_eq!(samples.len(), 12 + 5 + 3);
        assert!(
            (value_where(&samples, "net.tcp_sockets", "state", "established") - 2.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "net.tcp_sockets", "state", "listen") - 1.0).abs() < 1e-9);
        assert!(
            (value_where(&samples, "net.tcp_sockets", "state", "time_wait") - 1.0).abs() < 1e-9
        );
        assert!((value_where(&samples, "net.tcp_sockets", "state", "syn_sent")).abs() < 1e-9);
        assert!((value(&samples, "net.tcp_recv_queue_bytes") - 60.0).abs() < 1e-9);
        assert!((value(&samples, "net.tcp_send_queue_bytes") - 40.0).abs() < 1e-9);
        assert!((value(&samples, "net.tcp_recv_queue_max_bytes") - 40.0).abs() < 1e-9);
        assert!((value(&samples, "net.tcp_send_queue_max_bytes") - 30.0).abs() < 1e-9);
        assert!((value(&samples, "net.tcp_accept_queue_max") - 2.0).abs() < 1e-9);
        assert!((value(&samples, "net.udp_sockets") - 3.0).abs() < 1e-9);
        assert!((value(&samples, "net.udp_recv_queue_bytes") - 650.0).abs() < 1e-9);
        assert!((value(&samples, "net.udp_recv_queue_max_bytes") - 500.0).abs() < 1e-9);
    }

    #[test]
    fn a_host_without_ipv6_is_complete_with_the_ipv4_files_alone() {
        let host = FakeHost::new();
        host.proc("net/tcp", &file(&[line(0x01, 1, 1)]));
        host.proc("net/udp", &file(&[]));
        let context = host.context(0);
        let samples = SocketsCollector::new().collect(&context).unwrap();
        assert!(has(&samples, "net.tcp_accept_queue_max"));
        assert!((value(&samples, "net.udp_sockets")).abs() < 1e-9);
        assert_eq!(signals(&context), Vec::new());
    }

    #[test]
    fn a_family_without_any_file_is_unsupported_and_the_other_is_still_reported() {
        let host = FakeHost::new();
        host.proc("net/udp", &file(&[line(0x01, 0, 1)]));
        let context = host.context(0);
        let samples = SocketsCollector::new().collect(&context).unwrap();
        assert!(has(&samples, "net.udp_sockets"));
        assert!(!has(&samples, "net.tcp_sockets"));
        let noted = signals(&context);
        assert_eq!(noted.len(), 6);
        assert!(noted.iter().all(|(_, state)| *state == CapabilityState::Unsupported));
    }

    #[test]
    fn a_denied_file_fails_the_collector_as_denied() {
        let host = FakeHost::new();
        host.proc("net/tcp", &file(&[]));
        if !host.deny_proc("net/tcp") {
            return;
        }
        let error = SocketsCollector::new().collect(&host.context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Denied);
    }

    #[test]
    fn unreadable_lines_degrade_the_round() {
        let host = FakeHost::new();
        host.proc("net/tcp", &format!("{HEADER}   1: junk\n"));
        host.proc("net/udp", &file(&[]));
        let context = host.context(0);
        SocketsCollector::new().collect(&context).unwrap();
        assert_eq!(degradations(&context).len(), 1);
    }
}
