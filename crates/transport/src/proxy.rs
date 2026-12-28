use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Default)]
struct State {
    partitioned: AtomicBool,
    stopped: AtomicBool,
    delay_ms: AtomicU64,
    cut_after: AtomicU64,
    connections: AtomicU64,
    forwarded: AtomicU64,
    open: Mutex<Vec<TcpStream>>,
}

#[derive(Debug)]
pub struct FaultProxy {
    address: SocketAddr,
    state: Arc<State>,
}

impl FaultProxy {
    pub fn start(target: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let state = Arc::new(State::default());
        let accept_state = Arc::clone(&state);
        thread::spawn(move || accept_loop(&listener, target, &accept_state));
        Ok(Self { address, state })
    }

    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn set_partitioned(&self, partitioned: bool) {
        self.state.partitioned.store(partitioned, Ordering::SeqCst);
    }

    pub fn set_delay(&self, delay: Duration) {
        let millis = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        self.state.delay_ms.store(millis, Ordering::SeqCst);
    }

    pub fn set_cut_after(&self, bytes: Option<u64>) {
        self.state.cut_after.store(bytes.unwrap_or(0), Ordering::SeqCst);
    }

    pub fn drop_connections(&self) {
        if let Ok(mut open) = self.state.open.lock() {
            for stream in open.drain(..) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }

    #[must_use]
    pub fn connections(&self) -> u64 {
        self.state.connections.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn forwarded_bytes(&self) -> u64 {
        self.state.forwarded.load(Ordering::SeqCst)
    }
}

impl Drop for FaultProxy {
    fn drop(&mut self) {
        self.state.stopped.store(true, Ordering::SeqCst);
        self.drop_connections();
    }
}

fn accept_loop(listener: &TcpListener, target: SocketAddr, state: &Arc<State>) {
    while !state.stopped.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((client, _)) => {
                state.connections.fetch_add(1, Ordering::SeqCst);
                let Ok(upstream) = TcpStream::connect_timeout(&target, Duration::from_secs(2))
                else {
                    let _ = client.shutdown(Shutdown::Both);
                    continue;
                };
                let (Ok(client_copy), Ok(upstream_copy)) =
                    (client.try_clone(), upstream.try_clone())
                else {
                    continue;
                };
                if let Ok(mut open) = state.open.lock() {
                    open.push(client_copy);
                    open.push(upstream_copy);
                }
                let budget = Arc::new(AtomicU64::new(state.cut_after.load(Ordering::SeqCst)));
                let cut = state.cut_after.load(Ordering::SeqCst) != 0;
                if let (Ok(client_read), Ok(upstream_read)) =
                    (client.try_clone(), upstream.try_clone())
                {
                    let forward_state = Arc::clone(state);
                    let forward_budget = Arc::clone(&budget);
                    thread::spawn(move || {
                        pump(client_read, upstream, &forward_state, &forward_budget, cut);
                    });
                    let back_state = Arc::clone(state);
                    thread::spawn(move || pump(upstream_read, client, &back_state, &budget, cut));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn pump(
    mut from: TcpStream,
    mut to: TcpStream,
    state: &Arc<State>,
    budget: &Arc<AtomicU64>,
    cut: bool,
) {
    let _ = from.set_read_timeout(Some(Duration::from_millis(20)));
    let mut buffer = [0_u8; 4096];
    loop {
        if state.stopped.load(Ordering::SeqCst) {
            break;
        }
        if state.partitioned.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let delay = state.delay_ms.load(Ordering::SeqCst);
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
                let mut allowed = read;
                if cut {
                    let remaining = budget.load(Ordering::SeqCst);
                    let take = u64::try_from(read).unwrap_or(u64::MAX).min(remaining);
                    budget.fetch_sub(take, Ordering::SeqCst);
                    allowed = usize::try_from(take).unwrap_or(read);
                }
                if allowed > 0 {
                    if to.write_all(&buffer[..allowed]).is_err() {
                        break;
                    }
                    state
                        .forwarded
                        .fetch_add(u64::try_from(allowed).unwrap_or(0), Ordering::SeqCst);
                }
                if cut && budget.load(Ordering::SeqCst) == 0 {
                    break;
                }
            }
            Err(error)
                if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }
    let _ = to.shutdown(Shutdown::Both);
    let _ = from.shutdown(Shutdown::Both);
}
