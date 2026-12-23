use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::Duration;

use rustix::event::PollFlags;
use rustix::io::Errno;
use rustix::net::netlink::SocketAddrNetlink;
use rustix::net::{AddressFamily, RecvFlags, SocketFlags, SocketType};

use crate::CollectError;
use crate::watch::{EventSource, wait_for};

pub const RTMGRP_LINK: u32 = 0x1;
pub const RTMGRP_IPV4_ROUTE: u32 = 0x40;
pub const RTMGRP_IPV6_ROUTE: u32 = 0x400;

const MAX_READS_PER_WAKE: usize = 64;
const READ_BUFFER: usize = 8_192;
const SOURCE: &str = "netlink:route";

#[derive(Debug)]
pub struct NetlinkSource {
    name: &'static str,
    collector: &'static str,
    groups: u32,
    descriptor: Option<OwnedFd>,
}

impl NetlinkSource {
    pub fn new(name: &'static str, collector: &'static str, groups: u32) -> Self {
        Self { name, collector, groups, descriptor: None }
    }

    #[cfg(test)]
    pub(crate) fn with_descriptor(
        name: &'static str,
        collector: &'static str,
        descriptor: OwnedFd,
    ) -> Self {
        Self { name, collector, groups: 0, descriptor: Some(descriptor) }
    }
}

fn refusal(error: Errno) -> io::Error {
    match error {
        Errno::ACCESS | Errno::PERM | Errno::AFNOSUPPORT => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a netlink socket is not allowed here, a seccomp filter or RestrictAddressFamilies may refuse AF_NETLINK",
        ),
        Errno::PROTONOSUPPORT => {
            io::Error::new(io::ErrorKind::Unsupported, "the kernel has no NETLINK_ROUTE")
        }
        other => io::Error::from(other),
    }
}

impl EventSource for NetlinkSource {
    fn name(&self) -> &'static str {
        self.name
    }

    fn collector(&self) -> &'static str {
        self.collector
    }

    fn arm(&mut self) -> Result<(), CollectError> {
        let source = Path::new(SOURCE);
        let descriptor = rustix::net::socket_with(
            AddressFamily::NETLINK,
            SocketType::RAW,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .map_err(|error| CollectError::read(source, refusal(error)))?;
        rustix::net::bind(&descriptor, &SocketAddrNetlink::new(0, self.groups))
            .map_err(|error| CollectError::read(source, refusal(error)))?;
        self.descriptor = Some(descriptor);
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> io::Result<bool> {
        let Some(descriptor) = &self.descriptor else {
            return Err(io::Error::from(io::ErrorKind::NotConnected));
        };
        if !wait_for(descriptor, PollFlags::IN, timeout)? {
            return Ok(false);
        }
        let mut buffer = [0_u8; READ_BUFFER];
        for _ in 0..MAX_READS_PER_WAKE {
            match rustix::net::recv(descriptor, &mut buffer[..], RecvFlags::TRUNC) {
                Err(Errno::AGAIN) => break,
                Ok(_) | Err(Errno::INTR | Errno::NOBUFS) => {}
                Err(error) => return Err(io::Error::from(error)),
            }
        }
        Ok(true)
    }
}

pub fn netlink_sources() -> Vec<Box<dyn EventSource>> {
    vec![
        Box::new(NetlinkSource::new("netlink-link", "network", RTMGRP_LINK)),
        Box::new(NetlinkSource::new(
            "netlink-route",
            "network",
            RTMGRP_IPV4_ROUTE | RTMGRP_IPV6_ROUTE,
        )),
    ]
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixDatagram;
    use std::time::{Duration, Instant};

    use super::{
        NetlinkSource, RTMGRP_IPV4_ROUTE, RTMGRP_IPV6_ROUTE, RTMGRP_LINK, netlink_sources,
    };
    use crate::watch::EventSource;

    fn source() -> (NetlinkSource, UnixDatagram) {
        let (ours, theirs) = UnixDatagram::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        (NetlinkSource::with_descriptor("netlink-link", "network", ours.into()), theirs)
    }

    #[test]
    fn the_group_constants_match_the_kernel_header() {
        assert_eq!(RTMGRP_LINK, 1);
        assert_eq!(RTMGRP_IPV4_ROUTE, 0x40);
        assert_eq!(RTMGRP_IPV6_ROUTE, 0x400);
    }

    #[test]
    fn two_sources_wake_the_network_collector() {
        let sources = netlink_sources();
        let names: Vec<(&str, &str)> =
            sources.iter().map(|source| (source.name(), source.collector())).collect();
        assert_eq!(names, [("netlink-link", "network"), ("netlink-route", "network")]);
    }

    #[test]
    fn a_source_that_is_not_armed_refuses_to_wait() {
        let mut source = NetlinkSource::new("netlink-link", "network", RTMGRP_LINK);
        assert_eq!(
            source.wait(Duration::from_millis(1)).unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn silence_times_out_and_a_message_wakes_the_source_once() {
        let (mut source, peer) = source();
        let started = Instant::now();
        assert!(!source.wait(Duration::from_millis(40)).unwrap());
        assert!(started.elapsed() >= Duration::from_millis(30));
        peer.send(&[1_u8; 32]).unwrap();
        peer.send(&[2_u8; 32]).unwrap();
        assert!(source.wait(Duration::from_secs(5)).unwrap());
        assert!(!source.wait(Duration::from_millis(20)).unwrap());
    }

    #[test]
    fn a_burst_larger_than_one_read_is_drained_without_looping_forever() {
        let (mut source, peer) = source();
        for _ in 0..100 {
            peer.send(&[3_u8; 64]).unwrap();
        }
        assert!(source.wait(Duration::from_secs(5)).unwrap());
        assert!(source.wait(Duration::from_secs(5)).unwrap());
        assert!(!source.wait(Duration::from_millis(20)).unwrap());
    }

    fn ip(arguments: &[&str]) -> bool {
        std::process::Command::new("ip")
            .args(arguments)
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    #[ignore = "needs a private namespace: unshare -Urn <test binary> --ignored --exact <name>"]
    fn the_live_kernel_wakes_the_sources_when_a_link_and_a_route_appear() {
        let mut link = NetlinkSource::new("netlink-link", "network", RTMGRP_LINK);
        let mut route =
            NetlinkSource::new("netlink-route", "network", RTMGRP_IPV4_ROUTE | RTMGRP_IPV6_ROUTE);
        link.arm().unwrap();
        route.arm().unwrap();
        assert!(!link.wait(Duration::from_millis(20)).unwrap());
        assert!(!route.wait(Duration::from_millis(20)).unwrap());
        assert!(ip(&["link", "add", "sysora0", "type", "dummy"]));
        assert!(link.wait(Duration::from_secs(2)).unwrap());
        assert!(ip(&["addr", "add", "10.99.0.1/24", "dev", "sysora0"]));
        assert!(ip(&["link", "set", "sysora0", "up"]));
        assert!(route.wait(Duration::from_secs(2)).unwrap());
    }

    #[test]
    #[ignore = "opens a NETLINK_ROUTE socket on the running kernel"]
    fn the_live_kernel_accepts_the_groups_without_privileges() {
        for mut source in netlink_sources() {
            source.arm().unwrap();
            assert!(!source.wait(Duration::from_millis(20)).unwrap());
        }
    }
}
