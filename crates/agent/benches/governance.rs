use std::error::Error;
use std::io::Write;
use std::time::{Duration, Instant};

use sysora_agent::{Agent, Config, ModelsConfig, StatusConfig, TierSettings, encode_baselines};
use sysora_event_engine::{Point, TierStore};
use sysora_telemetry::{Labels, SeriesKey, Timestamp, count_as_f64, lossy_f64};

type Outcome = Result<(), Box<dyn Error>>;

fn median(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values.get(values.len() / 2).copied().unwrap_or_default()
}

fn at(second: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + second * 1_000)
}

fn micros(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000_000.0
}

fn round_of_the_agent(out: &mut dyn Write) -> Outcome {
    let config = Config {
        sinks: Vec::new(),
        status: StatusConfig { enabled: false, ..StatusConfig::default() },
        models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
        ..Config::default()
    };
    let mut agent = Agent::new(config)?;
    for second in 0..5 {
        agent.tick(at(second));
    }
    let samples: Vec<Duration> = (5..205)
        .map(|second| {
            let started = Instant::now();
            agent.tick(at(second * 10));
            started.elapsed()
        })
        .collect();
    let worst = samples.iter().max().copied().unwrap_or_default();
    writeln!(
        out,
        "agent round, default configuration, real /proc: median {:.0} us, worst of 200 {:.0} us, {} series",
        micros(median(samples)),
        micros(worst),
        agent.store().len()
    )?;
    Ok(())
}

fn tiers() -> Result<TierStore, Box<dyn Error>> {
    let settings =
        TierSettings { metrics: vec!["m".to_owned()], max_series: 64, ..TierSettings::default() };
    Ok(TierStore::new(settings.tier_config())?)
}

fn tier_recording(out: &mut dyn Write) -> Outcome {
    let mut store = tiers()?;
    let keys: Vec<SeriesKey> =
        (0..64).map(|index| SeriesKey::new("m", Labels::single("n", index.to_string()))).collect();
    let minutes = 10_200_u64;
    let started = Instant::now();
    for minute in 0..minutes {
        for (index, key) in keys.iter().enumerate() {
            let value = count_as_f64(index) + lossy_f64(minute % 17);
            store.record(key, Point { at: at(minute * 60), value });
        }
    }
    let elapsed = started.elapsed();
    let calls = minutes * 64;
    writeln!(
        out,
        "tier recording: {calls} points in {:.0} ms, {:.0} ns per point, {} buckets, {} bytes held",
        elapsed.as_secs_f64() * 1_000.0,
        elapsed.as_secs_f64() * 1_000_000_000.0 / lossy_f64(calls),
        store.bucket_count(),
        store.used_bytes()
    )?;
    let mut encodings = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let bytes = encode_baselines(&store, at(0))?;
        std::hint::black_box(bytes.len());
        encodings.push(started.elapsed());
    }
    let size = encode_baselines(&store, at(0))?.len();
    writeln!(
        out,
        "baseline file, 64 full series: encode median {:.0} ms, {size} bytes",
        median(encodings).as_secs_f64() * 1_000.0
    )?;
    Ok(())
}

fn main() -> Outcome {
    let mut out = std::io::stdout().lock();
    round_of_the_agent(&mut out)?;
    tier_recording(&mut out)
}
