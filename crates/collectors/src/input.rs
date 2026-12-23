use std::io::ErrorKind;
use std::path::Path;

use sysora_telemetry::{CapabilityState, Labels, Metric, Reason, ReasonCode};

use crate::error::is_absent_kind;
use crate::parse::read_text;
use crate::{CollectContext, CollectError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Text(String),
    Absent,
    Denied(String),
}

impl Input {
    pub(crate) fn read(path: &Path) -> Result<Self, CollectError> {
        match read_text(path) {
            Ok(text) => Ok(Self::Text(text)),
            Err(CollectError::Read { source, .. }) if is_absent_kind(source.kind()) => {
                Ok(Self::Absent)
            }
            Err(CollectError::Read { source, .. })
                if source.kind() == ErrorKind::PermissionDenied =>
            {
                Ok(Self::Denied(format!("cannot read {}: {source}", path.display())))
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn text(
        self,
        context: &CollectContext<'_>,
        path: &Path,
        metrics: &[&Metric],
    ) -> Option<String> {
        match self {
            Self::Text(text) => Some(text),
            Self::Absent => {
                let reason = Reason::new(
                    ReasonCode::NotPresent,
                    format!("{} does not exist on this host", path.display()),
                );
                withhold(context, metrics, CapabilityState::Unsupported, &reason);
                None
            }
            Self::Denied(detail) => {
                let reason = Reason::new(ReasonCode::PermissionDenied, detail);
                withhold(context, metrics, CapabilityState::Denied, &reason);
                None
            }
        }
    }
}

pub(crate) fn withhold(
    context: &CollectContext<'_>,
    metrics: &[&Metric],
    state: CapabilityState,
    reason: &Reason,
) {
    let unlabeled = Labels::new();
    for metric in metrics {
        context.notes().signal(metric, &unlabeled, state, reason.clone());
    }
}

pub(crate) fn degraded(context: &CollectContext<'_>, error: &CollectError) {
    context.notes().degrade(Reason::new(error.capability().1, error.to_string()));
}

pub(crate) fn missing(context: &CollectContext<'_>, metric: &Metric, detail: impl Into<String>) {
    let reason = Reason::new(ReasonCode::NotPresent, detail);
    withhold(context, &[metric], CapabilityState::Unsupported, &reason);
}

#[cfg(test)]
mod tests {
    use sysora_telemetry::CapabilityState;

    use super::Input;
    use crate::metric::MEM_TOTAL_BYTES;
    use crate::testing::{FakeHost, signals};

    #[test]
    fn a_readable_file_is_returned_as_text() {
        let host = FakeHost::new();
        host.proc("meminfo", "x");
        let path = host.paths().proc_path("meminfo");
        assert_eq!(Input::read(&path).unwrap(), Input::Text("x".to_owned()));
    }

    #[test]
    fn a_missing_file_is_absent_and_noted_as_unsupported() {
        let host = FakeHost::new();
        let path = host.paths().proc_path("meminfo");
        let input = Input::read(&path).unwrap();
        assert_eq!(input, Input::Absent);
        let context = host.context(0);
        assert_eq!(input.text(&context, &path, &[&MEM_TOTAL_BYTES]), None);
        assert_eq!(
            signals(&context),
            [("mem.total_bytes".to_owned(), CapabilityState::Unsupported)]
        );
    }

    #[test]
    fn a_forbidden_file_is_denied_and_noted_as_denied() {
        let host = FakeHost::new();
        host.proc("meminfo", "x");
        if !host.deny_proc("meminfo") {
            return;
        }
        let path = host.paths().proc_path("meminfo");
        let input = Input::read(&path).unwrap();
        assert!(matches!(input, Input::Denied(_)));
        let context = host.context(0);
        assert_eq!(input.text(&context, &path, &[&MEM_TOTAL_BYTES]), None);
        assert_eq!(signals(&context), [("mem.total_bytes".to_owned(), CapabilityState::Denied)]);
    }

    #[test]
    fn other_read_failures_stay_errors() {
        let host = FakeHost::new();
        host.proc("meminfo/inner", "x");
        let path = host.paths().proc_path("meminfo");
        assert!(Input::read(&path).is_err());
    }
}
