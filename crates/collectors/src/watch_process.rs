use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::PollFlags;
use rustix::io::Errno;
use rustix::net::netlink::{self, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

use crate::CollectError;
use crate::watch::{EventSource, wait_for};

pub const PROCESS_EVENTS_GROUP: u32 = 1;

const HEADER: usize = 16;
const CONNECTOR_HEADER: usize = 20;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const CN_IDX_PROC: u32 = 1;
const CN_VAL_PROC: u32 = 1;
const PROC_CN_MCAST_LISTEN: u32 = 1;
const EVENT_NONE: u32 = 0;
const EVENT_FORK: u32 = 1;
const EVENT_EXEC: u32 = 2;
const EVENT_UID: u32 = 4;
const EVENT_GID: u32 = 0x40;
const EVENT_EXIT: u32 = 0x8000_0000;
const READ_BUFFER: usize = 8_192;
const MAX_READS_PER_WAKE: usize = 128;
const ACK_WINDOW: Duration = Duration::from_millis(300);
const SOURCE: &str = "netlink:connector";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessCounts {
    pub forks: u64,
    pub execs: u64,
    pub exits: u64,
    pub abnormal_exits: u64,
    pub identity_changes: u64,
    pub other: u64,
    pub malformed: u64,
    pub overflows: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ProcessLifecycleCounts(Arc<Mutex<ProcessCounts>>);

impl ProcessLifecycleCounts {
    pub fn snapshot(&self) -> ProcessCounts {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn update<T>(&self, change: impl FnOnce(&mut ProcessCounts) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Absorbed {
    pub(crate) acked: bool,
    pub(crate) abnormal_exit: bool,
    pub(crate) refusal: Option<i32>,
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_ne_bytes(bytes.try_into().ok()?))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

fn event(payload: &[u8], counts: &mut ProcessCounts, absorbed: &mut Absorbed) -> Option<()> {
    if read_u32(payload, 0)? != CN_IDX_PROC || read_u32(payload, 4)? != CN_VAL_PROC {
        counts.other += 1;
        return Some(());
    }
    let declared = usize::from(read_u16(payload, 16)?);
    let body = payload.get(CONNECTOR_HEADER..CONNECTOR_HEADER.checked_add(declared)?)?;
    let what = read_u32(body, 0)?;
    let data = body.get(16..)?;
    match what {
        EVENT_NONE => {
            let error = read_u32(data, 0)?;
            absorbed.acked = true;
            if error != 0 {
                absorbed.refusal = Some(i32::try_from(error).unwrap_or(i32::MAX));
            }
        }
        EVENT_FORK => {
            if read_u32(data, 8)? == read_u32(data, 12)? {
                counts.forks += 1;
            }
        }
        EVENT_EXEC => {
            read_u32(data, 4)?;
            counts.execs += 1;
        }
        EVENT_UID | EVENT_GID => {
            read_u32(data, 4)?;
            counts.identity_changes += 1;
        }
        EVENT_EXIT => {
            let (pid, group, status) = (read_u32(data, 0)?, read_u32(data, 4)?, read_u32(data, 8)?);
            read_u32(data, 12)?;
            if pid == group {
                counts.exits += 1;
                if status != 0 {
                    counts.abnormal_exits += 1;
                    absorbed.abnormal_exit = true;
                }
            }
        }
        _ => counts.other += 1,
    }
    Some(())
}

fn message(
    data: &[u8],
    offset: usize,
    counts: &mut ProcessCounts,
    absorbed: &mut Absorbed,
) -> Option<usize> {
    let length = usize::try_from(read_u32(data, offset)?).ok()?;
    let kind = read_u16(data, offset.checked_add(4)?)?;
    if length < HEADER {
        return None;
    }
    let payload = data.get(offset.checked_add(HEADER)?..offset.checked_add(length)?)?;
    match kind {
        NLMSG_DONE => event(payload, counts, absorbed)?,
        NLMSG_ERROR => {
            let code = i32::from_ne_bytes(payload.get(..4)?.try_into().ok()?);
            absorbed.acked = true;
            if code != 0 {
                absorbed.refusal = Some(code.saturating_neg());
            }
        }
        _ => counts.other += 1,
    }
    Some(length.saturating_add(3) & !3)
}

pub(crate) fn absorb(data: &[u8], counts: &mut ProcessCounts) -> Absorbed {
    let mut absorbed = Absorbed::default();
    let mut offset = 0_usize;
    while offset < data.len() {
        let Some(step) = message(data, offset, counts, &mut absorbed) else {
            counts.malformed += 1;
            break;
        };
        offset = offset.saturating_add(step);
    }
    absorbed
}

fn listen_message() -> Vec<u8> {
    let mut message = Vec::with_capacity(40);
    message.extend_from_slice(&40_u32.to_ne_bytes());
    message.extend_from_slice(&NLMSG_DONE.to_ne_bytes());
    message.extend_from_slice(&0_u16.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(&CN_IDX_PROC.to_ne_bytes());
    message.extend_from_slice(&CN_VAL_PROC.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(&4_u16.to_ne_bytes());
    message.extend_from_slice(&0_u16.to_ne_bytes());
    message.extend_from_slice(&PROC_CN_MCAST_LISTEN.to_ne_bytes());
    message
}

fn refusal(error: Errno) -> io::Error {
    match error {
        Errno::ACCESS | Errno::PERM | Errno::AFNOSUPPORT => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the process connector is not allowed here, a seccomp filter or RestrictAddressFamilies may refuse AF_NETLINK",
        ),
        Errno::PROTONOSUPPORT | Errno::CONNREFUSED => io::Error::new(
            io::ErrorKind::Unsupported,
            "the process connector needs a kernel with CONFIG_PROC_EVENTS and exists only in the initial network namespace",
        ),
        other => io::Error::from(other),
    }
}

fn refused(code: i32) -> io::Error {
    match Errno::from_raw_os_error(code.clamp(1, 4095)) {
        Errno::PERM | Errno::ACCESS => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the kernel refused to start the process events",
        ),
        other => refusal(other),
    }
}

#[derive(Debug)]
pub struct ProcessLifecycleSource {
    descriptor: Option<OwnedFd>,
    counts: ProcessLifecycleCounts,
}

impl Default for ProcessLifecycleSource {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessLifecycleSource {
    pub fn new() -> Self {
        Self { descriptor: None, counts: ProcessLifecycleCounts::default() }
    }

    pub fn counts(&self) -> ProcessLifecycleCounts {
        self.counts.clone()
    }

    #[cfg(test)]
    pub(crate) fn with_descriptor(descriptor: OwnedFd) -> Self {
        Self { descriptor: Some(descriptor), counts: ProcessLifecycleCounts::default() }
    }

    fn drain(&self, descriptor: &OwnedFd, reads: usize) -> io::Result<Absorbed> {
        let mut buffer = [0_u8; READ_BUFFER];
        let mut total = Absorbed::default();
        for _ in 0..reads {
            match rustix::net::recv(descriptor, &mut buffer[..], RecvFlags::TRUNC) {
                Ok((stored, real)) => {
                    let data = if real > buffer.len() { None } else { buffer.get(..stored) };
                    let absorbed = self.counts.update(|counts| {
                        if let Some(data) = data {
                            absorb(data, counts)
                        } else {
                            counts.malformed += 1;
                            Absorbed::default()
                        }
                    });
                    total.acked |= absorbed.acked;
                    total.abnormal_exit |= absorbed.abnormal_exit;
                    total.refusal = total.refusal.or(absorbed.refusal);
                }
                Err(Errno::AGAIN) => break,
                Err(Errno::INTR) => {}
                Err(Errno::NOBUFS) => self.counts.update(|counts| counts.overflows += 1),
                Err(error) => return Err(io::Error::from(error)),
            }
        }
        Ok(total)
    }
}

impl EventSource for ProcessLifecycleSource {
    fn name(&self) -> &'static str {
        "process-lifecycle"
    }

    fn collector(&self) -> &'static str {
        "process"
    }

    fn arm(&mut self) -> Result<(), CollectError> {
        let source = Path::new(SOURCE);
        let descriptor = rustix::net::socket_with(
            AddressFamily::NETLINK,
            SocketType::DGRAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            Some(netlink::CONNECTOR),
        )
        .map_err(|error| CollectError::read(source, refusal(error)))?;
        rustix::net::bind(&descriptor, &SocketAddrNetlink::new(0, PROCESS_EVENTS_GROUP))
            .map_err(|error| CollectError::read(source, refusal(error)))?;
        rustix::net::sendto(
            &descriptor,
            &listen_message(),
            SendFlags::empty(),
            &SocketAddrNetlink::new(0, 0),
        )
        .map_err(|error| CollectError::read(source, refusal(error)))?;
        let deadline = Instant::now() + ACK_WINDOW;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !wait_for(&descriptor, PollFlags::IN, left).unwrap_or(false) {
                break;
            }
            let absorbed =
                self.drain(&descriptor, 1).map_err(|error| CollectError::read(source, error))?;
            if let Some(code) = absorbed.refusal {
                return Err(CollectError::read(source, refused(code)));
            }
            if absorbed.acked {
                break;
            }
        }
        self.descriptor = Some(descriptor);
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> io::Result<bool> {
        let Some(descriptor) = &self.descriptor else {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        };
        if !wait_for(descriptor, PollFlags::IN, timeout)? {
            return Ok(false);
        }
        Ok(self.drain(descriptor, MAX_READS_PER_WAKE)?.abnormal_exit)
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::os::unix::net::UnixDatagram;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use sysora_telemetry::{CapabilityState, ReasonCode};

    use super::{
        Absorbed, ProcessCounts, ProcessLifecycleSource, absorb, listen_message, refusal, refused,
    };
    use crate::watch::EventSource;

    const GOLDEN_ACK: &str = "4c000000030000005d0100000000000001000000010000005d01000001000000280000000000000005000000134508c75e020000000000000000000000000000000000000000000000000000";
    const GOLDEN_FORK: &str = "4c000000030000005e0100000000000001000000010000005e01000000000000280000000100000005000000512b0ac75e0200008cb301008cb301008db301008db301000000000000000000";
    const GOLDEN_EXEC: &str = "4c0000000300000060010000000000000100000001000000600100000000000028000000020000000000000050d90fc75e0200008db301008db3010000000000000000000000000000000000";
    const GOLDEN_EXIT: &str = "4c00000003000000610100000000000001000000010000006101000000000000280000000000008000000000054817c75e0200008db301008db3010000030000110000008cb301008cb30100";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect()
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_ne_bytes()).collect()
    }

    fn connector(idx: u32, val: u32, what: u32, data: &[u32]) -> Vec<u8> {
        let mut event = words(&[what, 0, 0, 0]);
        event.extend(words(data));
        event.resize(40, 0);
        let mut message = words(&[76, 3, 1, 0]);
        message[4..8].copy_from_slice(&[3, 0, 0, 0]);
        message.extend(words(&[idx, val, 1, 0]));
        message.extend_from_slice(&40_u16.to_ne_bytes());
        message.extend_from_slice(&0_u16.to_ne_bytes());
        message.extend(event);
        message
    }

    fn proc_event(what: u32, data: &[u32]) -> Vec<u8> {
        connector(1, 1, what, data)
    }

    fn counted(data: &[u8]) -> (ProcessCounts, Absorbed) {
        let mut counts = ProcessCounts::default();
        let absorbed = absorb(data, &mut counts);
        (counts, absorbed)
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn messages_captured_from_the_kernel_are_counted() {
        for hex in [GOLDEN_ACK, GOLDEN_FORK, GOLDEN_EXEC, GOLDEN_EXIT] {
            assert_eq!(bytes(hex).len(), 76);
        }
        let (counts, absorbed) = counted(&bytes(GOLDEN_ACK));
        assert_eq!(counts, ProcessCounts::default());
        assert_eq!(absorbed, Absorbed { acked: true, ..Absorbed::default() });
        let (counts, _) = counted(&bytes(GOLDEN_FORK));
        assert_eq!(counts, ProcessCounts { forks: 1, ..ProcessCounts::default() });
        let (counts, _) = counted(&bytes(GOLDEN_EXEC));
        assert_eq!(counts, ProcessCounts { execs: 1, ..ProcessCounts::default() });
        let (counts, absorbed) = counted(&bytes(GOLDEN_EXIT));
        assert_eq!(
            counts,
            ProcessCounts { exits: 1, abnormal_exits: 1, ..ProcessCounts::default() }
        );
        assert!(absorbed.abnormal_exit);
        let all: Vec<u8> = [GOLDEN_ACK, GOLDEN_FORK, GOLDEN_EXEC, GOLDEN_EXIT]
            .iter()
            .flat_map(|hex| bytes(hex))
            .collect();
        let (counts, _) = counted(&all);
        assert_eq!(
            counts,
            ProcessCounts {
                forks: 1,
                execs: 1,
                exits: 1,
                abnormal_exits: 1,
                ..ProcessCounts::default()
            }
        );
    }

    #[test]
    fn threads_are_not_processes_and_a_clean_exit_is_not_abnormal() {
        let (counts, _) = counted(&proc_event(1, &[10, 10, 11, 12]));
        assert_eq!(counts.forks, 0);
        let (counts, _) = counted(&proc_event(1, &[10, 10, 11, 11]));
        assert_eq!(counts.forks, 1);
        let (counts, absorbed) = counted(&proc_event(0x8000_0000, &[7, 8, 0x300, 17]));
        assert_eq!((counts.exits, counts.abnormal_exits, absorbed.abnormal_exit), (0, 0, false));
        let (counts, absorbed) = counted(&proc_event(0x8000_0000, &[7, 7, 0, 17]));
        assert_eq!((counts.exits, counts.abnormal_exits, absorbed.abnormal_exit), (1, 0, false));
        let (counts, absorbed) = counted(&proc_event(0x8000_0000, &[7, 7, 11, 17]));
        assert_eq!((counts.exits, counts.abnormal_exits, absorbed.abnormal_exit), (1, 1, true));
    }

    #[test]
    fn identity_changes_and_other_events_are_counted_apart() {
        let mut data = proc_event(4, &[5, 5, 1000, 1000]);
        data.extend(proc_event(0x40, &[5, 5, 1000, 1000]));
        data.extend(proc_event(0x200, &[5, 5]));
        data.extend(proc_event(0x80, &[5, 5]));
        data.extend(proc_event(0x100, &[5, 5, 1, 1]));
        data.extend(proc_event(0x400, &[5, 5, 1, 1]));
        data.extend(proc_event(0x1234_5678, &[]));
        let (counts, _) = counted(&data);
        assert_eq!((counts.identity_changes, counts.other, counts.malformed), (2, 5, 0));
    }

    #[test]
    fn a_refusal_in_the_acknowledgement_is_reported() {
        let (_, absorbed) = counted(&proc_event(0, &[1]));
        assert_eq!(absorbed, Absorbed { acked: true, refusal: Some(1), abnormal_exit: false });
        let mut error = words(&[20, 2, 0, 0]);
        error[4..8].copy_from_slice(&[2, 0, 0, 0]);
        error.extend_from_slice(&(-1_i32).to_ne_bytes());
        let (_, absorbed) = counted(&error);
        assert_eq!(absorbed, Absorbed { acked: true, refusal: Some(1), abnormal_exit: false });
    }

    #[test]
    fn messages_for_another_connector_user_are_not_process_events() {
        let (counts, _) = counted(&connector(2, 1, 1, &[1, 1, 2, 2]));
        assert_eq!((counts.forks, counts.other), (0, 1));
        let (counts, _) = counted(&connector(1, 2, 1, &[1, 1, 2, 2]));
        assert_eq!((counts.forks, counts.other), (0, 1));
    }

    #[test]
    fn hostile_messages_are_counted_as_malformed_and_never_read_past_the_data() {
        let valid = proc_event(1, &[1, 1, 2, 2]);
        let mut cases: Vec<Vec<u8>> = Vec::new();
        let mut short = valid.clone();
        short[0..4].copy_from_slice(&15_u32.to_ne_bytes());
        cases.push(short);
        let mut beyond = valid.clone();
        beyond[0..4].copy_from_slice(&u32::MAX.to_ne_bytes());
        cases.push(beyond);
        let mut declared = valid.clone();
        declared[32..34].copy_from_slice(&u16::MAX.to_ne_bytes());
        cases.push(declared);
        let mut tiny = valid.clone();
        tiny[32..34].copy_from_slice(&8_u16.to_ne_bytes());
        cases.push(tiny);
        cases.push(valid[..40].to_vec());
        cases.push(valid[..13].to_vec());
        for case in cases {
            let (counts, _) = counted(&case);
            assert_eq!(counts.malformed, 1, "{case:?}");
            assert_eq!((counts.forks, counts.exits), (0, 0));
        }
        let stream: Vec<u8> = [valid.clone(), proc_event(0x8000_0000, &[7, 7, 1, 17])].concat();
        for cut in 0..=stream.len() {
            let _ = counted(&stream[..cut]);
        }
        for index in 0..stream.len() {
            for byte in [0x00, 0x7f, 0xff] {
                let mut data = stream.clone();
                data[index] = byte;
                let _ = counted(&data);
            }
        }
    }

    #[test]
    fn the_start_request_is_a_connector_message_asking_for_listening() {
        let message = listen_message();
        assert_eq!(message.len(), 40);
        assert_eq!(u32::from_ne_bytes(message[0..4].try_into().unwrap()), 40);
        assert_eq!(u16::from_ne_bytes(message[4..6].try_into().unwrap()), 3);
        assert_eq!(u32::from_ne_bytes(message[16..20].try_into().unwrap()), 1);
        assert_eq!(u32::from_ne_bytes(message[20..24].try_into().unwrap()), 1);
        assert_eq!(u16::from_ne_bytes(message[32..34].try_into().unwrap()), 4);
        assert_eq!(u32::from_ne_bytes(message[36..40].try_into().unwrap()), 1);
    }

    #[test]
    fn refusals_map_to_the_capability_states() {
        assert_eq!(refused(1).kind(), ErrorKind::PermissionDenied);
        assert_eq!(refused(13).kind(), ErrorKind::PermissionDenied);
        assert_eq!(refused(111).kind(), ErrorKind::Unsupported);
        assert_eq!(refused(i32::MAX).kind(), refused(4095).kind());
        assert_eq!(refused(-5).kind(), refused(1).kind());
        assert_eq!(refusal(rustix::io::Errno::PROTONOSUPPORT).kind(), ErrorKind::Unsupported);
        assert_eq!(refusal(rustix::io::Errno::AFNOSUPPORT).kind(), ErrorKind::PermissionDenied);
    }

    fn fed() -> (ProcessLifecycleSource, UnixDatagram) {
        let (ours, theirs) = UnixDatagram::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        (ProcessLifecycleSource::with_descriptor(ours.into()), theirs)
    }

    #[test]
    fn only_an_abnormal_exit_wakes_the_source_but_everything_is_counted() {
        let (mut source, peer) = fed();
        let counts = source.counts();
        peer.send(&proc_event(1, &[1, 1, 2, 2])).unwrap();
        peer.send(&proc_event(0x8000_0000, &[2, 2, 0, 17])).unwrap();
        assert!(!source.wait(Duration::from_secs(5)).unwrap());
        let snapshot = counts.snapshot();
        assert_eq!((snapshot.forks, snapshot.exits, snapshot.abnormal_exits), (1, 1, 0));
        peer.send(&proc_event(0x8000_0000, &[3, 3, 9, 17])).unwrap();
        assert!(source.wait(Duration::from_secs(5)).unwrap());
        assert_eq!(counts.snapshot().abnormal_exits, 1);
        assert!(!source.wait(Duration::from_millis(20)).unwrap());
    }

    #[test]
    fn garbage_is_counted_as_malformed() {
        let (mut source, peer) = fed();
        peer.send(&[1, 2, 3]).unwrap();
        assert!(!source.wait(Duration::from_secs(5)).unwrap());
        assert_eq!(source.counts().snapshot().malformed, 1);
    }

    #[test]
    fn a_source_that_is_not_armed_refuses_to_wait() {
        let mut source = ProcessLifecycleSource::default();
        assert_eq!(
            source.wait(Duration::from_millis(1)).unwrap_err().kind(),
            ErrorKind::NotConnected
        );
        assert_eq!((source.name(), source.collector()), ("process-lifecycle", "process"));
    }

    #[test]
    #[ignore = "opens the process connector on the running kernel"]
    fn the_live_kernel_reports_a_process_that_exits_with_an_error() {
        let mut source = ProcessLifecycleSource::new();
        source.arm().unwrap();
        let counts = source.counts();
        let status = Command::new("/bin/sh").args(["-c", "exit 3"]).status().unwrap();
        assert_eq!(status.code(), Some(3));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut woke = false;
        while !woke && Instant::now() < deadline {
            woke = source.wait(Duration::from_millis(200)).unwrap();
        }
        let snapshot = counts.snapshot();
        println!("{snapshot:?}");
        assert!(woke);
        assert!(snapshot.forks >= 1 && snapshot.execs >= 1);
        assert!(snapshot.exits >= 1 && snapshot.abnormal_exits >= 1);
    }

    #[test]
    #[ignore = "needs a private network namespace: unshare -Urn <test binary> --ignored --exact <name>"]
    fn a_private_network_namespace_has_no_process_connector() {
        let error = ProcessLifecycleSource::new().arm().unwrap_err();
        assert_eq!(error.capability(), (CapabilityState::Unsupported, ReasonCode::NotPresent));
    }
}
