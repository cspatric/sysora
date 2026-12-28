use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sysora_telemetry::Timestamp;

use crate::{DeviceNumber, FileKey, MountKey, PeerKey, ProcessKey, Protocol, SocketKey, Source};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    Denied,
    Absent,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    Partial { examined: u32, total: u32 },
    Capped { examined: u32 },
    Unavailable { reason: Unavailable },
}

impl Completeness {
    pub const fn is_complete(&self) -> bool {
        matches!(self, Self::Complete)
    }

    pub const fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }

    pub const fn partial(examined: u32, total: u32) -> Self {
        if examined >= total { Self::Complete } else { Self::Partial { examined, total } }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    Complete(Vec<u32>),
    Truncated,
    Unavailable(Unavailable),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRecord {
    pub key: ProcessKey,
    pub parent: Option<u32>,
    pub name: String,
    pub state: char,
    pub cgroup: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessScan {
    pub at: Timestamp,
    pub listing: Listing,
    pub completeness: Completeness,
    pub records: Vec<ProcessRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CgroupRecord {
    pub id: u64,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CgroupScan {
    pub at: Timestamp,
    pub completeness: Completeness,
    pub records: Vec<CgroupRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketState {
    Listen,
    Established,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketRecord {
    pub key: SocketKey,
    pub protocol: Protocol,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub state: SocketState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketTable {
    pub netns: u64,
    pub completeness: Completeness,
    pub sockets: Vec<SocketRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketScan {
    pub at: Timestamp,
    pub tables: Vec<SocketTable>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DescriptorReport {
    pub process: ProcessKey,
    pub sockets: Vec<SocketKey>,
    pub mounts: Vec<MountKey>,
    pub files: Vec<FileKey>,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DescriptorScan {
    pub at: Timestamp,
    pub completeness: Completeness,
    pub reports: Vec<DescriptorReport>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountRecord {
    pub key: MountKey,
    pub device: DeviceNumber,
    pub mount_point: String,
    pub file_system: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountScan {
    pub at: Timestamp,
    pub namespace: u64,
    pub completeness: Completeness,
    pub mounts: Vec<MountRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRecord {
    pub key: FileKey,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileScan {
    pub at: Timestamp,
    pub completeness: Completeness,
    pub files: Vec<FileRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scan {
    Processes(ProcessScan),
    Cgroups(CgroupScan),
    Sockets(SocketScan),
    Descriptors(DescriptorScan),
    Mounts(MountScan),
    Files(FileScan),
}

impl Scan {
    pub const fn order(&self) -> u8 {
        match self {
            Self::Processes(_) => 0,
            Self::Cgroups(_) => 1,
            Self::Mounts(_) => 2,
            Self::Files(_) => 3,
            Self::Sockets(_) => 4,
            Self::Descriptors(_) => 5,
        }
    }

    pub const fn at(&self) -> Timestamp {
        match self {
            Self::Processes(scan) => scan.at,
            Self::Cgroups(scan) => scan.at,
            Self::Sockets(scan) => scan.at,
            Self::Descriptors(scan) => scan.at,
            Self::Mounts(scan) => scan.at,
            Self::Files(scan) => scan.at,
        }
    }

    pub const fn source(&self) -> Source {
        match self {
            Self::Processes(_) => Source::Processes,
            Self::Cgroups(_) => Source::Cgroups,
            Self::Sockets(_) => Source::Sockets,
            Self::Descriptors(_) => Source::Descriptors,
            Self::Mounts(_) => Source::Mounts,
            Self::Files(_) => Source::Files,
        }
    }
}

pub fn peer_key(salt: u64, address: IpAddr, port: u16, protocol: Protocol) -> PeerKey {
    let mut hasher = Sha256::new();
    hasher.update(salt.to_be_bytes());
    match address {
        IpAddr::V4(v4) => hasher.update(v4.octets()),
        IpAddr::V6(v6) => hasher.update(v6.octets()),
    }
    hasher.update(port.to_be_bytes());
    hasher.update([match protocol {
        Protocol::Tcp => 6_u8,
        Protocol::Udp => 17_u8,
    }]);
    let digest = hasher.finalize();
    let mut head = [0_u8; 8];
    head.copy_from_slice(digest.get(..8).unwrap_or(&[0; 8]));
    PeerKey { fingerprint: u64::from_be_bytes(head), protocol, port }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::{Completeness, peer_key};
    use crate::Protocol;

    #[test]
    fn partial_coverage_collapses_to_complete_when_everything_was_examined() {
        assert_eq!(Completeness::partial(5, 5), Completeness::Complete);
        assert_eq!(Completeness::partial(6, 5), Completeness::Complete);
        assert_eq!(Completeness::partial(3, 5), Completeness::Partial { examined: 3, total: 5 });
    }

    #[test]
    fn peer_fingerprints_depend_on_the_salt_the_address_and_the_port() {
        let address = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7));
        let base = peer_key(1, address, 443, Protocol::Tcp);
        assert_eq!(base, peer_key(1, address, 443, Protocol::Tcp));
        assert_ne!(base.fingerprint, peer_key(2, address, 443, Protocol::Tcp).fingerprint);
        assert_ne!(
            base.fingerprint,
            peer_key(1, IpAddr::V4(Ipv4Addr::new(192, 0, 2, 8)), 443, Protocol::Tcp).fingerprint
        );
        assert_ne!(base.fingerprint, peer_key(1, address, 444, Protocol::Tcp).fingerprint);
        assert_ne!(base.fingerprint, peer_key(1, address, 443, Protocol::Udp).fingerprint);
    }

    #[test]
    fn a_capped_read_is_neither_complete_nor_unavailable() {
        let capped = Completeness::Capped { examined: 8 };
        assert!(!capped.is_complete());
        assert!(!capped.is_unavailable());
        assert_eq!(serde_json::to_string(&capped).unwrap(), r#"{"state":"capped","examined":8}"#);
    }

    #[test]
    fn completeness_serializes_with_its_state_tag() {
        let text = serde_json::to_string(&Completeness::Partial { examined: 2, total: 9 }).unwrap();
        assert_eq!(text, r#"{"state":"partial","examined":2,"total":9}"#);
    }
}
