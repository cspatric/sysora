use std::path::Path;

use sysora_telemetry::{CapabilityState, Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::math::percent_of;
use crate::metric::{
    MEM_AVAILABLE_BYTES, MEM_TOTAL_BYTES, MEM_USED_PERCENT, SWAP_TOTAL_BYTES, SWAP_USED_BYTES,
    SWAP_USED_PERCENT,
};
use crate::parse::{colon_pairs, parse_number, read_text};
use crate::{CollectContext, CollectError, Collector};

#[derive(Clone, Copy, Debug, Default)]
pub struct MemoryCollector;

impl MemoryCollector {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Clone, Copy, Debug)]
struct MemInfo {
    total: u64,
    available: Option<u64>,
    swap_total: Option<u64>,
    swap_free: Option<u64>,
}

impl MemInfo {
    fn parse(path: &Path, text: &str) -> Result<Self, CollectError> {
        let mut total = None;
        let mut available = None;
        let mut swap_total = None;
        let mut swap_free = None;
        for (key, value) in colon_pairs(text) {
            match key {
                "MemTotal" => total = Some(bytes_of(path, key, value)?),
                "MemAvailable" => available = Some(bytes_of(path, key, value)?),
                "SwapTotal" => swap_total = Some(bytes_of(path, key, value)?),
                "SwapFree" => swap_free = Some(bytes_of(path, key, value)?),
                _ => {}
            }
        }
        let total = total.ok_or_else(|| CollectError::parse(path, "MemTotal is missing"))?;
        if total == 0 {
            return Err(CollectError::parse(path, "MemTotal is zero"));
        }
        Ok(Self { total, available, swap_total, swap_free })
    }
}

pub(crate) fn bytes_of(path: &Path, key: &str, value: &str) -> Result<u64, CollectError> {
    let mut tokens = value.split_whitespace();
    let number: u64 = parse_number(path, key, tokens.next().unwrap_or_default())?;
    match tokens.next() {
        None => Ok(number),
        Some("kB") => Ok(number.saturating_mul(1024)),
        Some(unit) => Err(CollectError::parse(path, format!("{key} has an unknown unit {unit:?}"))),
    }
}

fn note_without_available(context: &CollectContext<'_>) {
    let reason = Reason::new(
        ReasonCode::NotPresent,
        "this kernel does not print MemAvailable in /proc/meminfo",
    );
    let unlabeled = Labels::new();
    for metric in [&MEM_AVAILABLE_BYTES, &MEM_USED_PERCENT] {
        context.notes().signal(metric, &unlabeled, CapabilityState::Unsupported, reason.clone());
    }
}

impl Collector for MemoryCollector {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let path = context.paths.proc_path("meminfo");
        let info = MemInfo::parse(&path, &read_text(&path)?)?;
        let mut buffer = SampleBuffer::new(context.at);
        buffer.count(&MEM_TOTAL_BYTES, info.total);
        match info.available {
            Some(available) => {
                buffer.count(&MEM_AVAILABLE_BYTES, available);
                if let Some(percent) = percent_of(info.total.saturating_sub(available), info.total)
                {
                    buffer.gauge(&MEM_USED_PERCENT, percent);
                }
            }
            None => note_without_available(context),
        }
        if let (Some(total), Some(free)) = (info.swap_total, info.swap_free) {
            let used = total.saturating_sub(free);
            buffer.count(&SWAP_TOTAL_BYTES, total);
            buffer.count(&SWAP_USED_BYTES, used);
            if let Some(percent) = percent_of(used, total) {
                buffer.gauge(&SWAP_USED_PERCENT, percent);
            }
        }
        Ok(buffer.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryCollector;
    use sysora_telemetry::CapabilityState;

    use crate::Collector;
    use crate::testing::{FakeHost, assert_close, has, signals, value};

    const MEMINFO: &str = "\
MemTotal:       16384000 kB
MemFree:         1024000 kB
MemAvailable:    8192000 kB
Buffers:          204800 kB
Cached:          4096000 kB
SwapCached:            0 kB
SwapTotal:       2097152 kB
SwapFree:        1572864 kB
HugePages_Total:       0
Hugepagesize:       2048 kB
";

    fn collect(meminfo: &str) -> Result<Vec<sysora_telemetry::Sample>, crate::CollectError> {
        let host = FakeHost::new();
        host.proc("meminfo", meminfo);
        MemoryCollector::new().collect(&host.context(0))
    }

    #[test]
    fn reports_memory_and_swap_in_bytes() {
        let samples = collect(MEMINFO).unwrap();
        assert_close(value(&samples, "mem.total_bytes"), 16_777_216_000.0);
        assert_close(value(&samples, "mem.available_bytes"), 8_388_608_000.0);
        assert_close(value(&samples, "mem.used_percent"), 50.0);
        assert_close(value(&samples, "swap.total_bytes"), 2_147_483_648.0);
        assert_close(value(&samples, "swap.used_bytes"), 536_870_912.0);
        assert_close(value(&samples, "swap.used_percent"), 25.0);
    }

    #[test]
    fn a_host_without_swap_has_no_swap_percentage() {
        let text = MEMINFO.replace("SwapTotal:       2097152 kB", "SwapTotal:             0 kB");
        let samples =
            collect(&text.replace("SwapFree:        1572864 kB", "SwapFree:              0 kB"))
                .unwrap();
        assert_close(value(&samples, "swap.total_bytes"), 0.0);
        assert!(!has(&samples, "swap.used_percent"));
    }

    #[test]
    fn available_memory_above_the_total_is_clamped() {
        let samples = collect("MemTotal: 100 kB\nMemAvailable: 200 kB\n").unwrap();
        assert_close(value(&samples, "mem.used_percent"), 0.0);
    }

    #[test]
    fn a_missing_total_is_a_parse_error() {
        let error = collect("MemAvailable: 100 kB\n").unwrap_err();
        assert!(error.to_string().contains("MemTotal is missing"));
    }

    #[test]
    fn kernels_without_memavailable_keep_total_and_swap_and_say_what_is_missing() {
        let host = FakeHost::new();
        host.proc("meminfo", "MemTotal: 100 kB\nSwapTotal: 50 kB\nSwapFree: 25 kB\n");
        let context = host.context(0);
        let samples = MemoryCollector::new().collect(&context).unwrap();
        assert_close(value(&samples, "mem.total_bytes"), 102_400.0);
        assert_close(value(&samples, "swap.used_percent"), 50.0);
        assert!(!has(&samples, "mem.available_bytes"));
        assert!(!has(&samples, "mem.used_percent"));
        assert_eq!(
            signals(&context),
            [
                ("mem.available_bytes".to_owned(), CapabilityState::Unsupported),
                ("mem.used_percent".to_owned(), CapabilityState::Unsupported),
            ]
        );
    }

    #[test]
    fn malformed_values_and_units_are_parse_errors() {
        assert!(collect("MemTotal: lots kB\nMemAvailable: 1 kB\n").is_err());
        assert!(collect("MemTotal: 1 MB\nMemAvailable: 1 kB\n").is_err());
        assert!(collect("MemTotal: 0 kB\nMemAvailable: 0 kB\n").is_err());
        assert!(collect("").is_err());
    }

    #[test]
    fn a_missing_file_is_unavailable() {
        let host = FakeHost::new();
        let error = MemoryCollector::new().collect(&host.context(0)).unwrap_err();
        assert!(error.is_unavailable());
    }
}
