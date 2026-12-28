use crate::error::NegotiationError;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MIN_PROTOCOL_VERSION: u32 = 1;
pub const ALPN_SESSION: &[u8] = b"sysora-hub/1";
pub const ALPN_ENROLL: &[u8] = b"sysora-enroll/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionRange {
    pub min: u32,
    pub max: u32,
}

impl VersionRange {
    pub const SUPPORTED: VersionRange =
        VersionRange { min: MIN_PROTOCOL_VERSION, max: PROTOCOL_VERSION };

    pub fn validate(self) -> Result<Self, NegotiationError> {
        if self.min == 0 || self.min > self.max {
            return Err(NegotiationError::InvalidRange { min: self.min, max: self.max });
        }
        Ok(self)
    }
}

pub fn negotiate(local: VersionRange, remote: VersionRange) -> Result<u32, NegotiationError> {
    let local = local.validate()?;
    let remote = remote.validate()?;
    let highest = local.max.min(remote.max);
    let lowest = local.min.max(remote.min);
    if highest < lowest {
        return Err(NegotiationError::NoCommonVersion {
            local_min: local.min,
            local_max: local.max,
            remote_min: remote.min,
            remote_max: remote.max,
        });
    }
    Ok(highest)
}
