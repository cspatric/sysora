use std::collections::VecDeque;
use std::time::Duration;

use sysora_protocol::{Limits, Message};

use crate::channel::Link;
use crate::error::TransportError;
use crate::fingerprint::Fingerprint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Pass,
    Drop,
    Duplicate,
    Hold,
    Disconnect,
}

pub trait Script: Send {
    fn decide(&mut self, direction: Direction, index: u64, message: &Message) -> Fault;
}

impl<F> Script for F
where
    F: FnMut(Direction, u64, &Message) -> Fault + Send,
{
    fn decide(&mut self, direction: Direction, index: u64, message: &Message) -> Fault {
        self(direction, index, message)
    }
}

pub struct FaultyLink<L, S> {
    inner: L,
    script: S,
    sent: u64,
    received: u64,
    held_out: Option<Message>,
    held_in: Option<Message>,
    queued_in: VecDeque<Message>,
    disconnected: bool,
}

impl<L, S> std::fmt::Debug for FaultyLink<L, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaultyLink")
            .field("sent", &self.sent)
            .field("received", &self.received)
            .field("disconnected", &self.disconnected)
            .finish_non_exhaustive()
    }
}

impl<L: Link, S: Script> FaultyLink<L, S> {
    pub fn new(inner: L, script: S) -> Self {
        Self {
            inner,
            script,
            sent: 0,
            received: 0,
            held_out: None,
            held_in: None,
            queued_in: VecDeque::new(),
            disconnected: false,
        }
    }
}

impl<L: Link, S: Script> Link for FaultyLink<L, S> {
    fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        if self.disconnected {
            return Err(TransportError::Closed);
        }
        self.sent += 1;
        match self.script.decide(Direction::Outgoing, self.sent, message) {
            Fault::Pass => {
                self.inner.send(message)?;
                if let Some(held) = self.held_out.take() {
                    self.inner.send(&held)?;
                }
                Ok(())
            }
            Fault::Drop => Ok(()),
            Fault::Duplicate => {
                self.inner.send(message)?;
                self.inner.send(message)
            }
            Fault::Hold => {
                if let Some(previous) = self.held_out.replace(message.clone()) {
                    self.inner.send(&previous)?;
                }
                Ok(())
            }
            Fault::Disconnect => {
                self.disconnected = true;
                self.inner.close();
                Err(TransportError::Closed)
            }
        }
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Message, TransportError> {
        loop {
            if let Some(message) = self.queued_in.pop_front() {
                return Ok(message);
            }
            if self.disconnected {
                return Err(TransportError::Closed);
            }
            let message = self.inner.receive(timeout)?;
            self.received += 1;
            match self.script.decide(Direction::Incoming, self.received, &message) {
                Fault::Pass => {
                    if let Some(held) = self.held_in.take() {
                        self.queued_in.push_back(held);
                    }
                    return Ok(message);
                }
                Fault::Drop => {}
                Fault::Duplicate => {
                    self.queued_in.push_back(message.clone());
                    return Ok(message);
                }
                Fault::Hold => {
                    if let Some(previous) = self.held_in.replace(message) {
                        self.queued_in.push_back(previous);
                    }
                }
                Fault::Disconnect => {
                    self.disconnected = true;
                    self.inner.close();
                    return Err(TransportError::Closed);
                }
            }
        }
    }

    fn set_limits(&mut self, limits: Limits) {
        self.inner.set_limits(limits);
    }

    fn peer_fingerprint(&self) -> Option<Fingerprint> {
        self.inner.peer_fingerprint()
    }

    fn close(&mut self) {
        self.disconnected = true;
        self.inner.close();
    }
}
