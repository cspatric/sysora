use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};

use crate::auth::{Answer, BEGIN, MAX_AUTH_LINE_BYTES, external_request, parse_answer};
use crate::error::{DbusError, timed_out};
use crate::message::{Call, FIXED_HEADER_BYTES, Frame, Message, MessageKind, Reply};
use crate::policy::ensure_read_only;

const CHUNK_BYTES: usize = 16 * 1024;
const MAX_BATCH_CALLS: usize = 64;
const MAX_BATCH_BYTES: usize = 256 * 1024;
const RETRY_PAUSE: Duration = Duration::from_millis(5);

#[derive(Clone, Debug)]
pub struct ConnectionSettings {
    pub max_message_bytes: usize,
    pub deadline: Duration,
    pub max_unrelated_messages: usize,
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        Self {
            max_message_bytes: 8 * 1024 * 1024,
            deadline: Duration::from_secs(2),
            max_unrelated_messages: 64,
        }
    }
}

fn remaining(deadline: Instant) -> Result<Duration, DbusError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(DbusError::Deadline) } else { Ok(left.max(Duration::from_millis(1))) }
}

fn dial(path: &Path, deadline: Instant) -> Result<UnixStream, DbusError> {
    let describe =
        |source: io::Error| DbusError::Connect { path: path.display().to_string(), source };
    let address = SocketAddrUnix::new(path).map_err(|error| describe(io::Error::from(error)))?;
    let descriptor = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .map_err(|error| describe(io::Error::from(error)))?;
    loop {
        match connect(&descriptor, &address) {
            Ok(()) => break,
            Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => {
                remaining(deadline)?;
                thread::sleep(RETRY_PAUSE);
            }
            Err(error) => return Err(describe(io::Error::from(error))),
        }
    }
    let stream = UnixStream::from(descriptor);
    stream.set_nonblocking(false).map_err(describe)?;
    Ok(stream)
}

fn read_some(
    stream: &mut UnixStream,
    buffer: &mut [u8],
    deadline: Instant,
) -> Result<usize, DbusError> {
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?)).map_err(DbusError::Io)?;
        match stream.read(buffer) {
            Ok(0) => return Err(DbusError::Closed),
            Ok(count) => return Ok(count),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if timed_out(&error) => return Err(DbusError::Deadline),
            Err(error) => return Err(DbusError::Io(error)),
        }
    }
}

fn read_into(
    stream: &mut UnixStream,
    target: &mut Vec<u8>,
    count: usize,
    deadline: Instant,
) -> Result<(), DbusError> {
    let mut chunk = [0_u8; CHUNK_BYTES];
    let mut read = 0;
    while read < count {
        let want = (count - read).min(CHUNK_BYTES);
        let received = read_some(stream, &mut chunk[..want], deadline)?;
        target.extend_from_slice(&chunk[..received]);
        read += received;
    }
    Ok(())
}

fn write_all(stream: &mut UnixStream, bytes: &[u8], deadline: Instant) -> Result<(), DbusError> {
    let mut written = 0;
    while written < bytes.len() {
        stream.set_write_timeout(Some(remaining(deadline)?)).map_err(DbusError::Io)?;
        match stream.write(&bytes[written..]) {
            Ok(0) => return Err(DbusError::Closed),
            Ok(count) => written += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if timed_out(&error) => return Err(DbusError::Deadline),
            Err(error) => return Err(DbusError::Io(error)),
        }
    }
    Ok(())
}

fn read_line(stream: &mut UnixStream, deadline: Instant) -> Result<String, DbusError> {
    let mut line = Vec::new();
    let mut byte = [0_u8; 1];
    loop {
        read_some(stream, &mut byte, deadline)?;
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > MAX_AUTH_LINE_BYTES {
            return Err(DbusError::AuthProtocol("the reply line is too long".to_owned()));
        }
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line)
        .map_err(|_| DbusError::AuthProtocol("the reply line is not text".to_owned()))
}

fn authenticate(stream: &mut UnixStream, deadline: Instant) -> Result<(), DbusError> {
    let uid = rustix::process::geteuid().as_raw();
    write_all(stream, &external_request(uid), deadline)?;
    let line = read_line(stream, deadline)?;
    match parse_answer(&line)? {
        Answer::Accepted => write_all(stream, BEGIN, deadline),
        Answer::Rejected(reason) => Err(DbusError::AuthRejected(reason)),
    }
}

#[derive(Debug)]
pub struct Connection {
    stream: UnixStream,
    settings: ConnectionSettings,
    next_serial: u32,
    unique_name: String,
    broken: bool,
}

impl Connection {
    pub fn open(
        path: &Path,
        settings: ConnectionSettings,
        deadline: Instant,
    ) -> Result<Self, DbusError> {
        let mut stream = dial(path, deadline)?;
        authenticate(&mut stream, deadline)?;
        let mut connection =
            Self { stream, settings, next_serial: 1, unique_name: String::new(), broken: false };
        let hello = Call::hello();
        let reply =
            connection.exchange(&[&hello], deadline)?.pop().unwrap_or(Err(DbusError::Closed))?;
        reply.expect_signature("s")?;
        let values = reply.values()?;
        connection.unique_name =
            values.first().and_then(|value| value.as_str()).map(str::to_owned).ok_or_else(
                || DbusError::UnexpectedReply("the Hello reply has no name".to_owned()),
            )?;
        Ok(connection)
    }

    pub fn unique_name(&self) -> &str {
        &self.unique_name
    }

    pub fn call(&mut self, call: &Call) -> Result<Reply, DbusError> {
        let deadline = Instant::now() + self.settings.deadline;
        self.call_until(call, deadline)
    }

    pub fn call_until(&mut self, call: &Call, deadline: Instant) -> Result<Reply, DbusError> {
        ensure_read_only(call.interface(), call.member())?;
        self.exchange(&[call], deadline)?.pop().unwrap_or(Err(DbusError::Closed))
    }

    pub fn call_batch_until(
        &mut self,
        calls: &[Call],
        deadline: Instant,
    ) -> Result<Vec<Result<Reply, DbusError>>, DbusError> {
        if calls.len() > MAX_BATCH_CALLS {
            return Err(DbusError::LimitExceeded("calls in one batch"));
        }
        for call in calls {
            ensure_read_only(call.interface(), call.member())?;
        }
        let references: Vec<&Call> = calls.iter().collect();
        self.exchange(&references, deadline)
    }

    fn take_serial(&mut self) -> u32 {
        let serial = self.next_serial;
        self.next_serial = if serial == u32::MAX { 1 } else { serial + 1 };
        serial
    }

    fn exchange(
        &mut self,
        calls: &[&Call],
        deadline: Instant,
    ) -> Result<Vec<Result<Reply, DbusError>>, DbusError> {
        if self.broken {
            return Err(DbusError::Closed);
        }
        let outcome = self.exchange_unchecked(calls, deadline);
        if outcome.is_err() {
            self.broken = true;
        }
        outcome
    }

    fn exchange_unchecked(
        &mut self,
        calls: &[&Call],
        deadline: Instant,
    ) -> Result<Vec<Result<Reply, DbusError>>, DbusError> {
        let mut serials = Vec::with_capacity(calls.len());
        let mut wire = Vec::new();
        for call in calls {
            let serial = self.take_serial();
            wire.extend_from_slice(&call.encode(serial)?);
            serials.push(serial);
            if wire.len() > MAX_BATCH_BYTES {
                return Err(DbusError::LimitExceeded("bytes in one batch"));
            }
        }
        write_all(&mut self.stream, &wire, deadline)?;
        let mut outcomes: Vec<Option<Result<Reply, DbusError>>> =
            calls.iter().map(|_| None).collect();
        let mut pending = calls.len();
        let mut unrelated = 0;
        while pending > 0 {
            let message = self.read_message(deadline)?;
            let slot = match (message.kind, message.fields.reply_serial) {
                (MessageKind::MethodReturn | MessageKind::Error, Some(serial)) => {
                    serials.iter().position(|candidate| *candidate == serial)
                }
                _ => None,
            };
            let Some(index) = slot.filter(|index| outcomes[*index].is_none()) else {
                unrelated += 1;
                if unrelated > self.settings.max_unrelated_messages {
                    return Err(DbusError::LimitExceeded("unrelated messages"));
                }
                continue;
            };
            outcomes[index] = Some(match message.kind {
                MessageKind::Error => Err(DbusError::Remote {
                    name: message.fields.error_name.clone().unwrap_or_default(),
                    message: message.error_text(),
                }),
                _ => Ok(message.into_reply()),
            });
            pending -= 1;
        }
        Ok(outcomes.into_iter().map(|outcome| outcome.unwrap_or(Err(DbusError::Closed))).collect())
    }

    fn read_message(&mut self, deadline: Instant) -> Result<Message, DbusError> {
        let mut bytes = Vec::with_capacity(FIXED_HEADER_BYTES);
        read_into(&mut self.stream, &mut bytes, FIXED_HEADER_BYTES, deadline)?;
        let first: [u8; FIXED_HEADER_BYTES] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| DbusError::malformed("the message header is short"))?;
        let frame = Frame::parse(&first, self.settings.max_message_bytes)?;
        read_into(&mut self.stream, &mut bytes, frame.total - FIXED_HEADER_BYTES, deadline)?;
        Message::parse(&frame, &bytes)
    }
}
