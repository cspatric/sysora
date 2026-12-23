use std::fmt;
use std::io;
use std::path::Path;
use std::time::Instant;

use rustix::io::Errno;
use sysora_telemetry::{Labels, Reason, ReasonCode, Sample};

use super::SockDiagSettings;
use super::parse::{DiagError, Progress, STATES, Tally, absorb};
use super::wire::{AF_INET, AF_INET6, KernelWire, RECEIVE_BUFFER, Wire, request};
use crate::buffer::SampleBuffer;
use crate::sources_metric::{
    NET_TCP_DIAG_DROPPED_TOTAL, NET_TCP_DIAG_LISTEN_QUEUES_FULL, NET_TCP_DIAG_RECV_QUEUE_BYTES,
    NET_TCP_DIAG_RECV_QUEUE_MAX_BYTES, NET_TCP_DIAG_RETRANSMITTING_SOCKETS,
    NET_TCP_DIAG_SEND_QUEUE_BYTES, NET_TCP_DIAG_SEND_QUEUE_MAX_BYTES, NET_TCP_DIAG_SOCKETS,
};
use crate::{CollectContext, CollectError, Collector};

const SOURCE: &str = "netlink:sock_diag";
const STATE_NAMES: [&str; STATES] = [
    "established",
    "syn_sent",
    "syn_recv",
    "fin_wait1",
    "fin_wait2",
    "time_wait",
    "close",
    "close_wait",
    "last_ack",
    "listen",
    "closing",
];

pub(crate) type Opener = Box<dyn FnMut() -> io::Result<Box<dyn Wire>> + Send>;

#[derive(Debug)]
enum Failure {
    Io(io::Error),
    Diag(DiagError),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DiagError> for Failure {
    fn from(error: DiagError) -> Self {
        Self::Diag(error)
    }
}

fn kernel_error(code: i32) -> io::Error {
    if !(1..4096).contains(&code) {
        return io::Error::new(
            io::ErrorKind::InvalidData,
            "the kernel answered with an error number out of range",
        );
    }
    match Errno::from_raw_os_error(code) {
        Errno::PERM | Errno::ACCESS => {
            io::Error::new(io::ErrorKind::PermissionDenied, "the kernel refused the socket query")
        }
        Errno::NOENT
        | Errno::INVAL
        | Errno::OPNOTSUPP
        | Errno::AFNOSUPPORT
        | Errno::PROTONOSUPPORT
        | Errno::NOSYS => io::Error::new(
            io::ErrorKind::Unsupported,
            "the kernel has no socket query for this protocol family",
        ),
        other => io::Error::from(other),
    }
}

impl Failure {
    fn into_error(self) -> CollectError {
        let source = Path::new(SOURCE);
        match self {
            Self::Io(error) => CollectError::read(source, error),
            Self::Diag(DiagError::Kernel(code)) => CollectError::read(source, kernel_error(code)),
            Self::Diag(error) => CollectError::parse(source, error.to_string()),
        }
    }

    fn is_unsupported(&self) -> bool {
        let kind = match self {
            Self::Io(error) => error.kind(),
            Self::Diag(DiagError::Kernel(code)) => kernel_error(*code).kind(),
            Self::Diag(_) => return false,
        };
        matches!(kind, io::ErrorKind::Unsupported | io::ErrorKind::NotFound)
    }
}

struct Dumper<'a> {
    wire: &'a mut dyn Wire,
    buffer: &'a mut [u8],
    max_sockets: u64,
    deadline: Instant,
    sequence: u32,
}

impl Dumper<'_> {
    fn run(&mut self, family: u8, tally: &mut Tally) -> Result<(), Failure> {
        self.wire.send(&request(family, self.sequence))?;
        loop {
            let length = self.wire.receive(self.buffer, self.deadline)?;
            let data =
                self.buffer.get(..length).filter(|data| !data.is_empty()).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the kernel sent an empty netlink datagram",
                    )
                })?;
            match absorb(data, tally, self.max_sockets)? {
                Progress::More => {}
                Progress::Done | Progress::Stop => return Ok(()),
            }
        }
    }
}

pub struct SockDiagCollector {
    settings: SockDiagSettings,
    open: Opener,
    buffer: Vec<u8>,
    sequence: u32,
    dropped_total: u64,
}

impl fmt::Debug for SockDiagCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SockDiagCollector")
            .field("settings", &self.settings)
            .field("dropped_total", &self.dropped_total)
            .finish_non_exhaustive()
    }
}

impl SockDiagCollector {
    pub fn new(settings: SockDiagSettings) -> Self {
        Self::with_opener(
            settings,
            Box::new(|| KernelWire::open().map(|wire| Box::new(wire) as Box<dyn Wire>)),
        )
    }

    pub(crate) fn with_opener(settings: SockDiagSettings, open: Opener) -> Self {
        Self { settings, open, buffer: vec![0; RECEIVE_BUFFER], sequence: 0, dropped_total: 0 }
    }

    fn count(&mut self) -> Result<Tally, CollectError> {
        let mut wire = (self.open)().map_err(|error| Failure::Io(error).into_error())?;
        self.sequence = self.sequence.wrapping_add(1);
        let deadline =
            Instant::now().checked_add(self.settings.timeout).unwrap_or_else(Instant::now);
        let mut dumper = Dumper {
            wire: wire.as_mut(),
            buffer: &mut self.buffer,
            max_sockets: u64::try_from(self.settings.max_sockets).unwrap_or(u64::MAX),
            deadline,
            sequence: self.sequence,
        };
        let mut tally = Tally::default();
        for family in [AF_INET, AF_INET6] {
            match dumper.run(family, &mut tally) {
                Ok(()) => {}
                Err(failure) if family == AF_INET6 && failure.is_unsupported() => {}
                Err(failure) => return Err(failure.into_error()),
            }
            if tally.limit_hit {
                break;
            }
        }
        Ok(tally)
    }

    fn report(&self, context: &CollectContext<'_>, tally: &Tally) {
        if tally.limit_hit {
            context.notes().degrade(Reason::new(
                ReasonCode::Limited,
                format!(
                    "the dump stopped after {} records, the counts cover only part of the socket tables",
                    self.settings.max_sockets
                ),
            ));
        } else if tally.interrupted {
            context.notes().degrade(Reason::new(
                ReasonCode::Limited,
                "the socket tables changed while they were dumped, a socket may be missing or counted twice",
            ));
        }
    }

    fn samples(&self, context: &CollectContext<'_>, tally: &Tally) -> Vec<Sample> {
        let mut buffer = SampleBuffer::new(context.at);
        for (name, count) in STATE_NAMES.iter().zip(tally.states) {
            buffer.labeled_count(&NET_TCP_DIAG_SOCKETS, &Labels::single("state", *name), count);
        }
        buffer.count(&NET_TCP_DIAG_RECV_QUEUE_BYTES, tally.recv_bytes);
        buffer.count(&NET_TCP_DIAG_SEND_QUEUE_BYTES, tally.send_bytes);
        buffer.count(&NET_TCP_DIAG_RECV_QUEUE_MAX_BYTES, tally.max_recv);
        buffer.count(&NET_TCP_DIAG_SEND_QUEUE_MAX_BYTES, tally.max_send);
        buffer.count(&NET_TCP_DIAG_LISTEN_QUEUES_FULL, tally.listen_full);
        buffer.count(&NET_TCP_DIAG_RETRANSMITTING_SOCKETS, tally.retransmitting);
        buffer.count(&NET_TCP_DIAG_DROPPED_TOTAL, self.dropped_total);
        buffer.finish()
    }
}

impl Collector for SockDiagCollector {
    fn name(&self) -> &'static str {
        "sock-diag"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let tally = self.count()?;
        self.dropped_total = self.dropped_total.saturating_add(tally.dropped);
        self.report(context, &tally);
        Ok(self.samples(context, &tally))
    }
}
