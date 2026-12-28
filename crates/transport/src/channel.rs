use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use rustls::{ClientConnection, ServerConnection, StreamOwned};
use sysora_protocol::{FRAME_HEADER_LEN, FrameHeader, FrameType, Limits, Message};

use crate::error::TransportError;
use crate::fingerprint::Fingerprint;

const CHUNK: usize = 16 * 1024;

pub trait Link: Send {
    fn send(&mut self, message: &Message) -> Result<(), TransportError>;
    fn receive(&mut self, timeout: Option<Duration>) -> Result<Message, TransportError>;
    fn set_limits(&mut self, limits: Limits);
    fn peer_fingerprint(&self) -> Option<Fingerprint>;
    fn close(&mut self);
}

pub trait Wire: Read + Write + Send {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()>;
    fn shutdown(&mut self);
    fn abort(&mut self) {
        self.shutdown();
    }
    fn peer_fingerprint(&self) -> Option<Fingerprint>;
}

impl Wire for StreamOwned<ClientConnection, TcpStream> {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }

    fn abort(&mut self) {
        let _ = self.sock.shutdown(Shutdown::Both);
    }

    fn shutdown(&mut self) {
        self.conn.send_close_notify();
        let _ = self.flush();
        let _ = self.sock.shutdown(Shutdown::Both);
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        None
    }
}

impl Wire for StreamOwned<ServerConnection, TcpStream> {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(timeout)
    }

    fn abort(&mut self) {
        let _ = self.sock.shutdown(Shutdown::Both);
    }

    fn shutdown(&mut self) {
        self.conn.send_close_notify();
        let _ = self.flush();
        let _ = self.sock.shutdown(Shutdown::Both);
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.conn
            .peer_certificates()
            .and_then(<[_]>::first)
            .map(|certificate| Fingerprint::of(certificate.as_ref()))
    }
}

#[cfg(feature = "testing")]
impl Wire for TcpStream {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }

    fn shutdown(&mut self) {
        let _ = TcpStream::shutdown(self, Shutdown::Both);
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        None
    }
}

pub struct StreamLink<W> {
    wire: W,
    limits: Limits,
    header: [u8; FRAME_HEADER_LEN],
    header_len: usize,
    pending: Option<(FrameType, usize)>,
    payload: Vec<u8>,
    sent_bytes: u64,
    received_bytes: u64,
    failed: bool,
}

impl<W> fmt::Debug for StreamLink<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamLink")
            .field("limits", &self.limits)
            .field("sent_bytes", &self.sent_bytes)
            .field("received_bytes", &self.received_bytes)
            .finish_non_exhaustive()
    }
}

fn read_retrying<R: Read>(reader: &mut R, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

impl<W: Wire> StreamLink<W> {
    pub fn new(wire: W, limits: Limits) -> Self {
        Self {
            wire,
            limits,
            header: [0; FRAME_HEADER_LEN],
            header_len: 0,
            pending: None,
            payload: Vec::new(),
            sent_bytes: 0,
            received_bytes: 0,
            failed: false,
        }
    }

    #[must_use]
    pub fn sent_bytes(&self) -> u64 {
        self.sent_bytes
    }

    #[must_use]
    pub fn received_bytes(&self) -> u64 {
        self.received_bytes
    }

    fn read_frame(&mut self) -> Result<Message, TransportError> {
        while self.pending.is_none() {
            let read = read_retrying(&mut self.wire, &mut self.header[self.header_len..])?;
            if read == 0 {
                return Err(TransportError::Closed);
            }
            self.header_len += read;
            self.received_bytes += u64::try_from(read).unwrap_or(0);
            if self.header_len == FRAME_HEADER_LEN {
                let header = FrameHeader::decode(self.header);
                self.header_len = 0;
                let frame_type = header.validate(&self.limits)?;
                let length = usize::try_from(header.length).unwrap_or(usize::MAX);
                self.payload.clear();
                self.pending = Some((frame_type, length));
            }
        }
        let Some((frame_type, length)) = self.pending else {
            return Err(TransportError::Closed);
        };
        while self.payload.len() < length {
            let start = self.payload.len();
            let want = (length - start).min(CHUNK);
            self.payload.resize(start + want, 0);
            match read_retrying(&mut self.wire, &mut self.payload[start..]) {
                Ok(0) => {
                    self.payload.truncate(start);
                    return Err(TransportError::Closed);
                }
                Ok(read) => {
                    self.payload.truncate(start + read);
                    self.received_bytes += u64::try_from(read).unwrap_or(0);
                }
                Err(error) => {
                    self.payload.truncate(start);
                    return Err(error.into());
                }
            }
        }
        self.pending = None;
        let payload = std::mem::take(&mut self.payload);
        Ok(Message::decode(frame_type, &payload, &self.limits)?)
    }
}

impl<W: Wire> Link for StreamLink<W> {
    fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        let frame = message.encode(&self.limits)?;
        let written = self.wire.write_all(&frame).and_then(|()| self.wire.flush());
        if let Err(error) = written {
            self.failed = true;
            return Err(error.into());
        }
        self.sent_bytes += u64::try_from(frame.len()).unwrap_or(0);
        Ok(())
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Message, TransportError> {
        let timeout = timeout.map(|value| value.max(Duration::from_millis(1)));
        self.wire.set_read_timeout(timeout)?;
        let outcome = self.read_frame();
        if matches!(&outcome, Err(error) if !matches!(error, TransportError::Timeout)) {
            self.failed = true;
        }
        outcome
    }

    fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.wire.peer_fingerprint()
    }

    fn close(&mut self) {
        if self.failed {
            self.wire.abort();
        } else {
            self.wire.shutdown();
        }
    }
}
