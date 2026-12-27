use std::sync::Arc;

use serde_json::Value;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};
use crate::watching::domain::{
    CheckInterval, DestinationName, Watch, WatchCondition, WatchPlan, WatchRepository,
    WatchedPageReader,
};

use super::notices::Notices;
use super::watch_dto::WatchDto;

const MAX_WATCHES_PER_KEY: usize = 200;

#[derive(Debug, Clone)]
pub struct CreateWatchCommand {
    pub caller: Caller,
    pub name: Option<String>,
    pub url: String,
    pub read: Value,
    pub condition: WatchCondition,
    pub every_minutes: u32,
    pub notify: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreatedWatch {
    pub watch: WatchDto,
    pub cost: u64,
}

pub struct CreateWatch {
    pub(super) watches: Arc<dyn WatchRepository>,
    pub(super) pages: Arc<dyn WatchedPageReader>,
    pub(super) notices: Arc<Notices>,
    pub(super) ids: Arc<dyn IdGenerator>,
    pub(super) clock: Arc<dyn Clock>,
}

impl CreateWatch {
    pub async fn execute(&self, command: CreateWatchCommand) -> Result<CreatedWatch> {
        let caller = command.caller;
        caller.require(Capability::Saved)?;
        let notify = command
            .notify
            .iter()
            .map(|name| DestinationName::new(name))
            .collect::<Result<Vec<_>>>()?;
        self.notices.require_known(&notify)?;
        if self.watches.list(Some(caller.key_id())).await?.len() >= MAX_WATCHES_PER_KEY {
            return Err(DomainError::conflict(format!(
                "this key already has {MAX_WATCHES_PER_KEY} watches; remove one first"
            )));
        }
        let mut watch = Watch::create(
            caller.key_id(),
            WatchPlan {
                name: command.name.unwrap_or_else(|| {
                    let named: String = command.url.chars().take(120).collect();
                    named
                }),
                address: command.url,
                request: command.read,
                condition: command.condition,
                every: CheckInterval::new(command.every_minutes)?,
                notify,
            },
            &*self.ids,
            &*self.clock,
        )?;
        let seen = self
            .pages
            .observe(&caller, &watch.plan().request)
            .await
            .map_err(|error| error.within("read"))?;
        let observation = seen.outcome.map_err(|detail| {
            DomainError::validation(
                "url",
                format!("could not be read, so it cannot be watched: {detail}"),
            )
        })?;
        if watch.plan().condition.needs_a_number() && observation.number().is_none() {
            return Err(DomainError::validation(
                "condition",
                format!(
                    "compares a number, and the read found none in: {}",
                    observation.summary()
                ),
            ));
        }
        watch.record_observation(observation, seen.read_id, &*self.ids, &*self.clock)?;
        self.watches.save(&mut watch).await?;
        Ok(CreatedWatch {
            watch: WatchDto::from(&watch),
            cost: seen.cost,
        })
    }
}
