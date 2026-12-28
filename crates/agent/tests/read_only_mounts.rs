#[cfg(test)]
mod support;

use std::ops::Range;

use support::{FakeHost, at};
use sysora_agent::{Agent, MemorySink, Record};
use sysora_observers::{Finding, Phase, Severity};

const WRITABLE: &str = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /data ext4 rw 0 0\n";
const DATA_READ_ONLY: &str = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /data ext4 ro 0 0\n";
const ALL_READ_ONLY: &str = "/dev/sda1 / ext4 ro 0 0\n/dev/sdb1 /data ext4 ro 0 0\n";

fn read_only_findings(records: &[Record]) -> Vec<&Finding> {
    records
        .iter()
        .filter_map(|record| match record {
            Record::Finding { finding, .. } if finding.rule == "storage.read_only" => Some(finding),
            Record::Finding { .. } | Record::Incident { .. } | Record::Shadow { .. } => None,
        })
        .collect()
}

fn host_with(mounts: &str) -> FakeHost {
    let host = FakeHost::new();
    host.set_memory_used(40);
    host.write("data/.keep", "");
    host.write("proc/self/mounts", mounts);
    host
}

fn run(agent: &mut Agent, rounds: Range<u64>) {
    for round in rounds {
        agent.tick(at(round));
    }
}

#[test]
fn filesystems_that_are_read_only_from_the_first_round_raise_nothing() {
    let host = host_with(ALL_READ_ONLY);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config()).sink(sink.clone()).build().unwrap();
    run(&mut agent, 0..8);
    let records = sink.records();
    assert_eq!(read_only_findings(&records), Vec::<&Finding>::new());
    let readings: Vec<f64> = agent
        .store()
        .by_name("fs.read_only")
        .filter_map(|(_, series)| series.latest())
        .map(|point| point.value)
        .collect();
    assert_eq!(readings.len(), 2);
    assert!(readings.iter().all(|value| (value - 1.0).abs() < 1e-9));
}

#[test]
fn a_filesystem_that_turns_read_only_raises_a_warning_until_it_is_writable_again() {
    let host = host_with(WRITABLE);
    let sink = MemorySink::new();
    let mut agent = Agent::builder(host.config()).sink(sink.clone()).build().unwrap();
    run(&mut agent, 0..3);
    assert_eq!(read_only_findings(&sink.records()), Vec::<&Finding>::new());

    host.write("proc/self/mounts", DATA_READ_ONLY);
    run(&mut agent, 3..8);
    let records = sink.records();
    let raised = read_only_findings(&records);
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].phase, Phase::Raised);
    assert_eq!(raised[0].severity, Severity::Warning);
    assert_eq!(raised[0].subject.labels["mount"], "/data");

    host.write("proc/self/mounts", WRITABLE);
    run(&mut agent, 8..12);
    let records = sink.records();
    let phases: Vec<Phase> =
        read_only_findings(&records).iter().map(|finding| finding.phase).collect();
    assert_eq!(phases, [Phase::Raised, Phase::Cleared]);
}
