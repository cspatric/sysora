use std::fs;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use sysora_collectors::{CollectContext, Collector, SockDiagCollector, SockDiagSettings};
use sysora_host::HostPaths;
use sysora_telemetry::{Sample, Timestamp};

const PAIRS: usize = 300;

#[test]
#[ignore = "asks the running kernel about its TCP sockets and opens loopback connections"]
fn the_collector_counts_the_sockets_of_this_host_like_procfs_does() {
    fn round(
        collector: &mut SockDiagCollector,
        paths: &HostPaths,
        seconds: u64,
    ) -> (Vec<Sample>, Duration) {
        let context = CollectContext::new(paths, Timestamp::from_unix_millis(seconds * 1_000))
            .elapsed(Duration::from_secs(seconds));
        let started = Instant::now();
        let samples = collector.collect(&context).unwrap();
        let took = started.elapsed();
        let notes = context.notes().take();
        assert!(notes.is_empty(), "{notes:?}");
        (samples, took)
    }

    fn state(samples: &[Sample], name: &str) -> f64 {
        samples
            .iter()
            .find(|sample| {
                sample.metric.name() == "net.tcp_diag_sockets"
                    && sample.labels.get("state") == Some(name)
            })
            .unwrap()
            .value
    }

    fn metric(samples: &[Sample], name: &str) -> f64 {
        samples.iter().find(|sample| sample.metric.name() == name).unwrap().value
    }

    fn procfs_states() -> [u64; 12] {
        let mut counts = [0_u64; 12];
        for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let text = fs::read_to_string(file).unwrap();
            for line in text.lines().skip(1) {
                let state = line.split_whitespace().nth(3).unwrap_or("0");
                let index = usize::from(u8::from_str_radix(state, 16).unwrap_or(0));
                counts[index.min(11)] += 1;
            }
        }
        counts
    }

    let paths = HostPaths::default();
    let mut collector = SockDiagCollector::new(SockDiagSettings::default());
    let (before, took) = round(&mut collector, &paths, 0);
    let proc = procfs_states();
    println!("idle host: dump in {took:?}");
    for (name, index) in [("established", 1), ("listen", 10), ("time_wait", 6)] {
        println!("  {name}: netlink {} procfs {}", state(&before, name), proc[index]);
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut clients = Vec::new();
    let mut servers = Vec::new();
    for _ in 0..PAIRS {
        clients.push(TcpStream::connect(address).unwrap());
        servers.push(listener.accept().unwrap().0);
    }
    clients[0].write_all(&[7_u8; 1_000]).unwrap();
    std::thread::sleep(Duration::from_millis(200));

    let (after, took) = round(&mut collector, &paths, 10);
    let proc = procfs_states();
    let started = Instant::now();
    let _ = procfs_states();
    let proc_took = started.elapsed();
    println!(
        "with {} extra connections: dump in {took:?}, procfs read in {proc_took:?}",
        2 * PAIRS
    );
    for (name, index) in [("established", 1), ("listen", 10), ("time_wait", 6)] {
        println!("  {name}: netlink {} procfs {}", state(&after, name), proc[index]);
    }
    println!("  recv queue {}", metric(&after, "net.tcp_diag_recv_queue_bytes"));
    println!("  send queue {}", metric(&after, "net.tcp_diag_send_queue_bytes"));
    println!("  dropped {}", metric(&after, "net.tcp_diag_dropped_total"));
    assert!(
        state(&after, "established")
            >= state(&before, "established") + f64::from(u32::try_from(2 * PAIRS).unwrap())
    );
    assert!(state(&after, "listen") >= state(&before, "listen") + 1.0);
    assert!(
        metric(&after, "net.tcp_diag_recv_queue_bytes")
            + metric(&after, "net.tcp_diag_send_queue_bytes")
            >= 1_000.0
    );
    assert!(
        metric(&after, "net.tcp_diag_recv_queue_max_bytes")
            + metric(&after, "net.tcp_diag_send_queue_max_bytes")
            >= 1_000.0
    );
    drop((clients, servers, listener));
}
