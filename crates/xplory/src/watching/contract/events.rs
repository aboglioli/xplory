use chrono::{DateTime, Utc};
use eventuary::domain_event;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::KeyId;

use super::watch_id::{CheckId, WatchId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchCreated {
    pub watch_id: WatchId,
    pub owner: KeyId,
    pub name: String,
    pub address: String,
    pub request: Value,
    pub condition: Value,
    pub every_minutes: u32,
    pub notify: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchChecked {
    pub watch_id: WatchId,
    pub check_id: CheckId,
    pub read_id: Option<String>,
    pub verdict: String,
    pub observation: Value,
    pub is_notice_due: bool,
    pub checked_at: DateTime<Utc>,
    pub next_check_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchCheckFailed {
    pub watch_id: WatchId,
    pub check_id: CheckId,
    pub read_id: Option<String>,
    pub detail: String,
    pub is_notice_due: bool,
    pub checked_at: DateTime<Utc>,
    pub next_check_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchNoticeSent {
    pub watch_id: WatchId,
    pub check_id: CheckId,
    pub notify: Vec<String>,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchPaused {
    pub watch_id: WatchId,
    pub reason: String,
    pub paused_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchResumed {
    pub watch_id: WatchId,
    pub resumed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchRemoved {
    pub watch_id: WatchId,
    pub removed_at: DateTime<Utc>,
}

domain_event!(WatchCreated, "/watching", "watch.created", key = watch_id);
domain_event!(WatchChecked, "/watching", "watch.checked", key = watch_id);
domain_event!(
    WatchCheckFailed,
    "/watching",
    "watch.check_failed",
    key = watch_id
);
domain_event!(
    WatchNoticeSent,
    "/watching",
    "watch.notice_sent",
    key = watch_id
);
domain_event!(WatchPaused, "/watching", "watch.paused", key = watch_id);
domain_event!(WatchResumed, "/watching", "watch.resumed", key = watch_id);
domain_event!(WatchRemoved, "/watching", "watch.removed", key = watch_id);
