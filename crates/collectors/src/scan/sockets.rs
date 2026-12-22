use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use sysora_graph::{Protocol, SocketKey, SocketRecord, SocketState};

const TCP_ESTABLISHED: u8 = 0x01;
const TCP_LISTEN: u8 = 0x0a;
const UDP_UNCONNECTED: u8 = 0x07;
const INODE_FIELD: usize = 9;

fn decode_address(hex: &str) -> Option<IpAddr> {
    match hex.len() {
        8 => {
            let word = u32::from_str_radix(hex, 16).ok()?;
            Some(IpAddr::V4(Ipv4Addr::from(word.to_le_bytes())))
        }
        32 => {
            let mut octets = [0_u8; 16];
            for (index, chunk) in octets.chunks_mut(4).enumerate() {
                let word = u32::from_str_radix(hex.get(index * 8..index * 8 + 8)?, 16).ok()?;
                chunk.copy_from_slice(&word.to_le_bytes());
            }
            Some(IpAddr::V6(Ipv6Addr::from(octets)))
        }
        _ => None,
    }
}

fn decode_endpoint(text: &str) -> Option<SocketAddr> {
    let (address, port) = text.split_once(':')?;
    Some(SocketAddr::new(decode_address(address)?, u16::from_str_radix(port, 16).ok()?))
}

const fn state_of(protocol: Protocol, code: u8) -> SocketState {
    match (protocol, code) {
        (Protocol::Tcp, TCP_LISTEN) | (Protocol::Udp, UDP_UNCONNECTED) => SocketState::Listen,
        (_, TCP_ESTABLISHED) => SocketState::Established,
        _ => SocketState::Other,
    }
}

fn parse_line(line: &str, netns: u64, protocol: Protocol) -> Option<SocketRecord> {
    let fields: Vec<&str> = line.split_ascii_whitespace().collect();
    let local = decode_endpoint(fields.get(1)?)?;
    let remote = decode_endpoint(fields.get(2)?)?;
    let code = u8::from_str_radix(fields.get(3)?, 16).ok()?;
    let inode: u64 = fields.get(INODE_FIELD)?.parse().ok()?;
    Some(SocketRecord {
        key: SocketKey::new(netns, inode),
        protocol,
        local,
        remote,
        state: state_of(protocol, code),
    })
}

#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub(crate) records: Vec<SocketRecord>,
    pub(crate) truncated: bool,
    pub(crate) malformed: usize,
}

pub(crate) fn parse_table(text: &str, netns: u64, protocol: Protocol, max: usize) -> Parsed {
    let mut parsed = Parsed::default();
    for line in text.lines().skip(1).filter(|line| !line.trim().is_empty()) {
        match parse_line(line, netns, protocol) {
            Some(record) if record.key.inode == 0 => {}
            Some(record) => {
                if parsed.records.len() >= max {
                    parsed.truncated = true;
                    break;
                }
                parsed.records.push(record);
            }
            None => parsed.malformed += 1,
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use sysora_fixtures::{
        FakeHost, SocketSpec, TCP_ESTABLISHED, TCP_LISTEN, Transport, UDP_UNCONNECTED,
        write_socket_tables,
    };
    use sysora_graph::{Protocol, SocketState};

    use super::{decode_address, parse_table};

    fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(a, b, c, d))
    }

    fn spec(
        transport: Transport,
        local: (IpAddr, u16),
        remote: (IpAddr, u16),
        state: u8,
        inode: u64,
    ) -> SocketSpec {
        SocketSpec {
            transport,
            local: local.0,
            local_port: local.1,
            remote: remote.0,
            remote_port: remote.1,
            state,
            inode,
            uid: 0,
        }
    }

    fn table(host: &FakeHost, transport: Transport) -> String {
        host.read(format!("net/{}", transport.file())).unwrap()
    }

    #[test]
    fn addresses_decode_the_way_the_kernel_prints_them() {
        assert_eq!(decode_address("0100007F"), Some(v4(127, 0, 0, 1)));
        assert_eq!(decode_address("0200000A"), Some(v4(10, 0, 0, 2)));
        assert_eq!(
            decode_address("00000000000000000000000001000000"),
            Some(IpAddr::V6(Ipv6Addr::LOCALHOST))
        );
        assert_eq!(decode_address("123"), None);
        assert_eq!(decode_address("ZZZZZZZZ"), None);
        assert_eq!(decode_address(&"G".repeat(32)), None);
    }

    #[test]
    fn the_fixture_encoding_and_the_parser_agree_for_both_families_and_protocols() {
        let mut host = FakeHost::new().unwrap();
        let sockets = [
            spec(Transport::Tcp, (v4(0, 0, 0, 0), 8080), (v4(0, 0, 0, 0), 0), TCP_LISTEN, 11),
            spec(
                Transport::Tcp,
                (v4(192, 0, 2, 10), 8080),
                (v4(198, 51, 100, 7), 40_000),
                TCP_ESTABLISHED,
                12,
            ),
            spec(
                Transport::Tcp6,
                (IpAddr::V6(Ipv6Addr::LOCALHOST), 5432),
                (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
                TCP_LISTEN,
                13,
            ),
            spec(Transport::Udp, (v4(0, 0, 0, 0), 53), (v4(0, 0, 0, 0), 0), UDP_UNCONNECTED, 14),
        ];
        write_socket_tables(&mut host, "net", &sockets).unwrap();
        let tcp = parse_table(&table(&host, Transport::Tcp), 7, Protocol::Tcp, 100);
        assert_eq!(tcp.records.len(), 2);
        assert_eq!(tcp.records[0].key.inode, 11);
        assert_eq!(tcp.records[0].key.netns, 7);
        assert_eq!(tcp.records[0].state, SocketState::Listen);
        assert_eq!(tcp.records[0].local.to_string(), "0.0.0.0:8080");
        assert_eq!(tcp.records[1].state, SocketState::Established);
        assert_eq!(tcp.records[1].remote.to_string(), "198.51.100.7:40000");
        let tcp6 = parse_table(&table(&host, Transport::Tcp6), 7, Protocol::Tcp, 100);
        assert_eq!(tcp6.records[0].local.to_string(), "[::1]:5432");
        let udp = parse_table(&table(&host, Transport::Udp), 7, Protocol::Udp, 100);
        assert_eq!(udp.records[0].state, SocketState::Listen);
        assert_eq!(udp.records[0].protocol, Protocol::Udp);
        assert_eq!(udp.malformed, 0);
    }

    #[test]
    fn sockets_without_an_owner_and_malformed_lines_are_skipped_and_counted() {
        let header = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let good = "   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5 1 0 100 0 0 10 0\n";
        let time_wait = "   1: 0100007F:1F90 0100007F:9C40 06 00000000:00000000 03:000001A0 00000000     0        0 0 3 0000000000000000\n";
        let broken = "   2: nonsense\n";
        let short = "   3: 0100007F:1F90 00000000:0000 0A\n";
        let parsed =
            parse_table(&format!("{header}{good}{time_wait}{broken}{short}"), 1, Protocol::Tcp, 10);
        assert_eq!(parsed.records.len(), 1);
        assert_eq!(parsed.malformed, 2);
        assert!(!parsed.truncated);
    }

    #[test]
    fn the_record_cap_truncates_and_says_so() {
        let mut host = FakeHost::new().unwrap();
        let sockets: Vec<SocketSpec> = (1..=20)
            .map(|inode| {
                spec(
                    Transport::Tcp,
                    (v4(0, 0, 0, 0), 1_000 + u16::try_from(inode).unwrap()),
                    (v4(0, 0, 0, 0), 0),
                    TCP_LISTEN,
                    inode,
                )
            })
            .collect();
        write_socket_tables(&mut host, "net", &sockets).unwrap();
        let parsed = parse_table(&table(&host, Transport::Tcp), 1, Protocol::Tcp, 5);
        assert_eq!(parsed.records.len(), 5);
        assert!(parsed.truncated);
        let all = parse_table(&table(&host, Transport::Tcp), 1, Protocol::Tcp, 20);
        assert_eq!(all.records.len(), 20);
        assert!(!all.truncated);
    }

    #[test]
    fn empty_and_header_only_tables_parse_to_nothing() {
        assert_eq!(parse_table("", 1, Protocol::Tcp, 5).records.len(), 0);
        assert_eq!(parse_table("header only\n", 1, Protocol::Tcp, 5).records.len(), 0);
    }
}
