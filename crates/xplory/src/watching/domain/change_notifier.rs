use std::fmt;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};
use crate::watching::contract::{CheckId, WatchId};

#[async_trait]
pub trait ChangeNotifier: Send + Sync {
    fn destinations(&self) -> Vec<DestinationName>;
    async fn notify(&self, destination: &DestinationName, notice: &ChangeNotice) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DestinationName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    ConditionMet,
    CannotBeRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueNotice {
    pub check_id: CheckId,
    pub kind: NoticeKind,
    pub before: Option<String>,
    pub now: String,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeNotice {
    pub watch_id: WatchId,
    pub watch_name: String,
    pub address: Option<String>,
    pub due: DueNotice,
}

impl DestinationName {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = (1..=64).contains(&text.len())
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            });
        if !is_valid {
            return Err(DomainError::validation(
                "notify",
                "names destinations with 1 to 64 lowercase letters, digits, dashes or underscores",
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DestinationName {
    type Error = DomainError;

    fn try_from(text: String) -> Result<Self> {
        Self::new(&text)
    }
}

impl From<DestinationName> for String {
    fn from(name: DestinationName) -> Self {
        name.0
    }
}

impl fmt::Display for DestinationName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl NoticeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ConditionMet => "condition_met",
            Self::CannotBeRead => "cannot_be_read",
        }
    }
}

impl ChangeNotice {
    pub fn title(&self) -> String {
        match self.due.kind {
            NoticeKind::ConditionMet => self.watch_name.clone(),
            NoticeKind::CannotBeRead => format!("{} cannot be read", self.watch_name),
        }
    }

    pub fn text(&self) -> String {
        match (&self.due.before, self.due.kind) {
            (Some(before), NoticeKind::ConditionMet) => {
                format!("Now: {}\nBefore: {before}", self.due.now)
            }
            _ => self.due.now.clone(),
        }
    }
}
