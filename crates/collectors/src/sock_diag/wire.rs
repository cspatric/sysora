use std::io;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::netlink::{self, SocketAddrNetlink};
use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketFlags, SocketType};

pub(crate) const AF_INET: u8 = 2;
pub(crate) const AF_INET6: u8 = 10;
pub(crate) const RECEIVE_BUFFER: usize = 64 * 1024;

const IPPROTO_TCP: u8 = 6;
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLM_F_REQUEST: u16 = 0x01;
const NLM_F_DUMP: u16 = 0x300;
const ALL_STATES: u32 = u32::MAX;
const REQUEST_LENGTH: u32 = 72;

pub(crate) fn request(family: u8, sequence: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(72);
    message.extend_from_slice(&REQUEST_LENGTH.to_ne_bytes());
    message.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    message.extend_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
    message.extend_from_slice(&sequence.to_ne_bytes());
    message.extend_from_slice(&0_u32.to_ne_bytes());
    message.extend_from_slice(&[family, IPPROTO_TCP, 0, 0]);
    message.extend_from_slice(&ALL_STATES.to_ne_bytes());
    message.extend_from_slice(&[0_u8; 48]);
    message
}

pub(crate) trait Wire: Send {
    fn send(&mut self, request: &[u8]) -> io::Result<()>;

    fn receive(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize>;
}

#[derive(Debug)]
pub(crate) struct KernelWire {
    descriptor: OwnedFd,
}

fn refusal(error: Errno) -> io::Error {
    match error {
        Errno::ACCESS | Errno::PERM | Errno::AFNOSUPPORT => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a netlink socket is not allowed here, a seccomp filter or RestrictAddressFamilies may refuse AF_NETLINK",
        ),
        Errno::PROTONOSUPPORT => {
            io::Error::new(io::ErrorKind::Unsupported, "the kernel has no NETLINK_SOCK_DIAG")
        }
        other => io::Error::from(other),
    }
}

fn timespec(wait: Duration) -> Timespec {
    Timespec {
        tv_sec: wait.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: wait.subsec_nanos().into(),
    }
}

impl KernelWire {
    pub(crate) fn open() -> io::Result<Self> {
        let descriptor = rustix::net::socket_with(
            AddressFamily::NETLINK,
            SocketType::RAW,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            Some(netlink::SOCK_DIAG),
        )
        .map_err(refusal)?;
        Ok(Self { descriptor })
    }

    #[cfg(test)]
    pub(crate) fn from_descriptor(descriptor: OwnedFd) -> Self {
        Self { descriptor }
    }
}

impl Wire for KernelWire {
    fn send(&mut self, request: &[u8]) -> io::Result<()> {
        let sent = rustix::net::sendto(
            &self.descriptor,
            request,
            SendFlags::empty(),
            &SocketAddrNetlink::new(0, 0),
        )
        .map_err(io::Error::from)?;
        if sent == request.len() {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::WriteZero, "the query was sent in part"))
        }
    }

    fn receive(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            let mut watched = [PollFd::new(&self.descriptor, PollFlags::IN)];
            match poll(&mut watched, Some(&timespec(left))) {
                Ok(0) | Err(Errno::INTR) => continue,
                Ok(_) => {}
                Err(error) => return Err(io::Error::from(error)),
            }
            let capacity = buffer.len();
            match rustix::net::recv(&self.descriptor, &mut *buffer, RecvFlags::TRUNC) {
                Ok((stored, real)) => {
                    if real > capacity {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "a netlink datagram is larger than the receive buffer",
                        ));
                    }
                    return Ok(stored);
                }
                Err(Errno::AGAIN | Errno::INTR) => {}
                Err(error) => return Err(io::Error::from(error)),
            }
        }
    }
}
