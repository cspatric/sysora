use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::Deadline;
use crate::LabError;

const MAXIMUM_CONNECTIONS: usize = 256;
const MAXIMUM_SAMPLES: usize = 1_000_000;
const MAXIMUM_RATE: u32 = 20_000;
const RESPONSE: [u8; 513] = {
    let mut bytes = [b'x'; 513];
    bytes[512] = b'\n';
    bytes
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub requests: u64,
    pub errors: u64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

pub fn percentile(sorted: &[f64], percent: usize) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (sorted.len().saturating_mul(percent)).div_ceil(100);
    sorted.get(rank.clamp(1, sorted.len()) - 1).copied()
}

pub fn summarize(mut latencies: Vec<f64>, errors: u64) -> Report {
    latencies.sort_by(f64::total_cmp);
    Report {
        requests: u64::try_from(latencies.len()).unwrap_or(u64::MAX),
        errors,
        p50_ms: percentile(&latencies, 50),
        p95_ms: percentile(&latencies, 95),
        p99_ms: percentile(&latencies, 99),
    }
}

fn handle(stream: TcpStream, deadline: Deadline) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_nodelay(true);
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while !deadline.expired() {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => {
                let mut value: u64 = 1;
                for _ in 0..20_000 {
                    value = std::hint::black_box(value.wrapping_mul(31).wrapping_add(7));
                }
                std::hint::black_box(value);
                if writer.write_all(&RESPONSE).is_err() {
                    return;
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => return,
        }
    }
}

pub fn serve(port_file: &Path, deadline: Deadline) -> Result<(), LabError> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|error| LabError::io(port_file, error))?;
    listener.set_nonblocking(true).map_err(|error| LabError::io(port_file, error))?;
    let port = listener.local_addr().map_err(|error| LabError::io(port_file, error))?.port();
    fs::write(port_file, port.to_string()).map_err(|error| LabError::io(port_file, error))?;
    let active = Arc::new(AtomicUsize::new(0));
    while !deadline.expired() {
        match listener.accept() {
            Ok((stream, _)) => {
                if active.load(Ordering::Relaxed) >= MAXIMUM_CONNECTIONS {
                    continue;
                }
                let counter = Arc::clone(&active);
                counter.fetch_add(1, Ordering::Relaxed);
                thread::spawn(move || {
                    handle(stream, deadline);
                    counter.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Err(_) => deadline.sleep(Duration::from_millis(5)),
        }
    }
    Ok(())
}

fn connect(port_file: &Path) -> Option<TcpStream> {
    let port: u16 = fs::read_to_string(port_file).ok()?.trim().parse().ok()?;
    let stream = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(300),
    )
    .ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(1000))).ok()?;
    stream.set_nodelay(true).ok()?;
    Some(stream)
}

fn exchange(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>) -> bool {
    let mut line = String::new();
    stream.write_all(b"GET\n").is_ok() && reader.read_line(&mut line).is_ok_and(|read| read > 0)
}

struct Totals {
    latencies: Mutex<Vec<f64>>,
    errors: AtomicUsize,
}

fn client(port_file: &Path, period: Duration, deadline: Deadline, totals: &Totals) {
    let mut session: Option<(TcpStream, BufReader<TcpStream>)> = None;
    let mut next = Instant::now();
    while !deadline.expired() {
        if session.is_none() {
            session = connect(port_file).and_then(|stream| {
                let reader = BufReader::new(stream.try_clone().ok()?);
                Some((stream, reader))
            });
            if session.is_none() {
                totals.errors.fetch_add(1, Ordering::Relaxed);
                deadline.sleep(Duration::from_millis(100));
                continue;
            }
        }
        if let Some((stream, reader)) = session.as_mut() {
            let started = Instant::now();
            if exchange(stream, reader) {
                let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
                if let Ok(mut latencies) = totals.latencies.lock()
                    && latencies.len() < MAXIMUM_SAMPLES
                {
                    latencies.push(milliseconds);
                }
            } else {
                totals.errors.fetch_add(1, Ordering::Relaxed);
                session = None;
            }
        }
        next += period;
        let now = Instant::now();
        if next > now {
            deadline.sleep(next - now);
        } else {
            next = now;
        }
    }
}

pub fn request(
    port_file: &Path,
    rate: u32,
    connections: u32,
    deadline: Deadline,
    report: Option<&Path>,
) -> Result<(), LabError> {
    if rate == 0 || rate > MAXIMUM_RATE {
        return Err(LabError::invalid(format!("rate must be from 1 to {MAXIMUM_RATE}")));
    }
    let connections = usize::try_from(connections).unwrap_or(usize::MAX);
    if connections == 0 || connections > MAXIMUM_CONNECTIONS {
        return Err(LabError::invalid(format!(
            "connections must be from 1 to {MAXIMUM_CONNECTIONS}"
        )));
    }
    let share = f64::from(rate) / f64::from(u32::try_from(connections).unwrap_or(1));
    let period = Duration::from_secs_f64(1.0 / share.max(0.01));
    let totals =
        Arc::new(Totals { latencies: Mutex::new(Vec::new()), errors: AtomicUsize::new(0) });
    let handles: Vec<_> = (0..connections)
        .map(|_| {
            let totals = Arc::clone(&totals);
            let port_file = port_file.to_path_buf();
            thread::spawn(move || client(&port_file, period, deadline, &totals))
        })
        .collect();
    for handle in handles {
        let _ = handle.join();
    }
    let latencies = totals.latencies.lock().map(|guard| guard.clone()).unwrap_or_default();
    let summary = summarize(
        latencies,
        u64::try_from(totals.errors.load(Ordering::Relaxed)).unwrap_or(u64::MAX),
    );
    if let Some(path) = report {
        let text = serde_json::to_string(&summary)?;
        fs::write(path, text).map_err(|error| LabError::io(path, error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Deadline, percentile, request, serve, summarize};

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&values, 50), Some(50.0));
        assert_eq!(percentile(&values, 95), Some(95.0));
        assert_eq!(percentile(&values, 99), Some(99.0));
        assert_eq!(percentile(&[], 50), None);
        assert_eq!(percentile(&[3.0], 99), Some(3.0));
    }

    #[test]
    fn a_summary_counts_requests_and_errors() {
        let report = summarize(vec![3.0, 1.0, 2.0], 4);
        assert_eq!(report.requests, 3);
        assert_eq!(report.errors, 4);
        assert_eq!(report.p50_ms, Some(2.0));
        assert!(summarize(Vec::new(), 0).p95_ms.is_none());
    }

    #[test]
    fn the_client_measures_a_running_server_and_counts_errors_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let port_file = dir.path().join("port");
        let server_port = port_file.clone();
        let server = std::thread::spawn(move || serve(&server_port, Deadline::after(2)));
        for _ in 0..50 {
            if port_file.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let report = dir.path().join("report.json");
        request(&port_file, 50, 2, Deadline::after(1), Some(&report)).unwrap();
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(text.contains("\"errors\":0"), "{text}");
        assert!(!text.contains("\"requests\":0"), "{text}");
        server.join().unwrap().unwrap();
        let missing = dir.path().join("none");
        let absent = dir.path().join("absent.json");
        request(&missing, 10, 1, Deadline::after(1), Some(&absent)).unwrap();
        let text = std::fs::read_to_string(&absent).unwrap();
        assert!(text.contains("\"requests\":0"), "{text}");
        assert!(!text.contains("\"errors\":0"), "{text}");
    }

    #[test]
    fn rate_and_connections_are_bounded() {
        let path = std::path::Path::new("/nonexistent");
        assert!(request(path, 0, 1, Deadline::after(0), None).is_err());
        assert!(request(path, 10, 0, Deadline::after(0), None).is_err());
        assert!(request(path, 10, 100_000, Deadline::after(0), None).is_err());
    }
}
