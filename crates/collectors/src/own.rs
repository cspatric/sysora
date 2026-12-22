use rustix::param::clock_ticks_per_second;
use sysora_host::HostPaths;
use sysora_telemetry::lossy_f64;

use crate::CollectError;
use crate::parse::read_text;
use crate::process::{cpu_ticks, resident_bytes};

pub fn resident_memory(paths: &HostPaths) -> Result<u64, CollectError> {
    let statm = paths.proc_path("self/statm");
    resident_bytes(&statm, &read_text(&statm)?)
}

pub fn cpu_seconds(paths: &HostPaths) -> Result<f64, CollectError> {
    let stat = paths.proc_path("self/stat");
    let ticks = cpu_ticks(&stat, &read_text(&stat)?)?;
    match clock_ticks_per_second() {
        0 => Err(CollectError::Unsupported(
            "the kernel did not report the clock tick rate".to_owned(),
        )),
        per_second => Ok(lossy_f64(ticks) / lossy_f64(per_second)),
    }
}

#[cfg(test)]
mod tests {
    use rustix::param::{clock_ticks_per_second, page_size};
    use sysora_host::HostPaths;

    use super::{cpu_seconds, resident_memory};
    use crate::CollectError;
    use crate::testing::{FakeHost, assert_close};

    fn stat(utime: u64, stime: u64) -> String {
        format!(
            "1234 (my (odd) agent) S 1 1234 1234 0 -1 4194560 500 0 0 0 {utime} {stime} 0 0 \
             20 0 8 0 100 1000000 1000 18446744073709551615\n"
        )
    }

    #[test]
    fn the_resident_size_is_the_second_statm_field_in_bytes() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000 321 10 1 0 4 0\n");
        let expected = 321 * u64::try_from(page_size()).unwrap();
        assert_eq!(resident_memory(host.paths()).unwrap(), expected);
    }

    #[test]
    fn the_cpu_time_is_user_plus_system_ticks_in_seconds() {
        let host = FakeHost::new();
        let ticks = clock_ticks_per_second();
        host.proc("self/stat", &stat(3 * ticks, 2 * ticks));
        assert_close(cpu_seconds(host.paths()).unwrap(), 5.0);
    }

    #[test]
    fn a_missing_file_is_an_error_and_never_zero() {
        let paths = HostPaths::under("/definitely/not/here");
        assert!(matches!(resident_memory(&paths), Err(CollectError::Read { .. })));
        assert!(matches!(cpu_seconds(&paths), Err(CollectError::Read { .. })));
    }

    #[test]
    fn a_malformed_file_is_a_parse_error() {
        let host = FakeHost::new();
        host.proc("self/statm", "5000\n").proc("self/stat", "1 (sysora) S\n");
        assert!(matches!(resident_memory(host.paths()), Err(CollectError::Parse { .. })));
        assert!(matches!(cpu_seconds(host.paths()), Err(CollectError::Parse { .. })));
    }
}
