use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;

use sysora_telemetry::Timestamp;

use crate::derive::{derive, parent_path};
use crate::graph::{Ensured, LinkOutcome};
use crate::scan::{
    CgroupScan, Completeness, DescriptorScan, FileScan, Listing, MountScan, ProcessRecord,
    ProcessScan, SocketRecord, SocketScan, SocketState, peer_key,
};
use crate::{
    Attribute, ContainerId, EntityId, EntityKey, EntityKind, Graph, ListenerKey, PeerAddresses,
    Protocol, Relation, Scan, SocketKey, Source, UnitName,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub entities_added: u32,
    pub entities_ended: u32,
    pub entities_folded: u32,
    pub edges_opened: u32,
    pub edges_refreshed: u32,
    pub edges_closed: u32,
    pub unresolved_parents: u32,
    pub unresolved_groups: u32,
    pub ambiguous_connections: u32,
    pub unknown_processes: u32,
    pub refused: u32,
}

impl Graph {
    pub fn apply_all(&mut self, scans: &[Scan]) -> Vec<ApplyReport> {
        let mut ordered: Vec<&Scan> = scans.iter().collect();
        ordered.sort_by_key(|scan| scan.order());
        ordered.into_iter().map(|scan| self.apply(scan)).collect()
    }

    pub fn apply(&mut self, scan: &Scan) -> ApplyReport {
        let mut report = ApplyReport::default();
        match scan {
            Scan::Processes(scan) => self.apply_processes(scan, &mut report),
            Scan::Cgroups(scan) => self.apply_cgroups(scan, &mut report),
            Scan::Sockets(scan) => self.apply_sockets(scan, &mut report),
            Scan::Descriptors(scan) => self.apply_descriptors(scan, &mut report),
            Scan::Mounts(scan) => self.apply_mounts(scan, &mut report),
            Scan::Files(scan) => self.apply_files(scan, &mut report),
        }
        self.maintain(scan.at());
        report
    }

    fn ensure_counted(
        &mut self,
        key: &EntityKey,
        at: Timestamp,
        report: &mut ApplyReport,
    ) -> Option<EntityId> {
        match self.ensure(key, at) {
            Ensured::Created(id) => {
                report.entities_added += 1;
                Some(id)
            }
            Ensured::Existing(id) => Some(id),
            Ensured::Refused => {
                report.refused += 1;
                None
            }
        }
    }

    fn link_counted(
        &mut self,
        from: EntityId,
        relation: Relation,
        to: EntityId,
        source: Source,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        match self.link(from, relation, to, source, at) {
            LinkOutcome::Opened | LinkOutcome::Reopened => report.edges_opened += 1,
            LinkOutcome::Refreshed => report.edges_refreshed += 1,
            LinkOutcome::Refused => {}
        }
    }

    fn close_except(
        &mut self,
        id: EntityId,
        relation: Relation,
        outgoing: bool,
        keep: &HashSet<EntityId>,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        report.edges_closed += self.close_edges_except(id, relation, outgoing, keep, at);
    }

    fn end_counted(&mut self, id: EntityId, at: Timestamp, report: &mut ApplyReport) {
        if self.end_entity(id, at) {
            report.entities_ended += 1;
        }
    }

    fn apply_processes(&mut self, scan: &ProcessScan, report: &mut ApplyReport) {
        let at = scan.at;
        self.note_coverage(Source::Processes, at, scan.completeness);
        let mut resolved: Vec<Option<EntityId>> = Vec::with_capacity(scan.records.len());
        for record in &scan.records {
            if let Some(old) = self.live_pids.get(&record.key.pid).copied() {
                let same = self
                    .entities
                    .get(&old)
                    .is_some_and(|entity| entity.key == EntityKey::Process(record.key));
                if !same {
                    self.end_process(old, at, report);
                }
            }
            let id = self.ensure_counted(&EntityKey::Process(record.key), at, report);
            if let Some(id) = id {
                self.set_attribute(id, Attribute::Name, &record.name);
                self.set_attribute(id, Attribute::State, record.state.encode_utf8(&mut [0; 4]));
            }
            resolved.push(id);
        }
        for (record, id) in scan.records.iter().zip(resolved) {
            if let Some(id) = id {
                self.link_parent(id, record, at, report);
                self.link_cgroup(id, record, at, report);
            }
        }
        if let Listing::Complete(pids) = &scan.listing {
            let mut listed = pids.clone();
            listed.sort_unstable();
            let gone: Vec<EntityId> = self
                .live_pids
                .iter()
                .filter(|(pid, _)| listed.binary_search(pid).is_err())
                .map(|(_, id)| *id)
                .filter(|id| self.entities.get(id).is_some_and(|entity| entity.last_seen < at))
                .collect();
            for id in gone {
                self.end_process(id, at, report);
            }
        }
    }

    fn end_process(&mut self, id: EntityId, at: Timestamp, report: &mut ApplyReport) {
        let short = self.entities.get(&id).is_some_and(|entity| {
            !entity.pinned && at.duration_since(entity.first_seen) < self.settings.short_lived
        });
        let parent = self.open_edges_of(id, Relation::ParentOf, false).first().copied();
        self.end_counted(id, at, report);
        let Some(parent) = parent.filter(|_| short) else { return };
        if let Some(entity) = self.entities.get_mut(&parent) {
            entity.folded_children = entity.folded_children.saturating_add(1);
        }
        self.record(at, id, Some(parent), crate::timeline::EventKind::Folded);
        self.remove_entities(&[id], at, false);
        self.counters.folded += 1;
        report.entities_folded += 1;
    }

    fn link_parent(
        &mut self,
        child: EntityId,
        record: &ProcessRecord,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        let Some(ppid) = record.parent.filter(|pid| *pid != 0) else {
            self.close_except(child, Relation::ParentOf, false, &HashSet::new(), at, report);
            return;
        };
        let parent = self.live_pids.get(&ppid).copied().filter(|id| {
            self.entities.get(id).is_some_and(|entity| {
                matches!(&entity.key, EntityKey::Process(key) if key.started <= record.key.started)
            })
        });
        if let Some(parent) = parent {
            self.link_counted(parent, Relation::ParentOf, child, Source::Processes, at, report);
            let keep = HashSet::from([parent]);
            self.close_except(child, Relation::ParentOf, false, &keep, at, report);
            return;
        }
        self.counters.unresolved_parents += 1;
        report.unresolved_parents += 1;
        let keep: HashSet<EntityId> = self
            .open_edges_of(child, Relation::ParentOf, false)
            .into_iter()
            .filter(|other| {
                self.entities.get(other).is_some_and(
                    |entity| matches!(&entity.key, EntityKey::Process(key) if key.pid == ppid),
                )
            })
            .collect();
        self.close_except(child, Relation::ParentOf, false, &keep, at, report);
    }

    fn link_cgroup(
        &mut self,
        process: EntityId,
        record: &ProcessRecord,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        let Some(path) = &record.cgroup else { return };
        if let Some(group) = self.cgroup_paths.get(path.as_str()).copied() {
            self.link_counted(process, Relation::MemberOf, group, Source::Processes, at, report);
            let keep = HashSet::from([group]);
            self.close_except(process, Relation::MemberOf, true, &keep, at, report);
        } else {
            self.counters.unresolved_groups += 1;
            report.unresolved_groups += 1;
            self.close_except(process, Relation::MemberOf, true, &HashSet::new(), at, report);
        }
    }

    fn apply_cgroups(&mut self, scan: &CgroupScan, report: &mut ApplyReport) {
        let at = scan.at;
        self.note_coverage(Source::Cgroups, at, scan.completeness);
        if scan.completeness.is_unavailable() {
            return;
        }
        let mut resolved: Vec<(EntityId, &str)> = Vec::with_capacity(scan.records.len());
        for record in &scan.records {
            let Some(id) = self.ensure_counted(&EntityKey::Cgroup { id: record.id }, at, report)
            else {
                continue;
            };
            self.index_cgroup_path(id, &record.path, at);
            resolved.push((id, &record.path));
        }
        for (id, path) in &resolved {
            if let Some(parent) =
                parent_path(path).and_then(|parent| self.cgroup_paths.get(parent).copied())
            {
                self.link_counted(*id, Relation::SubgroupOf, parent, Source::Cgroups, at, report);
            }
            let derived = derive(path);
            if let Some(unit) = derived.unit {
                self.link_derived_unit(*id, &unit, at, report);
            }
            if let Some(container) = derived.container {
                self.link_derived_container(*id, &container, at, report);
            }
        }
        if scan.completeness.is_complete() {
            let gone: Vec<EntityId> = self
                .entities
                .values()
                .filter(|entity| entity.is_live() && entity.last_seen < at)
                .filter(|entity| matches!(entity.key, EntityKey::Cgroup { .. }))
                .map(|entity| entity.id)
                .collect();
            for id in gone {
                self.end_counted(id, at, report);
            }
            self.end_orphans(&[EntityKind::Unit, EntityKind::Container], at, report);
        }
    }

    fn link_derived_unit(
        &mut self,
        group: EntityId,
        unit: &UnitName,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        if let Some(id) = self.ensure_counted(&EntityKey::Unit(unit.clone()), at, report) {
            self.set_attribute(id, Attribute::Name, unit.as_str());
            self.link_counted(group, Relation::InUnit, id, Source::Cgroups, at, report);
        }
    }

    fn link_derived_container(
        &mut self,
        group: EntityId,
        container: &ContainerId,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        if let Some(id) = self.ensure_counted(&EntityKey::Container(container.clone()), at, report)
        {
            self.set_attribute(id, Attribute::Name, container.short());
            self.link_counted(group, Relation::InContainer, id, Source::Cgroups, at, report);
        }
    }

    fn end_orphans(&mut self, kinds: &[EntityKind], at: Timestamp, report: &mut ApplyReport) {
        let orphans: Vec<EntityId> = self
            .entities
            .values()
            .filter(|entity| entity.is_live() && kinds.contains(&entity.kind()))
            .filter(|entity| {
                !self.links.get(&entity.id).into_iter().flatten().any(|link| {
                    !link.outgoing()
                        && self
                            .edges
                            .get(&link.key_from(entity.id))
                            .is_some_and(|data| data.state == crate::EdgeState::Open)
                })
            })
            .map(|entity| entity.id)
            .collect();
        for id in orphans {
            self.end_counted(id, at, report);
        }
    }

    fn apply_sockets(&mut self, scan: &SocketScan, report: &mut ApplyReport) {
        let at = scan.at;
        let complete = scan.tables.iter().filter(|table| table.completeness.is_complete()).count();
        let total = scan.tables.len();
        let completeness = if total == 0 {
            Completeness::Unavailable { reason: crate::Unavailable::Absent }
        } else {
            Completeness::partial(
                u32::try_from(complete).unwrap_or(u32::MAX),
                u32::try_from(total).unwrap_or(u32::MAX),
            )
        };
        self.note_coverage(Source::Sockets, at, completeness);
        let mut sockets: HashMap<(u64, u64), EntityId> = HashMap::new();
        for table in &scan.tables {
            if table.completeness.is_unavailable() {
                continue;
            }
            for record in &table.sockets {
                let key = EntityKey::Socket(record.key);
                if let Some(id) = self.ensure_counted(&key, at, report) {
                    self.set_attribute(id, Attribute::State, state_text(record.state));
                    self.set_attribute(id, Attribute::Address, &record.local.to_string());
                    sockets.insert((record.key.netns, record.key.inode), id);
                }
            }
        }
        let records: Vec<&SocketRecord> = scan
            .tables
            .iter()
            .filter(|table| !table.completeness.is_unavailable())
            .flat_map(|table| table.sockets.iter())
            .collect();
        let mut by_tuple: HashMap<(Protocol, SocketAddr, SocketAddr), Vec<SocketKey>> =
            HashMap::new();
        for record in records.iter().filter(|record| record.state == SocketState::Established) {
            by_tuple
                .entry((record.protocol, record.local, record.remote))
                .or_default()
                .push(record.key);
        }
        let partners: HashMap<SocketKey, Partner> = records
            .iter()
            .filter(|record| record.state == SocketState::Established)
            .map(|record| (record.key, partner_of(record, &by_tuple)))
            .collect();
        for record in &records {
            let Some(id) = sockets.get(&(record.key.netns, record.key.inode)).copied() else {
                continue;
            };
            match record.state {
                SocketState::Listen => self.link_listener(id, record, at, report),
                SocketState::Established => {
                    self.link_connection(id, record, &partners, &sockets, at, report);
                }
                SocketState::Other => self.close_socket_edges(id, None, None, at, report),
            }
        }
        for table in &scan.tables {
            if !table.completeness.is_complete() {
                continue;
            }
            let gone: Vec<EntityId> = self
                .entities
                .values()
                .filter(|entity| entity.is_live() && entity.last_seen < at)
                .filter(|entity| matches!(&entity.key, EntityKey::Socket(key) if key.netns == table.netns))
                .map(|entity| entity.id)
                .collect();
            for id in gone {
                self.end_counted(id, at, report);
            }
        }
        if scan.tables.iter().any(|table| table.completeness.is_complete()) {
            self.end_orphans(&[EntityKind::Listener, EntityKind::Peer], at, report);
        }
    }

    fn link_listener(
        &mut self,
        socket: EntityId,
        record: &SocketRecord,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        let key = EntityKey::Listener(ListenerKey {
            netns: record.key.netns,
            protocol: record.protocol,
            address: record.local.ip(),
            port: record.local.port(),
        });
        let Some(listener) = self.ensure_counted(&key, at, report) else { return };
        self.set_attribute(listener, Attribute::Address, &record.local.to_string());
        self.link_counted(socket, Relation::ListensOn, listener, Source::Sockets, at, report);
        self.close_socket_edges(socket, Some(listener), None, at, report);
    }

    fn link_connection(
        &mut self,
        socket: EntityId,
        record: &SocketRecord,
        partners: &HashMap<SocketKey, Partner>,
        sockets: &HashMap<(u64, u64), EntityId>,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        match partners.get(&record.key).copied().unwrap_or(Partner::None) {
            Partner::Unique(partner_key)
                if partners.get(&partner_key) == Some(&Partner::Unique(record.key)) =>
            {
                let Some(other) = sockets.get(&(partner_key.netns, partner_key.inode)).copied()
                else {
                    return;
                };
                let (from, to) =
                    if record.key <= partner_key { (socket, other) } else { (other, socket) };
                self.link_counted(from, Relation::ConnectedTo, to, Source::Sockets, at, report);
                self.close_socket_edges(socket, None, Some(other), at, report);
            }
            Partner::Unique(_) | Partner::Ambiguous => {
                self.counters.ambiguous_connections += 1;
                report.ambiguous_connections += 1;
                self.close_socket_edges(socket, None, None, at, report);
            }
            Partner::None => {
                let peer =
                    peer_key(self.salt, record.remote.ip(), record.remote.port(), record.protocol);
                let Some(peer_id) = self.ensure_counted(&EntityKey::Peer(peer), at, report) else {
                    return;
                };
                if self.settings.peer_addresses == PeerAddresses::Clear {
                    self.set_attribute(peer_id, Attribute::Address, &record.remote.to_string());
                }
                self.link_counted(
                    socket,
                    Relation::ConnectedToPeer,
                    peer_id,
                    Source::Sockets,
                    at,
                    report,
                );
                self.close_socket_edges(socket, None, Some(peer_id), at, report);
            }
        }
    }

    fn close_socket_edges(
        &mut self,
        socket: EntityId,
        listener: Option<EntityId>,
        partner: Option<EntityId>,
        at: Timestamp,
        report: &mut ApplyReport,
    ) {
        let listener_keep: HashSet<EntityId> = listener.into_iter().collect();
        let partner_keep: HashSet<EntityId> = partner.into_iter().collect();
        self.close_except(socket, Relation::ListensOn, true, &listener_keep, at, report);
        let is_peer = partner
            .and_then(|id| self.entities.get(&id))
            .is_some_and(|entity| entity.kind() == EntityKind::Peer);
        let (peer_keep, local_keep) =
            if is_peer { (partner_keep, HashSet::new()) } else { (HashSet::new(), partner_keep) };
        self.close_except(socket, Relation::ConnectedToPeer, true, &peer_keep, at, report);
        self.close_except(socket, Relation::ConnectedTo, true, &local_keep, at, report);
        self.close_except(socket, Relation::ConnectedTo, false, &local_keep, at, report);
    }

    fn apply_descriptors(&mut self, scan: &DescriptorScan, report: &mut ApplyReport) {
        let at = scan.at;
        self.note_coverage(Source::Descriptors, at, scan.completeness);
        for entry in &scan.reports {
            let Some(process) = self
                .find(&EntityKey::Process(entry.process))
                .filter(|entity| entity.is_live())
                .map(|entity| entity.id)
            else {
                report.unknown_processes += 1;
                continue;
            };
            self.touch(process, at);
            let mut owned = HashSet::new();
            for socket in &entry.sockets {
                if let Some(id) = self.ensure_counted(&EntityKey::Socket(*socket), at, report) {
                    self.link_counted(process, Relation::Owns, id, Source::Descriptors, at, report);
                    owned.insert(id);
                }
            }
            let mut held = HashSet::new();
            let targets = entry
                .mounts
                .iter()
                .map(|key| EntityKey::Mount(*key))
                .chain(entry.files.iter().map(|key| EntityKey::File(*key)));
            for key in targets {
                let Some(target) =
                    self.find(&key).filter(|entity| entity.is_live()).map(|entity| entity.id)
                else {
                    continue;
                };
                self.link_counted(
                    process,
                    Relation::Holds,
                    target,
                    Source::Descriptors,
                    at,
                    report,
                );
                held.insert(target);
            }
            if entry.complete {
                self.close_except(process, Relation::Owns, true, &owned, at, report);
                self.close_except(process, Relation::Holds, true, &held, at, report);
            }
        }
    }

    fn apply_mounts(&mut self, scan: &MountScan, report: &mut ApplyReport) {
        let at = scan.at;
        self.note_coverage(Source::Mounts, at, scan.completeness);
        if scan.completeness.is_unavailable() {
            return;
        }
        for record in &scan.mounts {
            let Some(mount) = self.ensure_counted(&EntityKey::Mount(record.key), at, report) else {
                continue;
            };
            self.set_attribute(mount, Attribute::Path, &record.mount_point);
            self.set_attribute(mount, Attribute::FileSystem, &record.file_system);
            self.set_attribute(mount, Attribute::Source, &record.source);
            if let Some(device) = self.ensure_counted(&EntityKey::Device(record.device), at, report)
            {
                self.set_attribute(device, Attribute::Name, &record.device.to_string());
                self.link_counted(mount, Relation::MountedOn, device, Source::Mounts, at, report);
            }
        }
        if scan.completeness.is_complete() {
            let gone: Vec<EntityId> = self
                .entities
                .values()
                .filter(|entity| entity.is_live() && entity.last_seen < at)
                .filter(|entity| matches!(&entity.key, EntityKey::Mount(key) if key.namespace == scan.namespace))
                .map(|entity| entity.id)
                .collect();
            for id in gone {
                self.end_counted(id, at, report);
            }
            self.end_orphans(&[EntityKind::Device], at, report);
        }
    }

    fn apply_files(&mut self, scan: &FileScan, report: &mut ApplyReport) {
        let at = scan.at;
        self.note_coverage(Source::Files, at, scan.completeness);
        if scan.completeness.is_unavailable() {
            return;
        }
        for record in &scan.files {
            if let Some(id) = self.ensure_counted(&EntityKey::File(record.key), at, report) {
                self.set_attribute(id, Attribute::Path, &record.path);
                self.set_pinned(id, true);
            }
        }
        if scan.completeness.is_complete() {
            let gone: Vec<EntityId> = self
                .entities
                .values()
                .filter(|entity| entity.is_live() && entity.last_seen < at)
                .filter(|entity| matches!(entity.key, EntityKey::File(_)))
                .map(|entity| entity.id)
                .collect();
            for id in gone {
                self.set_pinned(id, false);
                self.end_counted(id, at, report);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Partner {
    None,
    Unique(SocketKey),
    Ambiguous,
}

fn partner_of(
    record: &SocketRecord,
    by_tuple: &HashMap<(Protocol, SocketAddr, SocketAddr), Vec<SocketKey>>,
) -> Partner {
    let candidates: Vec<SocketKey> = by_tuple
        .get(&(record.protocol, record.remote, record.local))
        .into_iter()
        .flatten()
        .copied()
        .filter(|key| *key != record.key)
        .collect();
    let same: Vec<SocketKey> =
        candidates.iter().copied().filter(|key| key.netns == record.key.netns).collect();
    match same.as_slice() {
        [only] => Partner::Unique(*only),
        [_, ..] => Partner::Ambiguous,
        [] if is_private_scope(record.remote) => Partner::None,
        [] => match candidates.as_slice() {
            [] => Partner::None,
            [only] => Partner::Unique(*only),
            _ => Partner::Ambiguous,
        },
    }
}

fn state_text(state: SocketState) -> &'static str {
    match state {
        SocketState::Listen => "listen",
        SocketState::Established => "established",
        SocketState::Other => "other",
    }
}

fn is_private_scope(address: SocketAddr) -> bool {
    let ip = address.ip();
    ip.is_loopback() || ip.is_unspecified()
}
