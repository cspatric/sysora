use std::fmt;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

pub const MAX_NAME_BYTES: usize = 128;
pub const CONTAINER_ID_LENGTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeviceNumber {
    pub major: u32,
    pub minor: u32,
}

impl DeviceNumber {
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.split_once(':')?;
        Some(Self { major: major.parse().ok()?, minor: minor.parse().ok()? })
    }
}

impl fmt::Display for DeviceNumber {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.major, self.minor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcessKey {
    pub pid: u32,
    pub started: u64,
}

impl ProcessKey {
    pub const fn new(pid: u32, started: u64) -> Self {
        Self { pid, started }
    }
}

impl fmt::Display for ProcessKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{}", self.pid, self.started)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SocketKey {
    pub netns: u64,
    pub inode: u64,
}

impl SocketKey {
    pub const fn new(netns: u64, inode: u64) -> Self {
        Self { netns, inode }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MountKey {
    pub namespace: u64,
    pub id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileKey {
    pub device: DeviceNumber,
    pub inode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ListenerKey {
    pub netns: u64,
    pub protocol: Protocol,
    pub address: IpAddr,
    pub port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PeerKey {
    pub fingerprint: u64,
    pub protocol: Protocol,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnitName(String);

impl UnitName {
    pub const SUFFIXES: [&'static str; 11] = [
        ".service",
        ".scope",
        ".slice",
        ".socket",
        ".mount",
        ".automount",
        ".timer",
        ".swap",
        ".path",
        ".target",
        ".device",
    ];

    pub fn parse(text: &str) -> Option<Self> {
        let valid = text.len() <= MAX_NAME_BYTES
            && text.len() > 1
            && Self::SUFFIXES
                .iter()
                .any(|suffix| text.len() > suffix.len() && text.ends_with(suffix))
            && text.chars().all(|character| {
                character.is_ascii_alphanumeric() || "-_.@\\:".contains(character)
            });
        valid.then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UnitName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ContainerId(String);

impl ContainerId {
    pub fn parse(text: &str) -> Option<Self> {
        let valid = text.len() == CONTAINER_ID_LENGTH
            && text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        valid.then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn short(&self) -> &str {
        self.0.get(..12).unwrap_or(&self.0)
    }
}

impl fmt::Display for ContainerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntityKey {
    Process(ProcessKey),
    Cgroup { id: u64 },
    Unit(UnitName),
    Container(ContainerId),
    Mount(MountKey),
    Socket(SocketKey),
    Listener(ListenerKey),
    Device(DeviceNumber),
    File(FileKey),
    Peer(PeerKey),
}

impl EntityKey {
    pub const fn kind(&self) -> EntityKind {
        match self {
            Self::Process(_) => EntityKind::Process,
            Self::Cgroup { .. } => EntityKind::Cgroup,
            Self::Unit(_) => EntityKind::Unit,
            Self::Container(_) => EntityKind::Container,
            Self::Mount(_) => EntityKind::Mount,
            Self::Socket(_) => EntityKind::Socket,
            Self::Listener(_) => EntityKind::Listener,
            Self::Device(_) => EntityKind::Device,
            Self::File(_) => EntityKind::File,
            Self::Peer(_) => EntityKind::Peer,
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Unit(name) => name.as_str().len(),
            Self::Container(id) => id.as_str().len(),
            _ => 0,
        }
    }
}

impl fmt::Display for EntityKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Process(key) => write!(formatter, "process:{key}"),
            Self::Cgroup { id } => write!(formatter, "cgroup:{id}"),
            Self::Unit(name) => write!(formatter, "unit:{name}"),
            Self::Container(id) => write!(formatter, "container:{}", id.short()),
            Self::Mount(key) => write!(formatter, "mount:{}/{}", key.namespace, key.id),
            Self::Socket(key) => write!(formatter, "socket:{}/{}", key.netns, key.inode),
            Self::Listener(key) => {
                write!(formatter, "listener:{}://{}:{}", key.protocol, key.address, key.port)
            }
            Self::Device(number) => write!(formatter, "device:{number}"),
            Self::File(key) => write!(formatter, "file:{}/{}", key.device, key.inode),
            Self::Peer(key) => {
                write!(formatter, "peer:{}://{:016x}:{}", key.protocol, key.fingerprint, key.port)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Process,
    Cgroup,
    Unit,
    Container,
    Mount,
    Socket,
    Listener,
    Device,
    File,
    Peer,
}

impl EntityKind {
    pub const ALL: [Self; 10] = [
        Self::Process,
        Self::Cgroup,
        Self::Unit,
        Self::Container,
        Self::Mount,
        Self::Socket,
        Self::Listener,
        Self::Device,
        Self::File,
        Self::Peer,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Process => "process",
            Self::Cgroup => "cgroup",
            Self::Unit => "unit",
            Self::Container => "container",
            Self::Mount => "mount",
            Self::Socket => "socket",
            Self::Listener => "listener",
            Self::Device => "device",
            Self::File => "file",
            Self::Peer => "peer",
        }
    }

    pub const fn retention_rank(self) -> u8 {
        match self {
            Self::Peer => 0,
            Self::Socket => 1,
            Self::Listener => 2,
            Self::File => 3,
            Self::Process => 4,
            Self::Mount => 5,
            Self::Device => 6,
            Self::Cgroup => 7,
            Self::Unit => 8,
            Self::Container => 9,
        }
    }
}

impl fmt::Display for EntityKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::{
        ContainerId, DeviceNumber, EntityKey, EntityKind, ListenerKey, PeerKey, ProcessKey,
        Protocol, SocketKey, UnitName,
    };

    #[test]
    fn device_numbers_round_trip_through_text() {
        assert_eq!(DeviceNumber::parse("8:16"), Some(DeviceNumber::new(8, 16)));
        assert_eq!(DeviceNumber::new(259, 1).to_string(), "259:1");
        assert_eq!(DeviceNumber::parse("8"), None);
        assert_eq!(DeviceNumber::parse("a:b"), None);
        assert_eq!(DeviceNumber::parse("8:"), None);
    }

    #[test]
    fn container_identifiers_must_be_sixty_four_lowercase_hex_digits() {
        let good = "0123456789abcdef".repeat(4);
        assert!(ContainerId::parse(&good).is_some());
        assert_eq!(ContainerId::parse(&good).unwrap().short(), "0123456789ab");
        assert!(ContainerId::parse(&good[..63]).is_none());
        assert!(ContainerId::parse(&format!("{good}0")).is_none());
        assert!(ContainerId::parse(&good.to_uppercase()).is_none());
        assert!(ContainerId::parse(&format!("g{}", &good[1..])).is_none());
    }

    #[test]
    fn unit_names_need_a_known_suffix_and_a_safe_alphabet() {
        assert!(UnitName::parse("sshd.service").is_some());
        assert!(UnitName::parse("user@1000.service").is_some());
        assert!(UnitName::parse("system-getty.slice").is_some());
        assert!(UnitName::parse(".service").is_none());
        assert!(UnitName::parse("a/b.service").is_none());
        assert!(UnitName::parse("a b.service").is_none());
        assert!(UnitName::parse("plain").is_none());
        let long = format!("{}.service", "a".repeat(130));
        assert!(UnitName::parse(&long).is_none());
    }

    #[test]
    fn keys_know_their_kind_and_print_without_ambiguity() {
        let process = EntityKey::Process(ProcessKey::new(10, 99));
        assert_eq!(process.kind(), EntityKind::Process);
        assert_eq!(process.to_string(), "process:10@99");
        let listener = EntityKey::Listener(ListenerKey {
            netns: 1,
            protocol: Protocol::Tcp,
            address: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
            port: 8080,
        });
        assert_eq!(listener.to_string(), "listener:tcp://192.0.2.1:8080");
        let socket = EntityKey::Socket(SocketKey::new(4, 5));
        assert_eq!(socket.to_string(), "socket:4/5");
        let peer = EntityKey::Peer(PeerKey { fingerprint: 255, protocol: Protocol::Udp, port: 53 });
        assert_eq!(peer.to_string(), "peer:udp://00000000000000ff:53");
    }

    #[test]
    fn every_kind_has_a_distinct_retention_rank() {
        let mut ranks: Vec<u8> = EntityKind::ALL.iter().map(|kind| kind.retention_rank()).collect();
        ranks.sort_unstable();
        ranks.dedup();
        assert_eq!(ranks.len(), EntityKind::ALL.len());
    }

    #[test]
    fn two_processes_with_the_same_pid_and_different_start_times_are_different_keys() {
        assert_ne!(ProcessKey::new(7, 1), ProcessKey::new(7, 2));
        assert_ne!(
            EntityKey::Process(ProcessKey::new(7, 1)),
            EntityKey::Process(ProcessKey::new(7, 2))
        );
    }

    #[test]
    fn keys_serialize_with_their_kind_tag() {
        let key = EntityKey::Cgroup { id: 12 };
        let text = serde_json::to_string(&key).unwrap();
        assert_eq!(text, r#"{"kind":"cgroup","id":12}"#);
        let back: EntityKey = serde_json::from_str(&text).unwrap();
        assert_eq!(back, key);
    }
}
