use std::sync::Arc;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{Clock, DomainError, Listed, Result};
use crate::watching::contract::{CheckId, WatchId};
use crate::watching::domain::{PauseReason, WatchRepository};

use super::own_watch::own_watch;
use super::watch_dto::{WatchCheckDto, WatchDto, WatchState};

const MAX_CHECKS_PER_PAGE: usize = 200;
const DEFAULT_CHECKS_PER_PAGE: usize = 50;

pub struct GetWatch {
    pub(super) watches: Arc<dyn WatchRepository>,
}

pub struct ListWatches {
    pub(super) watches: Arc<dyn WatchRepository>,
}

pub struct ListWatchChecks {
    pub(super) watches: Arc<dyn WatchRepository>,
}

pub struct SetWatchState {
    pub(super) watches: Arc<dyn WatchRepository>,
    pub(super) clock: Arc<dyn Clock>,
}

pub struct RemoveWatch {
    pub(super) watches: Arc<dyn WatchRepository>,
    pub(super) clock: Arc<dyn Clock>,
}

impl GetWatch {
    pub async fn execute(&self, caller: Caller, id: WatchId) -> Result<WatchDto> {
        caller.require(Capability::Saved)?;
        let watch = own_watch(&*self.watches, &caller, &id).await?;
        Ok(WatchDto::from(&watch))
    }
}

impl ListWatches {
    pub async fn execute(&self, caller: Caller, should_list_all: bool) -> Result<Vec<WatchDto>> {
        caller.require(Capability::Saved)?;
        if should_list_all {
            caller.require(Capability::Admin)?;
        }
        let owner = (!should_list_all).then(|| caller.key_id());
        let watches = self.watches.list(owner).await?;
        Ok(watches.iter().map(WatchDto::from).collect())
    }
}

impl ListWatchChecks {
    pub async fn execute(
        &self,
        caller: Caller,
        id: WatchId,
        cursor: Option<String>,
        limit: Option<usize>,
    ) -> Result<Listed<WatchCheckDto>> {
        caller.require(Capability::Saved)?;
        let limit = limit.unwrap_or(DEFAULT_CHECKS_PER_PAGE);
        if !(1..=MAX_CHECKS_PER_PAGE).contains(&limit) {
            return Err(DomainError::validation(
                "limit",
                format!("must be between 1 and {MAX_CHECKS_PER_PAGE}"),
            ));
        }
        let before = cursor
            .map(|cursor| {
                cursor
                    .parse::<CheckId>()
                    .map_err(|_| DomainError::validation("cursor", "is not a cursor of this list"))
            })
            .transpose()?;
        own_watch(&*self.watches, &caller, &id).await?;
        let mut checks = self.watches.checks(&id, before, limit + 1).await?;
        let has_more = checks.len() > limit;
        checks.truncate(limit);
        let next_cursor = checks
            .last()
            .filter(|_| has_more)
            .map(|check| check.id.to_string());
        Ok(Listed {
            items: checks.iter().map(WatchCheckDto::from).collect(),
            next_cursor,
        })
    }
}

impl SetWatchState {
    pub async fn execute(
        &self,
        caller: Caller,
        id: WatchId,
        state: WatchState,
    ) -> Result<WatchDto> {
        caller.require(Capability::Saved)?;
        let mut watch = own_watch(&*self.watches, &caller, &id).await?;
        match state {
            WatchState::Active => watch.resume(&*self.clock)?,
            WatchState::Paused => watch.pause(&PauseReason::Asked, &*self.clock)?,
        }
        self.watches.save(&mut watch).await?;
        Ok(WatchDto::from(&watch))
    }
}

impl RemoveWatch {
    pub async fn execute(&self, caller: Caller, id: WatchId) -> Result<()> {
        caller.require(Capability::Saved)?;
        let mut watch = own_watch(&*self.watches, &caller, &id).await?;
        watch.remove(&*self.clock)?;
        self.watches.save(&mut watch).await
    }
}
