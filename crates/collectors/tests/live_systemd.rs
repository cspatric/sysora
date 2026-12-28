use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysora_collectors::{CollectContext, Collector, SystemdUnitsCollector, SystemdUnitsSettings};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

#[test]
#[ignore = "needs a running systemd and a system bus"]
fn the_collector_runs_against_the_system_bus_of_this_host() {
    let paths = HostPaths::default();
    let mut collector = SystemdUnitsCollector::new(SystemdUnitsSettings::default());
    let start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    for round in 0..3_u64 {
        let at =
            Timestamp::from_unix_millis(u64::try_from(start.as_millis()).unwrap() + round * 2_000);
        let context = CollectContext::new(&paths, at).elapsed(Duration::from_secs(round * 2));
        let started = Instant::now();
        let samples = collector.collect(&context).unwrap();
        let took = started.elapsed();
        let notes = context.notes().take();
        println!("round {round}: {} samples in {took:?}, {} notes", samples.len(), notes.len());
        for sample in &samples {
            if sample.metric.name() == "systemd.units" {
                println!("  units {} = {}", sample.labels, sample.value);
            } else {
                println!("  {} {} = {}", sample.metric.name(), sample.labels, sample.value);
            }
        }
        for note in &notes {
            println!("  note {note:?}");
        }
        assert!(samples.iter().any(|sample| sample.metric.name() == "systemd.units"));
    }
}
