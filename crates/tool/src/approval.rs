use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_audit::Digest;
use sysora_telemetry::Timestamp;
use thiserror::Error;

pub const MAX_APPROVAL_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
pub const DEFAULT_LEDGER_CAPACITY: usize = 4096;
pub const MAX_NONCE_BYTES: usize = 64;
pub const MIN_NONCE_BYTES: usize = 16;
pub const CLOCK_SKEW: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub action: Digest,
    pub nonce: String,
    pub approver: String,
    pub granted_at: Timestamp,
    pub expires_at: Timestamp,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApprovalError {
    #[error("the approval was granted for a different action")]
    ActionMismatch,
    #[error("the approval expired")]
    Expired,
    #[error("the approval is dated in the future")]
    NotYetValid,
    #[error("an approval may last at most {} hours", MAX_APPROVAL_LIFETIME.as_secs() / 3600)]
    LifetimeTooLong,
    #[error("the approval ends before it begins")]
    Inverted,
    #[error(
        "the nonce must be {MIN_NONCE_BYTES} to {MAX_NONCE_BYTES} characters of letters and digits"
    )]
    BadNonce,
    #[error("the approval was already used")]
    Replayed,
    #[error("too many approvals are recorded as used, none can be accepted until some expire")]
    LedgerFull,
}

impl Approval {
    pub fn check(&self, action: &Digest, now: Timestamp) -> Result<(), ApprovalError> {
        if self.action != *action {
            return Err(ApprovalError::ActionMismatch);
        }
        if self.nonce.len() < MIN_NONCE_BYTES
            || self.nonce.len() > MAX_NONCE_BYTES
            || !self.nonce.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return Err(ApprovalError::BadNonce);
        }
        if self.expires_at <= self.granted_at {
            return Err(ApprovalError::Inverted);
        }
        if self.expires_at.duration_since(self.granted_at) > MAX_APPROVAL_LIFETIME {
            return Err(ApprovalError::LifetimeTooLong);
        }
        if self.granted_at > now.saturating_add(CLOCK_SKEW) {
            return Err(ApprovalError::NotYetValid);
        }
        if now >= self.expires_at {
            return Err(ApprovalError::Expired);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NonceLedger {
    capacity: usize,
    used: BTreeMap<String, Timestamp>,
}

impl Default for NonceLedger {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_LEDGER_CAPACITY)
    }
}

impl NonceLedger {
    pub fn with_capacity(capacity: usize) -> Self {
        Self { capacity: capacity.max(1), used: BTreeMap::new() }
    }

    pub fn len(&self) -> usize {
        self.used.len()
    }

    pub fn is_empty(&self) -> bool {
        self.used.is_empty()
    }

    pub fn contains(&self, nonce: &str) -> bool {
        self.used.contains_key(nonce)
    }

    pub fn consume(
        &mut self,
        approval: &Approval,
        action: &Digest,
        now: Timestamp,
    ) -> Result<(), ApprovalError> {
        approval.check(action, now)?;
        self.used.retain(|_, expires_at| *expires_at > now);
        if self.used.contains_key(&approval.nonce) {
            return Err(ApprovalError::Replayed);
        }
        if self.used.len() >= self.capacity {
            return Err(ApprovalError::LedgerFull);
        }
        self.used.insert(approval.nonce.clone(), approval.expires_at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_audit::Digest;
    use sysora_telemetry::Timestamp;

    use super::{Approval, ApprovalError, MAX_APPROVAL_LIFETIME, NonceLedger};

    fn at(millis: u64) -> Timestamp {
        Timestamp::from_unix_millis(millis)
    }

    fn approval(action: &Digest, nonce: &str) -> Approval {
        Approval {
            id: "ap-1".to_owned(),
            action: *action,
            nonce: nonce.to_owned(),
            approver: "ops".to_owned(),
            granted_at: at(1_000),
            expires_at: at(61_000),
        }
    }

    const NONCE: &str = "abcdef0123456789abcdef";

    #[test]
    fn an_approval_is_valid_for_its_action_and_its_window() {
        let action = Digest::of(b"action");
        let approval = approval(&action, NONCE);
        assert_eq!(approval.check(&action, at(1_000)), Ok(()));
        assert_eq!(approval.check(&action, at(60_999)), Ok(()));
        assert_eq!(approval.check(&action, at(61_000)), Err(ApprovalError::Expired));
        assert_eq!(approval.check(&action, at(1_000_000)), Err(ApprovalError::Expired));
        assert_eq!(
            approval.check(&Digest::of(b"other"), at(2_000)),
            Err(ApprovalError::ActionMismatch)
        );
    }

    #[test]
    fn an_approval_from_the_future_is_refused_beyond_a_small_skew() {
        let action = Digest::of(b"action");
        let mut approval = approval(&action, NONCE);
        approval.granted_at = at(100_000);
        approval.expires_at = at(160_000);
        assert_eq!(approval.check(&action, at(1_000)), Err(ApprovalError::NotYetValid));
        assert_eq!(approval.check(&action, at(94_999)), Err(ApprovalError::NotYetValid));
        assert_eq!(approval.check(&action, at(95_000)), Ok(()));
    }

    #[test]
    fn malformed_approvals_are_refused() {
        let action = Digest::of(b"action");
        let mut bad = approval(&action, "short");
        assert_eq!(bad.check(&action, at(2_000)), Err(ApprovalError::BadNonce));
        bad.nonce = "has space in it 0123456789".to_owned();
        assert_eq!(bad.check(&action, at(2_000)), Err(ApprovalError::BadNonce));
        bad.nonce = "x".repeat(65);
        assert_eq!(bad.check(&action, at(2_000)), Err(ApprovalError::BadNonce));
        let mut inverted = approval(&action, NONCE);
        inverted.expires_at = inverted.granted_at;
        assert_eq!(inverted.check(&action, at(2_000)), Err(ApprovalError::Inverted));
        let mut long = approval(&action, NONCE);
        long.expires_at =
            long.granted_at.saturating_add(MAX_APPROVAL_LIFETIME + Duration::from_secs(1));
        assert_eq!(long.check(&action, at(2_000)), Err(ApprovalError::LifetimeTooLong));
    }

    #[test]
    fn an_approval_works_once() {
        let action = Digest::of(b"action");
        let mut ledger = NonceLedger::default();
        let approval = approval(&action, NONCE);
        assert_eq!(ledger.consume(&approval, &action, at(2_000)), Ok(()));
        assert!(ledger.contains(NONCE));
        assert_eq!(ledger.consume(&approval, &action, at(3_000)), Err(ApprovalError::Replayed));
        let other = self::approval(&action, "zzzzzzzzzzzzzzzzzzzzzz");
        assert_eq!(ledger.consume(&other, &action, at(3_000)), Ok(()));
        assert_eq!(ledger.len(), 2);
    }

    #[test]
    fn a_wrong_action_does_not_burn_the_nonce() {
        let action = Digest::of(b"action");
        let mut ledger = NonceLedger::default();
        let approval = approval(&action, NONCE);
        assert!(ledger.consume(&approval, &Digest::of(b"other"), at(2_000)).is_err());
        assert!(ledger.is_empty());
        assert_eq!(ledger.consume(&approval, &action, at(2_000)), Ok(()));
    }

    #[test]
    fn expired_entries_are_forgotten_and_the_ledger_is_bounded() {
        let action = Digest::of(b"action");
        let mut ledger = NonceLedger::with_capacity(2);
        for (index, nonce) in ["aaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbb"].iter().enumerate() {
            let mut entry = approval(&action, nonce);
            entry.id = index.to_string();
            ledger.consume(&entry, &action, at(2_000)).unwrap();
        }
        let third = approval(&action, "cccccccccccccccccccc");
        assert_eq!(ledger.consume(&third, &action, at(2_000)), Err(ApprovalError::LedgerFull));
        let mut later = approval(&action, "cccccccccccccccccccc");
        later.granted_at = at(100_000);
        later.expires_at = at(160_000);
        assert_eq!(ledger.consume(&later, &action, at(100_001)), Ok(()));
        assert_eq!(ledger.len(), 1);
    }

    #[test]
    fn the_ledger_survives_a_round_trip_through_json() {
        let action = Digest::of(b"action");
        let mut ledger = NonceLedger::default();
        ledger.consume(&approval(&action, NONCE), &action, at(2_000)).unwrap();
        let text = serde_json::to_string(&ledger).unwrap();
        let mut back: NonceLedger = serde_json::from_str(&text).unwrap();
        assert_eq!(back, ledger);
        assert_eq!(
            back.consume(&approval(&action, NONCE), &action, at(3_000)),
            Err(ApprovalError::Replayed)
        );
    }
}
