use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sysora_collectors::{CollectContext, Collector, JournalCollector, JournalSettings};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

#[test]
#[ignore = "needs journalctl and a readable journal on this host"]
fn the_collector_reads_the_journal_of_this_host() {
    let paths = HostPaths::default();
    let settings = JournalSettings { unit_labels: true, ..JournalSettings::default() };
    let mut collector = JournalCollector::new(settings);
    let start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let origin = Instant::now();
    for round in 0..4_u64 {
        if round > 0 {
            thread::sleep(Duration::from_secs(3));
        }
        let at = Timestamp::from_unix_millis(
            u64::try_from(start.as_millis()).unwrap()
                + u64::try_from(origin.elapsed().as_millis()).unwrap(),
        );
        let context = CollectContext::new(&paths, at).elapsed(origin.elapsed());
        let started = Instant::now();
        let samples = collector.collect(&context).unwrap();
        let took = started.elapsed();
        let notes = context.notes().take();
        println!("round {round}: {} samples in {took:?}, {} notes", samples.len(), notes.len());
        for sample in &samples {
            println!("  {} {} = {}", sample.metric.name(), sample.labels, sample.value);
        }
        for note in &notes {
            println!("  note {note:?}");
        }
        assert!(samples.iter().any(|sample| sample.metric.name() == "journal.entries_total"));
        assert_eq!(collector.take_events().len(), 0);
    }
}
