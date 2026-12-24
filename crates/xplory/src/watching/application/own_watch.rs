use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::watching::contract::WatchId;
use crate::watching::domain::{Watch, WatchRepository};

pub(super) async fn own_watch(
    watches: &dyn WatchRepository,
    caller: &Caller,
    id: &WatchId,
) -> Result<Watch> {
    watches
        .find(id)
        .await?
        .filter(|watch| {
            watch.removed_at().is_none()
                && (watch.owner() == caller.key_id() || caller.can(Capability::Admin))
        })
        .ok_or_else(|| DomainError::not_found("watch", id))
}
