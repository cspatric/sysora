#![doc = include_str!("../README.md")]

mod client;
mod connect;
mod error;
mod follow;
mod limits;
mod model;
mod query;
mod wire;

pub use client::{Client, IncidentQuery};
pub use connect::Target;
pub use error::SdkError;
pub use follow::{FollowStart, Follower};
pub use limits::{
    HARD_MAX_BODY_BYTES, HARD_MAX_FOLLOW_INTERVAL, HARD_MAX_HEAD_BYTES, HARD_MAX_ITEMS,
    HARD_MAX_PAGE, HARD_MAX_TIMEOUT, Limits, MIN_FOLLOW_INTERVAL,
};
pub use model::{
    CaseDocument, CaseFile, Evidence, Host, HostPage, HostStatus, HubStatus, Hypothesis, Incident,
    IncidentBody, IncidentPage, IncidentRecord, IncidentState, Listing, Member, ProbeLog,
    SpoolReport, StatusSummary,
};
pub use sysora_transport::Identity;
