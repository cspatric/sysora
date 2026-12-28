use std::time::Duration;

use crate::error::SdkError;

pub const HARD_MAX_PAGE: u32 = 1000;
pub const HARD_MAX_ITEMS: usize = 100_000;
pub const HARD_MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
pub const HARD_MAX_HEAD_BYTES: usize = 64 * 1024;
pub const HARD_MAX_TIMEOUT: Duration = Duration::from_secs(300);
pub const MIN_FOLLOW_INTERVAL: Duration = Duration::from_millis(500);
pub const HARD_MAX_FOLLOW_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub page_size: u32,
    pub max_items: usize,
    pub max_body_bytes: usize,
    pub max_head_bytes: usize,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub body_timeout: Duration,
    pub follow_interval: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            page_size: 100,
            max_items: 10_000,
            max_body_bytes: 16 * 1024 * 1024,
            max_head_bytes: 16 * 1024,
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(10),
            body_timeout: Duration::from_secs(20),
            follow_interval: Duration::from_secs(5),
        }
    }
}

fn within(name: &str, value: usize, max: usize) -> Result<(), SdkError> {
    if value == 0 || value > max {
        return Err(SdkError::Config(format!("{name} must be from 1 to {max}, not {value}")));
    }
    Ok(())
}

fn timeout(name: &str, value: Duration) -> Result<(), SdkError> {
    if value.is_zero() || value > HARD_MAX_TIMEOUT {
        return Err(SdkError::Config(format!(
            "{name} must be above zero and at most {} seconds",
            HARD_MAX_TIMEOUT.as_secs()
        )));
    }
    Ok(())
}

impl Limits {
    pub fn validate(&self) -> Result<(), SdkError> {
        within("page_size", self.page_size as usize, HARD_MAX_PAGE as usize)?;
        within("max_items", self.max_items, HARD_MAX_ITEMS)?;
        within("max_body_bytes", self.max_body_bytes, HARD_MAX_BODY_BYTES)?;
        within("max_head_bytes", self.max_head_bytes, HARD_MAX_HEAD_BYTES)?;
        timeout("connect_timeout", self.connect_timeout)?;
        timeout("request_timeout", self.request_timeout)?;
        timeout("body_timeout", self.body_timeout)?;
        if self.follow_interval < MIN_FOLLOW_INTERVAL
            || self.follow_interval > HARD_MAX_FOLLOW_INTERVAL
        {
            return Err(SdkError::Config(format!(
                "follow_interval must be from {} ms to {} s",
                MIN_FOLLOW_INTERVAL.as_millis(),
                HARD_MAX_FOLLOW_INTERVAL.as_secs()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{HARD_MAX_ITEMS, HARD_MAX_PAGE, Limits, MIN_FOLLOW_INTERVAL};

    #[test]
    fn the_defaults_are_valid_and_inside_every_ceiling() {
        let limits = Limits::default();
        limits.validate().unwrap();
        assert!(limits.page_size <= HARD_MAX_PAGE);
        assert!(limits.max_items <= HARD_MAX_ITEMS);
    }

    #[test]
    fn every_bound_refuses_zero_and_anything_above_its_ceiling() {
        let defaults = Limits::default();
        let broken = [
            Limits { page_size: 0, ..defaults },
            Limits { page_size: HARD_MAX_PAGE + 1, ..defaults },
            Limits { max_items: 0, ..defaults },
            Limits { max_items: HARD_MAX_ITEMS + 1, ..defaults },
            Limits { max_body_bytes: 0, ..defaults },
            Limits { max_body_bytes: usize::MAX, ..defaults },
            Limits { max_head_bytes: 0, ..defaults },
            Limits { max_head_bytes: 1 << 30, ..defaults },
            Limits { connect_timeout: Duration::ZERO, ..defaults },
            Limits { request_timeout: Duration::from_secs(301), ..defaults },
            Limits { body_timeout: Duration::ZERO, ..defaults },
            Limits { follow_interval: Duration::from_millis(499), ..defaults },
            Limits { follow_interval: Duration::from_secs(3601), ..defaults },
        ];
        for limits in broken {
            assert!(limits.validate().is_err(), "{limits:?}");
        }
        Limits { follow_interval: MIN_FOLLOW_INTERVAL, ..defaults }.validate().unwrap();
    }
}
