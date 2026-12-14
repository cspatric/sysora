use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::str::FromStr;

use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode};

use crate::error::is_absent_kind;
use crate::{CollectContext, CollectError};

pub(crate) const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn read_text(path: &Path) -> Result<String, CollectError> {
    read_capped(path, MAX_READ_BYTES)
}

fn read_capped(path: &Path, limit: u64) -> Result<String, CollectError> {
    let file = File::open(path).map_err(|source| CollectError::read(path, source))?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| CollectError::read(path, source))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(CollectError::too_large(path, limit));
    }
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

pub(crate) fn read_optional(path: &Path) -> Result<Option<String>, CollectError> {
    match read_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(CollectError::Read { source, .. }) if is_absent_kind(source.kind()) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read_noted(
    context: &CollectContext<'_>,
    path: &Path,
    metric: &Metric,
    labels: &Labels,
) -> Result<Option<String>, CollectError> {
    match read_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(CollectError::Read { source, .. }) if source.kind() == ErrorKind::PermissionDenied => {
            let reason = Reason::new(
                ReasonCode::PermissionDenied,
                format!("cannot read {}: {source}", path.display()),
            );
            context.notes().signal(metric, labels, CapabilityState::Denied, reason);
            Ok(None)
        }
        Err(CollectError::Read { source, .. }) if is_absent_kind(source.kind()) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read_number_noted(
    context: &CollectContext<'_>,
    path: &Path,
    metric: &Metric,
    labels: &Labels,
) -> Result<Option<u64>, CollectError> {
    read_noted(context, path, metric, labels)?.map(|text| single_number(path, &text)).transpose()
}

pub(crate) fn parse_number<T: FromStr>(
    path: &Path,
    what: &str,
    token: &str,
) -> Result<T, CollectError> {
    token
        .parse()
        .map_err(|_| CollectError::parse(path, format!("{what} is not a number: {token:?}")))
}

pub(crate) fn parse_finite(path: &Path, what: &str, token: &str) -> Result<f64, CollectError> {
    let value: f64 = parse_number(path, what, token)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(CollectError::parse(path, format!("{what} is not finite: {token:?}")))
    }
}

pub(crate) fn single_number<T: FromStr>(path: &Path, text: &str) -> Result<T, CollectError> {
    let token = text.split_whitespace().next().unwrap_or_default();
    parse_number(path, "the first field", token)
}

pub(crate) fn limit_or_max(path: &Path, text: &str) -> Result<Option<u64>, CollectError> {
    let token = text.split_whitespace().next().unwrap_or_default();
    if token == "max" {
        return Ok(None);
    }
    parse_number(path, "the limit", token).map(Some)
}

pub(crate) fn read_number(path: &Path) -> Result<Option<u64>, CollectError> {
    read_optional(path)?.map(|text| single_number(path, &text)).transpose()
}

pub(crate) fn read_limit(path: &Path) -> Result<Option<u64>, CollectError> {
    match read_optional(path)? {
        Some(text) => limit_or_max(path, &text),
        None => Ok(None),
    }
}

pub(crate) fn space_pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let (key, value) = line.trim().split_once(char::is_whitespace)?;
        Some((key, value.trim_start()))
    })
}

pub(crate) fn colon_pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|line| {
        let (key, value) = line.split_once(':')?;
        Some((key.trim(), value.trim()))
    })
}

pub(crate) fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

pub(crate) fn decode_octal_escapes(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if let Some(value) = (byte == b'\\').then(|| octal_byte(bytes, index + 1)).flatten() {
            decoded.push(value);
            index += 4;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn octal_byte(bytes: &[u8], start: usize) -> Option<u8> {
    let digits = bytes.get(start..start + 3)?;
    let value = digits.iter().try_fold(0_u32, |accumulated, digit| match digit {
        b'0'..=b'7' => Some(accumulated * 8 + u32::from(digit - b'0')),
        _ => None,
    })?;
    u8::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sysora_telemetry::{CapabilityState, Labels, ReasonCode};

    use super::{
        colon_pairs, decode_octal_escapes, limit_or_max, parse_finite, parse_number, read_capped,
        read_limit, read_noted, read_number, read_optional, read_text, single_number, space_pairs,
    };

    use crate::testing::{FakeHost, signals};

    const PATH: &str = "/proc/test";

    #[test]
    fn colon_pairs_trim_both_sides() {
        let pairs: Vec<_> =
            colon_pairs("MemTotal:   16 kB\nbroken line\nSwapFree:  0 kB").collect();
        assert_eq!(pairs, [("MemTotal", "16 kB"), ("SwapFree", "0 kB")]);
    }

    #[test]
    fn space_pairs_split_at_the_first_gap() {
        let pairs: Vec<_> = space_pairs("oom_kill 3\n  pgfault    99 \nlonely").collect();
        assert_eq!(pairs, [("oom_kill", "3"), ("pgfault", "99")]);
    }

    #[test]
    fn numbers_name_what_failed_to_parse() {
        let error = parse_number::<u64>(Path::new(PATH), "MemTotal", "abc").unwrap_err();
        assert_eq!(
            error.to_string(),
            "unexpected content in /proc/test: MemTotal is not a number: \"abc\""
        );
        assert_eq!(parse_number::<u64>(Path::new(PATH), "MemTotal", "42").unwrap(), 42);
    }

    #[test]
    fn floats_that_are_not_finite_are_rejected() {
        let path = Path::new(PATH);
        assert!((parse_finite(path, "load", "1.5").unwrap() - 1.5).abs() < 1e-12);
        for token in ["inf", "-inf", "infinity", "NaN", "nan", "1e999"] {
            let error = parse_finite(path, "load", token).unwrap_err();
            assert!(error.to_string().contains("is not finite"), "{token}: {error}");
        }
        assert!(parse_finite(path, "load", "abc").is_err());
    }

    #[test]
    fn single_numbers_use_the_first_field() {
        assert_eq!(single_number::<u64>(Path::new(PATH), "123 456\n").unwrap(), 123);
        assert!(single_number::<u64>(Path::new(PATH), "").is_err());
    }

    #[test]
    fn limits_may_be_unbounded() {
        assert_eq!(limit_or_max(Path::new(PATH), "max\n").unwrap(), None);
        assert_eq!(limit_or_max(Path::new(PATH), "4096\n").unwrap(), Some(4096));
        assert!(limit_or_max(Path::new(PATH), "many").is_err());
    }

    #[test]
    fn octal_escapes_are_decoded() {
        assert_eq!(decode_octal_escapes(r"/mnt/my\040disk"), "/mnt/my disk");
        assert_eq!(decode_octal_escapes(r"a\011b\012c\134d"), "a\tb\nc\\d");
        assert_eq!(decode_octal_escapes("/plain"), "/plain");
    }

    #[test]
    fn malformed_escapes_are_kept_verbatim() {
        assert_eq!(decode_octal_escapes(r"a\04"), r"a\04");
        assert_eq!(decode_octal_escapes(r"a\999"), r"a\999");
        assert_eq!(decode_octal_escapes(r"a\777"), r"a\777");
        assert_eq!(decode_octal_escapes("trailing\\"), "trailing\\");
    }

    #[test]
    fn optional_numbers_and_limits_read_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let number = dir.path().join("current");
        let limit = dir.path().join("max");
        std::fs::write(&number, "4096\n").unwrap();
        std::fs::write(&limit, "max\n").unwrap();
        assert_eq!(read_number(&number).unwrap(), Some(4096));
        assert_eq!(read_number(&dir.path().join("absent")).unwrap(), None);
        assert_eq!(read_limit(&limit).unwrap(), None);
        std::fs::write(&limit, "512\n").unwrap();
        assert_eq!(read_limit(&limit).unwrap(), Some(512));
        assert_eq!(read_limit(&dir.path().join("absent")).unwrap(), None);
        std::fs::write(&number, "lots\n").unwrap();
        assert!(read_number(&number).is_err());
    }

    #[test]
    fn reading_replaces_invalid_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mounts");
        std::fs::write(&path, [b'a', 0xff, b'b']).unwrap();
        assert_eq!(read_text(&path).unwrap(), "a\u{fffd}b");
    }

    #[test]
    fn a_file_at_the_limit_is_read_and_one_byte_more_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("table");
        std::fs::write(&path, "0123456789").unwrap();
        assert_eq!(read_capped(&path, 10).unwrap(), "0123456789");
        let error = read_capped(&path, 9).unwrap_err();
        assert_eq!(error.capability(), (CapabilityState::Degraded, ReasonCode::Limited));
        assert_eq!(error.to_string(), format!("{} is larger than 9 bytes", path.display()));
    }

    #[test]
    fn an_empty_file_is_an_empty_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty");
        std::fs::write(&path, "").unwrap();
        assert_eq!(read_capped(&path, 0).unwrap(), "");
    }

    #[test]
    fn optional_reads_tolerate_absence_only() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_optional(&dir.path().join("missing")).unwrap(), None);
        assert!(read_optional(dir.path()).is_err());
    }

    #[test]
    fn a_denied_optional_read_is_an_error_and_not_an_absence() {
        let host = FakeHost::new();
        host.proc("secret", "1\n");
        if !host.deny_proc("secret") {
            return;
        }
        let error = read_optional(&host.paths().proc_path("secret")).unwrap_err();
        assert!(error.is_unavailable());
        assert_eq!(error.capability(), (CapabilityState::Denied, ReasonCode::PermissionDenied));
    }

    #[test]
    fn a_noted_read_records_a_denial_and_stays_quiet_about_absence() {
        let host = FakeHost::new();
        host.proc("secret", "1\n");
        let context = host.context(0);
        let metric = &crate::metric::LOAD_1M;
        let labels = Labels::new();
        let absent = host.paths().proc_path("absent");
        assert_eq!(read_noted(&context, &absent, metric, &labels).unwrap(), None);
        assert!(context.notes().is_empty());
        if !host.deny_proc("secret") {
            return;
        }
        let secret = host.paths().proc_path("secret");
        assert_eq!(read_noted(&context, &secret, metric, &labels).unwrap(), None);
        assert_eq!(signals(&context), [("load.1m".to_owned(), CapabilityState::Denied)]);
    }
}
