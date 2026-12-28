use thiserror::Error;

pub(crate) const HEADER: usize = 16;
pub(crate) const RECORD: usize = 72;
pub(crate) const STATES: usize = 11;

const NLMSG_NOOP: u16 = 1;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLM_F_DUMP_INTR: u16 = 0x10;
const LISTEN: u8 = 10;

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum DiagError {
    #[error("the kernel answered the query with the error number {0}")]
    Kernel(i32),
    #[error("a netlink message is cut short")]
    Truncated,
    #[error("a netlink message declares a length that cannot be right")]
    BadLength,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Progress {
    More,
    Done,
    Stop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) states: [u64; STATES],
    pub(crate) recv_bytes: u64,
    pub(crate) send_bytes: u64,
    pub(crate) max_recv: u64,
    pub(crate) max_send: u64,
    pub(crate) listen_full: u64,
    pub(crate) retransmitting: u64,
    pub(crate) sockets: u64,
    pub(crate) dropped: u64,
    pub(crate) interrupted: bool,
    pub(crate) limit_hit: bool,
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_ne_bytes(bytes.try_into().ok()?))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_ne_bytes(bytes.try_into().ok()?))
}

fn read_i32(data: &[u8], offset: usize) -> Option<i32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(i32::from_ne_bytes(bytes.try_into().ok()?))
}

impl Tally {
    fn record(&mut self, payload: &[u8]) {
        if payload.len() < RECORD {
            self.dropped += 1;
            return;
        }
        let state = payload.get(1).copied().unwrap_or(0);
        let retrans = payload.get(3).copied().unwrap_or(0);
        let (Some(rqueue), Some(wqueue)) = (read_u32(payload, 56), read_u32(payload, 60)) else {
            self.dropped += 1;
            return;
        };
        let Some(slot) = usize::from(state).checked_sub(1).filter(|slot| *slot < STATES) else {
            self.dropped += 1;
            return;
        };
        self.sockets += 1;
        self.states[slot] += 1;
        if state == LISTEN {
            if wqueue > 0 && rqueue >= wqueue {
                self.listen_full += 1;
            }
        } else {
            let (recv, send) = (u64::from(rqueue), u64::from(wqueue));
            self.recv_bytes = self.recv_bytes.saturating_add(recv);
            self.send_bytes = self.send_bytes.saturating_add(send);
            self.max_recv = self.max_recv.max(recv);
            self.max_send = self.max_send.max(send);
        }
        if retrans > 0 {
            self.retransmitting += 1;
        }
    }
}

pub(crate) fn absorb(
    data: &[u8],
    tally: &mut Tally,
    max_sockets: u64,
) -> Result<Progress, DiagError> {
    let mut offset = 0_usize;
    while offset < data.len() {
        let length = read_u32(data, offset).ok_or(DiagError::Truncated)?;
        let length = usize::try_from(length).map_err(|_| DiagError::BadLength)?;
        let kind = read_u16(data, offset + 4).ok_or(DiagError::Truncated)?;
        let flags = read_u16(data, offset + 6).ok_or(DiagError::Truncated)?;
        if length < HEADER {
            return Err(DiagError::BadLength);
        }
        let end = offset.checked_add(length).ok_or(DiagError::BadLength)?;
        let payload = data.get(offset + HEADER..end).ok_or(DiagError::Truncated)?;
        if flags & NLM_F_DUMP_INTR != 0 {
            tally.interrupted = true;
        }
        match kind {
            NLMSG_DONE => {
                return match read_i32(payload, 0) {
                    Some(code) if code < 0 => Err(DiagError::Kernel(code.saturating_neg())),
                    _ => Ok(Progress::Done),
                };
            }
            NLMSG_ERROR => match read_i32(payload, 0) {
                Some(0) => {}
                Some(code) => return Err(DiagError::Kernel(code.saturating_neg())),
                None => return Err(DiagError::Truncated),
            },
            NLMSG_NOOP => {}
            other => {
                if tally.sockets.saturating_add(tally.dropped) >= max_sockets {
                    tally.limit_hit = true;
                    return Ok(Progress::Stop);
                }
                if other == SOCK_DIAG_BY_FAMILY {
                    tally.record(payload);
                } else {
                    tally.dropped += 1;
                }
            }
        }
        offset = offset.saturating_add(length.saturating_add(3) & !3);
    }
    Ok(Progress::More)
}
