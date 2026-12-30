use std::sync::Arc;

use futures::StreamExt;
use futures::stream;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{Clock, DomainError, ErrorCode, IdGenerator, Result};
use crate::watching::contract::WatchId;
use crate::watching::domain::{
    OwnerStanding, Watch, WatchOwnerDirectory, WatchRepository, WatchedSourceReader,
};

use super::notices::Notices;
use super::own_watch::own_watch;
use super::watch_dto::WatchDto;

const WATCHES_PER_ROUND: usize = 50;
const CHECKS_AT_ONCE: usize = 4;

pub struct CheckWatches {
    pub(super) watches: Arc<dyn WatchRepository>,
    pub(super) sources: Arc<dyn WatchedSourceReader>,
    pub(super) owners: Arc<dyn WatchOwnerDirectory>,
    pub(super) notices: Arc<Notices>,
    pub(super) ids: Arc<dyn IdGenerator>,
    pub(super) clock: Arc<dyn Clock>,
}

impl CheckWatches {
    pub async fn check_due(&self) -> Result<usize> {
        let due = self
            .watches
            .due(self.clock.now(), WATCHES_PER_ROUND)
            .await?;
        let checked = stream::iter(due)
            .map(|watch| async move {
                let id = watch.id();
                if let Err(error) = self.check_for_owner(watch).await {
                    tracing::warn!(watch = %id, %error, "a watch could not be checked");
                }
            })
            .buffer_unordered(CHECKS_AT_ONCE)
            .count()
            .await;
        self.deliver_due_notices().await?;
        Ok(checked)
    }

    pub async fn check_now(&self, caller: Caller, id: WatchId) -> Result<(WatchDto, u64)> {
        caller.require(Capability::Saved)?;
        let mut watch = own_watch(&*self.watches, &caller, &id).await?;
        let cost = self.check(&mut watch, &caller).await?;
        self.watches.save(&mut watch).await?;
        self.deliver(&mut watch).await?;
        Ok((WatchDto::from(&watch), cost))
    }

    async fn check_for_owner(&self, mut watch: Watch) -> Result<()> {
        match self.owners.caller(watch.owner()).await? {
            OwnerStanding::Active(caller) => {
                self.check(&mut watch, &caller).await?;
            }
            OwnerStanding::OverBudget => {
                let detail = "the daily budget of its key is spent".to_owned();
                watch.record_failure(detail, None, &*self.ids, &*self.clock)?;
            }
            OwnerStanding::Gone => watch.pause("its key was revoked or expired", &*self.clock)?,
        }
        self.watches.save(&mut watch).await
    }

    async fn check(&self, watch: &mut Watch, caller: &Caller) -> Result<u64> {
        let source = &watch.plan().source;
        let seen = match self.sources.ask(caller, source).await {
            Ok(answer) => source.observation_in(answer),
            Err(error) => {
                let is_refused =
                    matches!(error.code(), ErrorCode::Validation | ErrorCode::Forbidden);
                if is_refused {
                    watch.pause(&format!("its read is refused: {error}"), &*self.clock)?;
                } else {
                    watch.record_failure(error.to_string(), None, &*self.ids, &*self.clock)?;
                }
                return Ok(0);
            }
        };
        match seen.outcome {
            Ok(observation) => {
                watch.record_observation(observation, seen.read_id, &*self.ids, &*self.clock)?;
            }
            Err(detail) => {
                watch.record_failure(detail, seen.read_id, &*self.ids, &*self.clock)?;
            }
        }
        Ok(seen.cost)
    }

    async fn deliver_due_notices(&self) -> Result<()> {
        for mut watch in self.watches.with_a_due_notice(WATCHES_PER_ROUND).await? {
            if let Err(error) = self.deliver(&mut watch).await {
                tracing::warn!(watch = %watch.id(), %error, "a notice stays pending");
            }
        }
        Ok(())
    }

    async fn deliver(&self, watch: &mut Watch) -> Result<()> {
        let Some(notice) = watch.notice() else {
            return Ok(());
        };
        if self
            .notices
            .deliver(&watch.plan().notify, &notice)
            .await
            .is_err()
        {
            return Ok(());
        }
        let mut current = self
            .watches
            .find(&watch.id())
            .await?
            .ok_or_else(|| DomainError::not_found("watch", watch.id()))?;
        current.record_notice_sent(notice.due.check_id, &*self.clock)?;
        self.watches.save(&mut current).await?;
        *watch = current;
        Ok(())
    }
}
