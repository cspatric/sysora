use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use sysora_fixtures::{
    FakeHost, FdTarget, MountSpec, ProcessSpec, SocketSpec, TCP_ESTABLISHED, TCP_LISTEN, Transport,
    mountinfo_text, write_socket_tables,
};
use sysora_graph::{
    Completeness, DescriptorScan, FileScan, MountScan, Scan, SocketScan, SocketState, Unavailable,
};
use sysora_telemetry::Timestamp;

use super::scanner::Scanner;
use super::settings::ProcessSettings;
use crate::CollectContext;

const NET_A: u64 = 4_026_531_840;
const NET_B: u64 = 4_026_532_900;
const MNT: u64 = 4_026_531_841;

fn settings(change: impl FnOnce(&mut ProcessSettings)) -> ProcessSettings {
    let mut settings = ProcessSettings {
        scan: true,
        every: 1,
        time_budget: Duration::from_secs(5),
        ..ProcessSettings::default()
    };
    change(&mut settings);
    settings
}

fn scans(scanner: &mut Scanner, host: &FakeHost, seconds: u64) -> Vec<Scan> {
    let paths = host.paths();
    let context = CollectContext::new(&paths, Timestamp::from_unix_millis(seconds * 1_000))
        .elapsed(Duration::from_secs(seconds));
    scanner.run(&context);
    context.take_scans()
}

fn sockets_of(scans: &[Scan]) -> Vec<&SocketScan> {
    scans
        .iter()
        .filter_map(|scan| match scan {
            Scan::Sockets(scan) => Some(scan),
            _ => None,
        })
        .collect()
}

fn descriptors_of(scans: &[Scan]) -> &DescriptorScan {
    scans
        .iter()
        .find_map(|scan| match scan {
            Scan::Descriptors(scan) => Some(scan),
            _ => None,
        })
        .unwrap()
}

fn mounts_of(scans: &[Scan]) -> Vec<&MountScan> {
    scans
        .iter()
        .filter_map(|scan| match scan {
            Scan::Mounts(scan) => Some(scan),
            _ => None,
        })
        .collect()
}

fn files_of(scans: &[Scan]) -> Option<&FileScan> {
    scans.iter().find_map(|scan| match scan {
        Scan::Files(scan) => Some(scan),
        _ => None,
    })
}

fn ip(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(192, 0, 2, last))
}

fn listener(port: u16, inode: u64) -> SocketSpec {
    SocketSpec {
        transport: Transport::Tcp,
        local: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        local_port: port,
        remote: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        remote_port: 0,
        state: TCP_LISTEN,
        inode,
        uid: 0,
    }
}

fn connection(local: (u8, u16), remote: (u8, u16), inode: u64) -> SocketSpec {
    SocketSpec {
        transport: Transport::Tcp,
        local: ip(local.0),
        local_port: local.1,
        remote: ip(remote.0),
        remote_port: remote.1,
        state: TCP_ESTABLISHED,
        inode,
        uid: 0,
    }
}

fn mounts() -> Vec<MountSpec> {
    vec![
        MountSpec::new(1, 8, 1, "/", "ext4", "/dev/sda1"),
        MountSpec::new(2, 8, 17, "/var/lib/data", "xfs", "/dev/sdb1"),
    ]
}

fn process(host: &mut FakeHost, pid: u32, net: u64, fds: Vec<FdTarget>) {
    let mut spec = ProcessSpec::new(pid, 1, "svc");
    spec.net_namespace = Some(net);
    spec.fds = fds;
    spec.mountinfo = Some(mountinfo_text(&mounts()));
    spec.write(host).unwrap();
}

#[test]
fn socket_tables_are_read_once_per_namespace_through_one_representative() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    process(&mut host, 11, NET_A, vec![]);
    process(&mut host, 20, NET_B, vec![]);
    write_socket_tables(&mut host, "proc/10/net", &[listener(8080, 501)]).unwrap();
    write_socket_tables(&mut host, "proc/20/net", &[listener(9090, 601)]).unwrap();
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 0));
    let observed = scans(&mut scanner, &host, 0);
    let tables: Vec<_> = sockets_of(&observed).into_iter().flat_map(|scan| &scan.tables).collect();
    assert_eq!(tables.len(), 2);
    let first = tables.iter().find(|table| table.netns == NET_A).unwrap();
    assert_eq!(first.sockets.len(), 1);
    assert_eq!(first.sockets[0].key.inode, 501);
    assert_eq!(first.sockets[0].state, SocketState::Listen);
    assert_eq!(first.completeness, Completeness::Complete);
    let second = tables.iter().find(|table| table.netns == NET_B).unwrap();
    assert_eq!(second.sockets[0].key.inode, 601);
}

#[test]
fn only_a_bounded_number_of_namespaces_are_read_per_pass_and_all_in_rotation() {
    let mut host = FakeHost::new().unwrap();
    for index in 0..10_u32 {
        process(&mut host, 100 + index, NET_A + u64::from(index), vec![]);
        write_socket_tables(&mut host, &format!("proc/{}/net", 100 + index), &[]).unwrap();
    }
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 0));
    let mut seen = std::collections::BTreeSet::new();
    for pass in 0..4_u64 {
        let observed = scans(&mut scanner, &host, pass * 10);
        let namespaces: Vec<u64> = sockets_of(&observed)
            .into_iter()
            .flat_map(|scan| scan.tables.iter().map(|table| table.netns))
            .collect();
        assert!(namespaces.len() <= 4, "{namespaces:?}");
        seen.extend(namespaces);
    }
    assert_eq!(seen.len(), 10);
}

#[test]
fn a_missing_ipv6_table_does_not_make_a_table_incomplete_but_a_denied_one_does() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    write_socket_tables(&mut host, "proc/10/net", &[listener(8080, 501)]).unwrap();
    host.remove("proc/10/net/tcp6").unwrap();
    host.remove("proc/10/net/udp6").unwrap();
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 0));
    let observed = scans(&mut scanner, &host, 0);
    let table = &sockets_of(&observed)[0].tables[0];
    assert_eq!(table.completeness, Completeness::Complete);
    if host.denial_is_effective() {
        host.deny("proc/10/net/udp").unwrap();
        let observed = scans(&mut scanner, &host, 10);
        let table = &sockets_of(&observed)[0].tables[0];
        assert!(matches!(table.completeness, Completeness::Partial { .. }));
        assert_eq!(table.sockets.len(), 1);
    }
}

#[test]
fn a_table_cut_by_the_socket_cap_is_marked_capped() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    let many: Vec<SocketSpec> =
        (1..=60).map(|n| listener(1_000 + n, 1_000 + u64::from(n))).collect();
    write_socket_tables(&mut host, "proc/10/net", &many).unwrap();
    let mut scanner = Scanner::new(settings(|s| {
        s.descriptors = 0;
        s.max_sockets = 16;
    }));
    let observed = scans(&mut scanner, &host, 0);
    let table = &sockets_of(&observed)[0].tables[0];
    assert_eq!(table.sockets.len(), 16);
    assert!(matches!(table.completeness, Completeness::Capped { examined: 16 }));
}

#[test]
fn a_namespace_whose_tables_cannot_be_read_is_unavailable_not_empty() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 0));
    let observed = scans(&mut scanner, &host, 0);
    let table = &sockets_of(&observed)[0].tables[0];
    assert_eq!(table.completeness, Completeness::Unavailable { reason: Unavailable::Absent });
    assert_eq!(table.sockets.len(), 0);
}

#[test]
fn mount_tables_are_read_once_per_namespace_and_not_again_until_they_are_due() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    process(&mut host, 11, NET_A, vec![]);
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 0));
    let first = scans(&mut scanner, &host, 0);
    let mounted = mounts_of(&first);
    assert_eq!(mounted.len(), 1);
    assert_eq!(mounted[0].namespace, MNT);
    assert_eq!(mounted[0].mounts.len(), 2);
    assert_eq!(mounted[0].completeness, Completeness::Complete);
    let second = scans(&mut scanner, &host, 10);
    assert_eq!(mounts_of(&second).len(), 0);
}

#[test]
fn descriptor_tables_link_each_process_to_its_sockets_mounts_and_configured_files() {
    let mut host = FakeHost::new().unwrap();
    host.write("var/log/app.log", "line\n").unwrap();
    let fds = vec![
        FdTarget::Socket(501),
        FdTarget::Socket(502),
        FdTarget::Socket(501),
        FdTarget::File("/var/lib/data/db.sqlite".into()),
        FdTarget::File("/var/log/app.log".into()),
        FdTarget::Pipe(7),
        FdTarget::Anonymous("eventfd".into()),
    ];
    process(&mut host, 10, NET_A, fds);
    write_socket_tables(&mut host, "proc/10/net", &[listener(8080, 501)]).unwrap();
    let mut scanner = Scanner::new(settings(|s| s.files = vec!["/var/log/app.log".into()]));
    let observed = scans(&mut scanner, &host, 0);
    let report = &descriptors_of(&observed).reports[0];
    assert_eq!(report.process.pid, 10);
    assert_eq!(report.sockets.len(), 2);
    assert!(report.sockets.iter().all(|socket| socket.netns == NET_A));
    let held: Vec<u32> = report.mounts.iter().map(|mount| mount.id).collect();
    assert_eq!(held, [1, 2]);
    assert_eq!(report.files.len(), 1);
    assert!(report.complete);
    let files = files_of(&observed).unwrap();
    assert_eq!(files.files.len(), 1);
    assert_eq!(files.files[0].path, "/var/log/app.log");
    assert_eq!(files.completeness, Completeness::Complete);
}

#[test]
fn a_missing_configured_file_is_left_out_without_making_the_scan_partial() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![]);
    let mut scanner = Scanner::new(settings(|s| s.files = vec!["/var/log/none.log".into()]));
    let observed = scans(&mut scanner, &host, 0);
    let files = files_of(&observed).unwrap();
    assert_eq!(files.files.len(), 0);
    assert_eq!(files.completeness, Completeness::Complete);
}

#[test]
fn a_denied_descriptor_directory_is_skipped_and_counted_not_reported_empty() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![FdTarget::Socket(501)]);
    process(&mut host, 11, NET_A, vec![FdTarget::Socket(502)]);
    if !host.denial_is_effective() {
        return;
    }
    host.deny("proc/10/fd").unwrap();
    let mut scanner = Scanner::new(settings(|_| {}));
    let observed = scans(&mut scanner, &host, 0);
    let reports = &descriptors_of(&observed).reports;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].process.pid, 11);
    assert_eq!(scanner.last().descriptors.denied, 1);
    assert!(matches!(
        descriptors_of(&observed).completeness,
        Completeness::Partial { examined: 1, .. }
    ));
}

#[test]
fn a_socket_in_an_unknown_namespace_cannot_be_attributed_and_the_report_says_so() {
    let mut host = FakeHost::new().unwrap();
    let mut spec = ProcessSpec::new(10, 1, "svc");
    spec.net_namespace = None;
    spec.fds = vec![FdTarget::Socket(501)];
    spec.write(&mut host).unwrap();
    let mut scanner = Scanner::new(settings(|s| s.mounts = false));
    let observed = scans(&mut scanner, &host, 0);
    let report = &descriptors_of(&observed).reports[0];
    assert_eq!(report.sockets.len(), 0);
    assert!(!report.complete);
}

#[test]
fn a_file_on_an_unknown_mount_namespace_makes_the_report_incomplete() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![FdTarget::File("/var/lib/data/x".into())]);
    let mut scanner = Scanner::new(settings(|s| s.mounts = false));
    let observed = scans(&mut scanner, &host, 0);
    let report = &descriptors_of(&observed).reports[0];
    assert_eq!(report.mounts.len(), 0);
    assert!(!report.complete);
}

#[test]
fn a_large_descriptor_table_is_cut_at_the_entry_cap_and_marked_incomplete() {
    let mut host = FakeHost::new().unwrap();
    let fds: Vec<FdTarget> = (1..=200).map(FdTarget::Socket).collect();
    process(&mut host, 10, NET_A, fds);
    let mut scanner = Scanner::new(settings(|s| s.max_descriptors = 25));
    let observed = scans(&mut scanner, &host, 0);
    let report = &descriptors_of(&observed).reports[0];
    assert_eq!(report.sockets.len(), 25);
    assert!(!report.complete);
}

#[test]
fn descriptor_walks_rotate_so_that_every_process_is_visited() {
    let mut host = FakeHost::new().unwrap();
    for pid in 10..20 {
        process(&mut host, pid, NET_A, vec![FdTarget::Socket(u64::from(pid))]);
    }
    let mut scanner = Scanner::new(settings(|s| s.descriptors = 3));
    let mut visited = std::collections::BTreeSet::new();
    for pass in 0..4_u64 {
        let observed = scans(&mut scanner, &host, pass * 10);
        let reports = &descriptors_of(&observed).reports;
        assert!(reports.len() <= 3);
        visited.extend(reports.iter().map(|report| report.process.pid));
    }
    assert_eq!(visited.len(), 10);
}

#[test]
fn a_reused_pid_is_reported_under_its_new_identity() {
    let mut host = FakeHost::new().unwrap();
    let mut old = ProcessSpec::new(10, 1, "old");
    old.start_ticks = 100;
    old.fds = vec![FdTarget::Socket(1)];
    old.write(&mut host).unwrap();
    let mut scanner = Scanner::new(settings(|s| s.mounts = false));
    let first = scans(&mut scanner, &host, 0);
    assert_eq!(descriptors_of(&first).reports[0].process.started, 100);
    let mut fresh = ProcessSpec::new(10, 1, "new");
    fresh.start_ticks = 200;
    fresh.fds = vec![FdTarget::Socket(2)];
    fresh.write(&mut host).unwrap();
    let second = scans(&mut scanner, &host, 10);
    let report = &descriptors_of(&second).reports[0];
    assert_eq!(report.process.started, 200);
    assert_eq!(report.sockets[0].inode, 2);
}

#[test]
fn the_total_number_of_reads_stays_inside_the_budget_with_every_feature_on() {
    let mut host = FakeHost::new().unwrap();
    for pid in 10..210 {
        let fds: Vec<FdTarget> =
            (0..40).map(|n| FdTarget::Socket(u64::from(pid) * 100 + n)).collect();
        process(&mut host, pid, NET_A + u64::from(pid % 7), fds);
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.max_reads = 300;
        s.files = vec!["/var/log/app.log".into()];
    }));
    for pass in 0..5_u64 {
        scans(&mut scanner, &host, pass * 10);
        assert!(scanner.last().reads <= 300, "{}", scanner.last().reads);
    }
}

#[test]
fn a_connection_between_two_local_processes_is_visible_from_both_tables() {
    let mut host = FakeHost::new().unwrap();
    process(&mut host, 10, NET_A, vec![FdTarget::Socket(701)]);
    process(&mut host, 11, NET_A, vec![FdTarget::Socket(702)]);
    let both = [connection((1, 40_000), (2, 5_432), 701), connection((2, 5_432), (1, 40_000), 702)];
    write_socket_tables(&mut host, "proc/10/net", &both).unwrap();
    let mut scanner = Scanner::new(settings(|_| {}));
    let observed = scans(&mut scanner, &host, 0);
    let table = &sockets_of(&observed)[0].tables[0];
    assert_eq!(table.sockets.len(), 2);
    assert!(table.sockets.iter().all(|socket| socket.state == SocketState::Established));
}
