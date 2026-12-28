use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use sysora_protocol::{FRAME_HEADER_LEN, FrameHeader, Limits, Message};

use crate::channel::Link;
use crate::error::TransportError;
use crate::fingerprint::Fingerprint;

#[derive(Debug)]
pub struct MemoryLink {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    limits: Limits,
    fingerprint: Option<Fingerprint>,
}

#[must_use]
pub fn memory_pair(limits: Limits) -> (MemoryLink, MemoryLink) {
    let (left_tx, right_rx) = mpsc::channel();
    let (right_tx, left_rx) = mpsc::channel();
    (
        MemoryLink { tx: left_tx, rx: left_rx, limits, fingerprint: None },
        MemoryLink { tx: right_tx, rx: right_rx, limits, fingerprint: None },
    )
}

impl MemoryLink {
    #[must_use]
    pub fn with_fingerprint(mut self, fingerprint: Fingerprint) -> Self {
        self.fingerprint = Some(fingerprint);
        self
    }

    fn decode(&self, frame: &[u8]) -> Result<Message, TransportError> {
        let header: [u8; FRAME_HEADER_LEN] = frame
            .get(..FRAME_HEADER_LEN)
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or(TransportError::Closed)?;
        let header = FrameHeader::decode(header);
        let frame_type = header.validate(&self.limits)?;
        let payload = frame.get(FRAME_HEADER_LEN..).unwrap_or_default();
        Ok(Message::decode(frame_type, payload, &self.limits)?)
    }
}

impl Link for MemoryLink {
    fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        let frame = message.encode(&self.limits)?;
        self.tx.send(frame).map_err(|_| TransportError::Closed)
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Message, TransportError> {
        let frame = match timeout {
            Some(timeout) => self.rx.recv_timeout(timeout).map_err(|error| match error {
                RecvTimeoutError::Timeout => TransportError::Timeout,
                RecvTimeoutError::Disconnected => TransportError::Closed,
            })?,
            None => self.rx.recv().map_err(|_| TransportError::Closed)?,
        };
        self.decode(&frame)
    }

    fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.fingerprint
    }

    fn close(&mut self) {
        let (closed, _) = mpsc::channel();
        self.tx = closed;
    }
}
