use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::client::{Client, IncidentQuery};
use crate::error::SdkError;
use crate::model::Incident;
use crate::query::check_cursor;

const SLICE: Duration = Duration::from_millis(50);
const FROM_BEGINNING: &str = "0..";
const FROM_HEAD: &str = "head";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowStart {
    Head,
    Beginning,
    Cursor(String),
}

#[derive(Debug)]
pub struct Follower {
    client: Client,
    query: IncidentQuery,
    cursor: String,
    last_poll: Option<Instant>,
}

impl Follower {
    pub(crate) fn new(client: Client, query: IncidentQuery, start: FollowStart) -> Self {
        let cursor = match start {
            FollowStart::Head => FROM_HEAD.to_owned(),
            FollowStart::Beginning => FROM_BEGINNING.to_owned(),
            FollowStart::Cursor(cursor) => cursor,
        };
        Self { client, query, cursor, last_poll: None }
    }

    #[must_use]
    pub fn cursor(&self) -> &str {
        &self.cursor
    }

    #[must_use]
    pub fn interval(&self) -> Duration {
        self.client.limits().follow_interval
    }

    fn wait(&self, stop: &AtomicBool) -> bool {
        let Some(last) = self.last_poll else {
            return !stop.load(Ordering::SeqCst);
        };
        let due = last + self.interval();
        loop {
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            let left = due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            thread::sleep(left.min(SLICE));
        }
    }

    pub fn poll(&mut self, stop: &AtomicBool) -> Result<Option<Vec<Incident>>, SdkError> {
        if !self.wait(stop) {
            return Ok(None);
        }
        self.last_poll = Some(Instant::now());
        let mut collected = Vec::new();
        let page_size = usize::try_from(self.client.limits().page_size).unwrap_or(usize::MAX);
        let budget = self.client.limits().max_items;
        loop {
            let page = self.client.feed(&self.query, &self.cursor)?;
            let next = page.next.ok_or_else(|| {
                SdkError::Protocol("the Hub sent no cursor for the change feed".to_owned())
            })?;
            check_cursor(&next)?;
            let received = page.incidents.len();
            self.cursor = next;
            collected.extend(page.incidents);
            if received < page_size || collected.len() >= budget {
                return Ok(Some(collected));
            }
        }
    }
}
