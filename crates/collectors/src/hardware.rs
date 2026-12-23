use std::fs;
use std::path::Path;

use sysora_telemetry::{Labels, Reason, ReasonCode, Sample};

use crate::buffer::SampleBuffer;
use crate::optional_metric::{
    HW_EDAC_CORRECTED_ERRORS_TOTAL, HW_EDAC_UNCORRECTED_ERRORS_TOTAL,
    HW_POWER_SUPPLY_CAPACITY_PERCENT, HW_POWER_SUPPLY_ONLINE, HW_TEMPERATURE_MILLICELSIUS,
    HW_THERMAL_THROTTLE_EVENTS_TOTAL,
};
use crate::{CollectContext, CollectError, Collector};

const MAX_SENSORS: usize = 64;
const MAX_SUPPLIES: usize = 16;
const MAX_CONTROLLERS: usize = 64;
const MAX_CPUS: usize = 4_096;
const LABEL_LIMIT: usize = 48;

#[derive(Clone, Copy, Debug, Default)]
pub struct HardwareCollector;

impl HardwareCollector {
    pub fn new() -> Self {
        Self
    }
}

fn clean(text: &str) -> String {
    text.trim()
        .chars()
        .take(LABEL_LIMIT)
        .map(
            |c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':') {
                    c
                } else {
                    '_'
                }
            },
        )
        .collect()
}

fn number(path: &Path) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn names(directory: &Path, prefix: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(prefix))
        .collect();
    names.sort();
    names
}

#[derive(Default)]
struct Found {
    anything: bool,
    skipped: usize,
    limited: bool,
}

fn temperatures(context: &CollectContext<'_>, buffer: &mut SampleBuffer, found: &mut Found) {
    let mut sensors = 0;
    let hwmon = context.paths.sys_path("class/hwmon");
    for chip in names(&hwmon, "hwmon") {
        let directory = hwmon.join(&chip);
        let name = fs::read_to_string(directory.join("name"))
            .map_or_else(|_| chip.clone(), |text| clean(&text));
        for file in names(&directory, "temp").iter().filter(|file| file.ends_with("_input")) {
            let stem = file.trim_end_matches("_input");
            let label = fs::read_to_string(directory.join(format!("{stem}_label")))
                .map_or_else(|_| stem.to_owned(), |text| clean(&text));
            found.anything = true;
            if sensors >= MAX_SENSORS {
                found.limited = true;
                return;
            }
            sensors += 1;
            match number(&directory.join(file)).filter(|value| *value >= 0) {
                Some(value) => {
                    let labels = Labels::single("sensor", format!("{name}/{label}"));
                    buffer.labeled(&HW_TEMPERATURE_MILLICELSIUS, &labels, lossy(value));
                }
                None => found.skipped += 1,
            }
        }
    }
    let thermal = context.paths.sys_path("class/thermal");
    for zone in names(&thermal, "thermal_zone") {
        let directory = thermal.join(&zone);
        found.anything = true;
        if sensors >= MAX_SENSORS {
            found.limited = true;
            return;
        }
        sensors += 1;
        let kind = fs::read_to_string(directory.join("type"))
            .map_or_else(|_| zone.clone(), |text| clean(&text));
        match number(&directory.join("temp")).filter(|value| *value >= 0) {
            Some(value) => {
                let labels = Labels::single("sensor", format!("zone/{kind}"));
                buffer.labeled(&HW_TEMPERATURE_MILLICELSIUS, &labels, lossy(value));
            }
            None => found.skipped += 1,
        }
    }
}

fn lossy(value: i64) -> f64 {
    sysora_telemetry::lossy_f64(value.unsigned_abs()) * if value < 0 { -1.0 } else { 1.0 }
}

fn sum_counts(directory: &Path, prefix: &str, file: &str, limit: usize) -> Option<u64> {
    let mut total = None;
    for entry in names(directory, prefix).into_iter().take(limit) {
        if let Some(value) =
            number(&directory.join(entry).join(file)).and_then(|v| u64::try_from(v).ok())
        {
            total = Some(total.unwrap_or(0_u64).saturating_add(value));
        }
    }
    total
}

fn supplies(context: &CollectContext<'_>, buffer: &mut SampleBuffer, found: &mut Found) {
    let root = context.paths.sys_path("class/power_supply");
    for (index, supply) in names(&root, "").into_iter().enumerate() {
        if index >= MAX_SUPPLIES {
            found.limited = true;
            return;
        }
        let labels = Labels::single("supply", clean(&supply));
        let directory = root.join(&supply);
        if let Some(capacity) =
            number(&directory.join("capacity")).filter(|value| (0..=100).contains(value))
        {
            found.anything = true;
            buffer.labeled(&HW_POWER_SUPPLY_CAPACITY_PERCENT, &labels, lossy(capacity));
        }
        if let Some(online) =
            number(&directory.join("online")).filter(|value| (0..=1).contains(value))
        {
            found.anything = true;
            buffer.labeled(&HW_POWER_SUPPLY_ONLINE, &labels, lossy(online));
        }
    }
}

impl Collector for HardwareCollector {
    fn name(&self) -> &'static str {
        "hardware"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        let mut buffer = SampleBuffer::new(context.at);
        let mut found = Found::default();
        temperatures(context, &mut buffer, &mut found);
        supplies(context, &mut buffer, &mut found);
        let edac = context.paths.sys_path("devices/system/edac/mc");
        if let Some(corrected) = sum_counts(&edac, "mc", "ce_count", MAX_CONTROLLERS) {
            found.anything = true;
            buffer.count(&HW_EDAC_CORRECTED_ERRORS_TOTAL, corrected);
        }
        if let Some(uncorrected) = sum_counts(&edac, "mc", "ue_count", MAX_CONTROLLERS) {
            found.anything = true;
            buffer.count(&HW_EDAC_UNCORRECTED_ERRORS_TOTAL, uncorrected);
        }
        let cpus = context.paths.sys_path("devices/system/cpu");
        if let Some(throttles) = throttle_events(&cpus) {
            found.anything = true;
            buffer.count(&HW_THERMAL_THROTTLE_EVENTS_TOTAL, throttles);
        }
        if !found.anything {
            return Err(CollectError::Unsupported(
                "this host exposes no hwmon, thermal, EDAC, throttling or power supply files"
                    .to_owned(),
            ));
        }
        if found.limited {
            let detail = "more sensors or supplies than the limits, the rest are not read";
            context.notes().degrade(Reason::new(ReasonCode::Limited, detail));
        }
        if found.skipped > 0 {
            let detail = format!("{} sensors could not be read", found.skipped);
            context.notes().degrade(Reason::new(ReasonCode::Malformed, detail));
        }
        Ok(buffer.finish())
    }
}

fn throttle_events(cpus: &Path) -> Option<u64> {
    let mut total = None;
    for cpu in names(cpus, "cpu").into_iter().take(MAX_CPUS) {
        if !cpu[3..].chars().all(|c| c.is_ascii_digit()) || cpu.len() == 3 {
            continue;
        }
        let file = cpus.join(cpu).join("thermal_throttle/core_throttle_count");
        if let Some(value) = number(&file).and_then(|v| u64::try_from(v).ok()) {
            total = Some(total.unwrap_or(0_u64).saturating_add(value));
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::CapabilityState;

    use super::{HardwareCollector, clean};
    use crate::Collector;
    use crate::testing::{FakeHost, degradations, has, value, value_where};

    fn host() -> FakeHost {
        let host = FakeHost::new();
        host.sys("class/hwmon/hwmon0/name", "coretemp\n")
            .sys("class/hwmon/hwmon0/temp1_input", "45500\n")
            .sys("class/hwmon/hwmon0/temp1_label", "Package id 0\n")
            .sys("class/hwmon/hwmon0/temp2_input", "-1000\n")
            .sys("class/thermal/thermal_zone0/type", "acpitz\n")
            .sys("class/thermal/thermal_zone0/temp", "50000\n")
            .sys("devices/system/edac/mc/mc0/ce_count", "3\n")
            .sys("devices/system/edac/mc/mc0/ue_count", "0\n")
            .sys("devices/system/edac/mc/mc1/ce_count", "4\n")
            .sys("devices/system/cpu/cpu0/thermal_throttle/core_throttle_count", "7\n")
            .sys("devices/system/cpu/cpu1/thermal_throttle/core_throttle_count", "5\n")
            .sys("devices/system/cpu/cpufreq/x", "1\n")
            .sys("class/power_supply/BAT0/capacity", "88\n")
            .sys("class/power_supply/AC/online", "1\n");
        host
    }

    #[test]
    fn every_present_source_is_reported_with_its_own_series() {
        let host = host();
        let samples = HardwareCollector::new().collect(&host.context(0)).unwrap();
        assert!(
            (value_where(
                &samples,
                "hw.temperature_millicelsius",
                "sensor",
                "coretemp/Package_id_0"
            ) - 45_500.0)
                .abs()
                < 1e-9
        );
        assert_eq!(
            samples.iter().filter(|s| s.metric.name() == "hw.temperature_millicelsius").count(),
            2
        );
        assert!(
            (value_where(&samples, "hw.temperature_millicelsius", "sensor", "zone/acpitz")
                - 50_000.0)
                .abs()
                < 1e-9
        );
        assert!((value(&samples, "hw.edac_corrected_errors_total") - 7.0).abs() < 1e-9);
        assert!((value(&samples, "hw.edac_uncorrected_errors_total")).abs() < 1e-9);
        assert!((value(&samples, "hw.thermal_throttle_events_total") - 12.0).abs() < 1e-9);
        assert!(
            (value_where(&samples, "hw.power_supply_capacity_percent", "supply", "BAT0") - 88.0)
                .abs()
                < 1e-9
        );
        assert!(
            (value_where(&samples, "hw.power_supply_online", "supply", "AC") - 1.0).abs() < 1e-9
        );
    }

    #[test]
    fn a_host_with_one_source_reports_only_that_one() {
        let host = FakeHost::new();
        host.sys("devices/system/edac/mc/mc0/ce_count", "2\n");
        let samples = HardwareCollector::new().collect(&host.context(0)).unwrap();
        assert!(has(&samples, "hw.edac_corrected_errors_total"));
        assert!(!has(&samples, "hw.edac_uncorrected_errors_total"));
        assert!(!has(&samples, "hw.temperature_millicelsius"));
    }

    #[test]
    fn a_host_with_nothing_is_unsupported() {
        let error = HardwareCollector::new().collect(&FakeHost::new().context(0)).unwrap_err();
        assert_eq!(error.capability().0, CapabilityState::Unsupported);
    }

    #[test]
    fn a_sensor_that_cannot_be_read_gives_no_value_and_degrades_the_round() {
        let host = FakeHost::new();
        host.sys("class/hwmon/hwmon0/temp1_input", "not a number\n")
            .sys("class/hwmon/hwmon0/temp2_input", "30000\n");
        let context = host.context(0);
        let samples = HardwareCollector::new().collect(&context).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(degradations(&context).len(), 1);
    }

    #[test]
    fn sensors_beyond_the_limit_are_left_out_and_the_round_is_limited() {
        let host = FakeHost::new();
        for index in 0..70 {
            host.sys(&format!("class/hwmon/hwmon{index:02}/temp1_input"), "1000\n");
        }
        let context = host.context(0);
        let samples = HardwareCollector::new().collect(&context).unwrap();
        assert_eq!(samples.len(), 64);
        assert_eq!(degradations(&context).len(), 1);
    }

    #[test]
    fn a_capacity_over_a_hundred_is_not_reported() {
        let host = FakeHost::new();
        host.sys("class/power_supply/BAT0/capacity", "250\n")
            .sys("class/power_supply/BAT0/online", "1\n");
        let samples = HardwareCollector::new().collect(&host.context(0)).unwrap();
        assert!(!has(&samples, "hw.power_supply_capacity_percent"));
        assert!(has(&samples, "hw.power_supply_online"));
    }

    #[test]
    fn labels_are_cleaned_and_cut() {
        assert_eq!(clean(" a b/c\n"), "a_b_c");
        assert_eq!(clean(&"x".repeat(100)).len(), 48);
        assert_eq!(clean("é"), "_");
    }
}
