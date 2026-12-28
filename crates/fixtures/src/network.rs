use std::fmt::Write as _;
use std::io;
use std::net::IpAddr;

use crate::FakeHost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
}

impl Transport {
    pub const fn file(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Tcp6 => "tcp6",
            Self::Udp => "udp",
            Self::Udp6 => "udp6",
        }
    }
}

pub const TCP_ESTABLISHED: u8 = 0x01;
pub const TCP_LISTEN: u8 = 0x0a;
pub const TCP_CLOSE_WAIT: u8 = 0x08;
pub const UDP_UNCONNECTED: u8 = 0x07;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketSpec {
    pub transport: Transport,
    pub local: IpAddr,
    pub local_port: u16,
    pub remote: IpAddr,
    pub remote_port: u16,
    pub state: u8,
    pub inode: u64,
    pub uid: u32,
}

fn encode(address: IpAddr) -> String {
    match address {
        IpAddr::V4(v4) => format!("{:08X}", u32::from_le_bytes(v4.octets())),
        IpAddr::V6(v6) => {
            let octets = v6.octets();
            let mut text = String::with_capacity(32);
            for chunk in octets.chunks(4) {
                let mut word = [0_u8; 4];
                word.copy_from_slice(chunk);
                let _ = write!(text, "{:08X}", u32::from_le_bytes(word));
            }
            text
        }
    }
}

impl SocketSpec {
    pub fn line(&self, slot: usize) -> String {
        format!(
            "{slot:>4}: {}:{:04X} {}:{:04X} {:02X} 00000000:00000000 00:00000000 00000000 {:>5}        0 {} 1 0000000000000000 100 0 0 10 0",
            encode(self.local),
            self.local_port,
            encode(self.remote),
            self.remote_port,
            self.state,
            self.uid,
            self.inode,
        )
    }
}

const HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

pub fn write_socket_tables(
    host: &mut FakeHost,
    directory: &str,
    sockets: &[SocketSpec],
) -> io::Result<()> {
    for transport in [Transport::Tcp, Transport::Tcp6, Transport::Udp, Transport::Udp6] {
        let mut text = String::from(HEADER);
        for (slot, socket) in
            sockets.iter().filter(|socket| socket.transport == transport).enumerate()
        {
            text.push_str(&socket.line(slot));
            text.push('\n');
        }
        host.write(format!("{directory}/{}", transport.file()), text)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountSpec {
    pub id: u32,
    pub parent: u32,
    pub major: u32,
    pub minor: u32,
    pub root: String,
    pub mount_point: String,
    pub options: String,
    pub fstype: String,
    pub source: String,
}

impl MountSpec {
    pub fn new(
        id: u32,
        major: u32,
        minor: u32,
        mount_point: &str,
        fstype: &str,
        source: &str,
    ) -> Self {
        Self {
            id,
            parent: 1,
            major,
            minor,
            root: "/".to_owned(),
            mount_point: mount_point.to_owned(),
            options: "rw,relatime".to_owned(),
            fstype: fstype.to_owned(),
            source: source.to_owned(),
        }
    }

    pub fn line(&self) -> String {
        format!(
            "{} {} {}:{} {} {} {} shared:{} - {} {} rw\n",
            self.id,
            self.parent,
            self.major,
            self.minor,
            escape(&self.root),
            escape(&self.mount_point),
            self.options,
            self.id,
            self.fstype,
            escape(&self.source)
        )
    }
}

fn escape(field: &str) -> String {
    let mut escaped = String::with_capacity(field.len());
    for character in field.chars() {
        match character {
            ' ' => escaped.push_str("\\040"),
            '\t' => escaped.push_str("\\011"),
            '\n' => escaped.push_str("\\012"),
            '\\' => escaped.push_str("\\134"),
            other => escaped.push(other),
        }
    }
    escaped
}

pub fn mountinfo_text(mounts: &[MountSpec]) -> String {
    mounts.iter().map(MountSpec::line).collect()
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{
        MountSpec, SocketSpec, TCP_ESTABLISHED, TCP_LISTEN, Transport, mountinfo_text,
        write_socket_tables,
    };
    use crate::FakeHost;

    fn loopback() -> IpAddr {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    }

    #[test]
    fn mount_fields_escape_spaces_the_way_the_kernel_does() {
        let spec = MountSpec::new(7, 8, 1, "/mnt/with space", "ext4", "/dev/a b");
        assert!(spec.line().contains(" /mnt/with\\040space "), "{}", spec.line());
        assert!(spec.line().ends_with(" ext4 /dev/a\\040b rw\n"), "{}", spec.line());
    }

    #[test]
    fn ipv4_addresses_use_the_kernel_byte_order() {
        let spec = SocketSpec {
            transport: Transport::Tcp,
            local: loopback(),
            local_port: 8080,
            remote: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            remote_port: 0,
            state: TCP_LISTEN,
            inode: 12_345,
            uid: 1000,
        };
        let line = spec.line(0);
        assert!(line.contains("0100007F:1F90 00000000:0000 0A "), "{line}");
        assert!(line.contains(" 12345 1 "));
    }

    #[test]
    fn ipv6_addresses_encode_four_host_order_words() {
        let spec = SocketSpec {
            transport: Transport::Tcp6,
            local: IpAddr::V6(Ipv6Addr::LOCALHOST),
            local_port: 443,
            remote: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            remote_port: 0,
            state: TCP_LISTEN,
            inode: 1,
            uid: 0,
        };
        assert!(spec.line(0).contains("00000000000000000000000001000000:01BB "));
    }

    #[test]
    fn tables_split_the_sockets_by_transport() {
        let mut host = FakeHost::new().unwrap();
        let tcp = SocketSpec {
            transport: Transport::Tcp,
            local: loopback(),
            local_port: 1,
            remote: loopback(),
            remote_port: 2,
            state: TCP_ESTABLISHED,
            inode: 10,
            uid: 0,
        };
        let udp = SocketSpec { transport: Transport::Udp, inode: 11, ..tcp };
        write_socket_tables(&mut host, "proc/net", &[tcp, udp]).unwrap();
        assert_eq!(host.read("proc/net/tcp").unwrap().lines().count(), 2);
        assert_eq!(host.read("proc/net/udp").unwrap().lines().count(), 2);
        assert_eq!(host.read("proc/net/tcp6").unwrap().lines().count(), 1);
    }

    #[test]
    fn mount_lines_follow_the_mountinfo_layout() {
        let mounts = [MountSpec::new(36, 8, 1, "/data", "ext4", "/dev/sda1")];
        let text = mountinfo_text(&mounts);
        assert_eq!(text, "36 1 8:1 / /data rw,relatime shared:36 - ext4 /dev/sda1 rw\n");
    }
}
