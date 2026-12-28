use std::path::PathBuf;

use super::{Context, Entity, Place, Step, plan};
use crate::LabError;
use crate::definition::FaultFile;

fn context() -> Context {
    Context {
        tag: "f1".to_owned(),
        work: PathBuf::from("/lab/work"),
        fault_seconds: 40,
        run_seconds: 150,
        cpus: 8,
        memory_total_mib: 16_000,
        memory_available_mib: 8_000,
        disk_free_mib: 50_000,
        io_controller: false,
    }
}

fn fault(mechanism: &str, inject: &str) -> FaultFile {
    let text = format!(
        "schema = 1\nid = \"x\"\ndescription = \"d\"\nmechanism = \"{mechanism}\"\n\
         domains = [\"cpu\"]\nworkloads = [\"cpu\"]\nminimum_fault_seconds = 20\n\
         [tolerance]\nbefore_seconds = 5\nafter_seconds = 30\n[inject]\n{inject}\n"
    );
    let file: FaultFile = toml::from_str(&text).unwrap();
    file.validate().unwrap();
    file
}

fn started(steps: &[Step]) -> Vec<&super::Process> {
    steps
        .iter()
        .filter_map(|step| match step {
            Step::Start(process) => Some(process),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cpu_burn_starts_one_unit_with_a_quota_and_stops_it() {
    let file = fault(
        "cpu_throttling",
        "kind = \"cpu-burn\"\nthreads_per_cpu = 2\nnice = 5\nquota_percent = 150",
    );
    let planned = plan(&file, &context()).unwrap();
    let processes = started(&planned.onset);
    assert_eq!(processes.len(), 1);
    let unit = processes[0].unit.as_ref().unwrap();
    assert!(unit.contains(&"CPUQuota=150%".to_owned()));
    assert!(unit.contains(&"Nice=5".to_owned()));
    assert!(processes[0].args.contains(&"16".to_owned()));
    assert_eq!(planned.end, vec![Step::Stop("f1-cpu".to_owned())]);
    assert_eq!(planned.entities, vec![Entity::Role("f1-cpu".to_owned())]);
}

#[test]
fn memory_growth_is_sized_from_free_memory_and_refused_when_there_is_no_room() {
    let file = fault(
        "memory_growth",
        "kind = \"memory-growth\"\npattern = \"linear\"\npercent_of_total = 20\nperiod_seconds = 30",
    );
    let planned = plan(&file, &context()).unwrap();
    let process = &started(&planned.onset)[0].clone();
    let unit = process.unit.as_ref().unwrap();
    assert!(unit.contains(&"MemoryMax=3264M".to_owned()));
    assert!(unit.contains(&"MemorySwapMax=0".to_owned()));
    let mut tight = context();
    tight.memory_available_mib = 2_100;
    assert!(matches!(plan(&file, &tight), Err(LabError::Unsupported { .. })));
}

#[test]
fn a_disk_fill_mounts_a_bounded_tmpfs_in_the_namespace_and_purges_it() {
    let file = fault("disk_fill", "kind = \"disk-fill\"\npattern = \"bursty\"\nsize_mib = 64");
    let planned = plan(&file, &context()).unwrap();
    let mount = planned
        .prepare
        .iter()
        .find_map(|step| match step {
            Step::Run { place: Place::Namespace, argv } if argv[0] == "mount" => Some(argv),
            _ => None,
        })
        .unwrap();
    assert!(mount.contains(&"size=64m".to_owned()));
    assert_eq!(started(&planned.onset)[0].place, Place::Namespace);
    assert!(matches!(planned.end.last(), Some(Step::Lab { .. })));
    assert!(!planned.needs_network_namespace);
}

#[test]
fn an_inode_fault_limits_the_inodes_of_the_mount() {
    let file =
        fault("inode_exhaustion", "kind = \"inode-exhaustion\"\nsize_mib = 64\ninodes = 2000");
    let planned = plan(&file, &context()).unwrap();
    let joined: Vec<String> = planned
        .prepare
        .iter()
        .filter_map(|step| match step {
            Step::Run { argv, .. } => Some(argv.join(" ")),
            _ => None,
        })
        .collect();
    assert!(joined.iter().any(|line| line.contains("size=64m,nr_inodes=2000")));
}

#[test]
fn a_read_only_remount_starts_a_writer_first_and_restores_the_mount() {
    let file = fault("read_only_remount", "kind = \"read-only-remount\"\nsize_mib = 16");
    let planned = plan(&file, &context()).unwrap();
    assert_eq!(started(&planned.prepare).len(), 1);
    let remount = |steps: &[Step]| match &steps[0] {
        Step::Run { argv, .. } => argv.join(" "),
        other => panic!("{other:?}"),
    };
    assert!(remount(&planned.onset).contains("remount,bind,ro"));
    assert!(remount(&planned.end).contains("remount,bind,rw"));
}

#[test]
fn a_network_fault_needs_its_own_network_namespace() {
    let file = fault("network_delay", "kind = \"network-delay\"\nmilliseconds = 100");
    let planned = plan(&file, &context()).unwrap();
    assert!(planned.needs_network_namespace);
    assert_eq!(planned.entities, vec![Entity::Interface("lo".to_owned())]);
    assert_eq!(started(&planned.prepare).len(), 2);
}

#[test]
fn a_dependency_failure_stops_the_server_and_starts_it_again() {
    let file = fault("dependency_failure", "kind = \"dependency-failure\"");
    let planned = plan(&file, &context()).unwrap();
    assert_eq!(planned.onset, vec![Step::Stop("f1-server".to_owned())]);
    assert_eq!(started(&planned.end).len(), 1);
    assert_eq!(started(&planned.prepare).len(), 2);
}

#[test]
fn faults_that_cannot_run_here_say_why() {
    let limit = fault("io_limit", "kind = \"io-limit\"\nread_mib = 64\nbytes_per_second = 1048576");
    let Err(LabError::Unsupported { reason, .. }) = plan(&limit, &context()) else {
        panic!("expected unsupported");
    };
    assert!(reason.contains("io controller"));
    let hung = fault("hung_mount", "kind = \"hung-mount\"");
    assert!(matches!(plan(&hung, &context()), Err(LabError::Unsupported { .. })));
}

#[test]
fn an_io_fault_needs_free_disk() {
    let file = fault(
        "io_saturation",
        "kind = \"io-saturation\"\nread_mib = 512\nreaders = 2\nwrite_cap_mib = 256",
    );
    assert!(plan(&file, &context()).is_ok());
    let mut full = context();
    full.disk_free_mib = 1000;
    assert!(matches!(plan(&file, &full), Err(LabError::Unsupported { .. })));
}

#[test]
fn every_planned_process_expires_on_its_own() {
    let file = fault("process_exhaustion", "kind = \"process-exhaustion\"\ntasks_max = 64");
    let planned = plan(&file, &context()).unwrap();
    let process = started(&planned.onset)[0];
    let position = process.args.iter().position(|a| a == "--seconds").unwrap();
    assert_eq!(process.args[position + 1], "180");
    assert!(process.unit.as_ref().unwrap().contains(&"TasksMax=64".to_owned()));
}
