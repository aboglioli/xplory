mod check_watches;
mod create_watch;
mod manage_watch;
mod notices;
mod own_watch;
mod watch_dto;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use check_watches::CheckWatches;
pub use create_watch::{CreateWatch, CreateWatchCommand, CreatedWatch, MAX_WATCHES_PER_KEY};
pub use manage_watch::{GetWatch, ListWatchChecks, ListWatches, RemoveWatch, SetWatchState};
pub use notices::Notices;
pub use watch_dto::{CheckResultDto, WatchCheckDto, WatchDto, WatchState, WatchedProgramDto};

use crate::kernel::{Clock, IdGenerator};
use crate::watching::domain::{
    ChangeNotifier, WatchOwnerDirectory, WatchRepository, WatchedSourceReader,
};

pub struct WatchingApplicationDeps {
    pub watches: Arc<dyn WatchRepository>,
    pub sources: Arc<dyn WatchedSourceReader>,
    pub owners: Arc<dyn WatchOwnerDirectory>,
    pub notifiers: Vec<Arc<dyn ChangeNotifier>>,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
}

pub struct WatchingApplication {
    pub create_watch: CreateWatch,
    pub get_watch: GetWatch,
    pub list_watches: ListWatches,
    pub list_checks: ListWatchChecks,
    pub set_watch_state: SetWatchState,
    pub remove_watch: RemoveWatch,
    pub check_watches: CheckWatches,
    pub notices: Arc<Notices>,
}

impl WatchingApplication {
    pub fn new(deps: WatchingApplicationDeps) -> Self {
        let notices = Arc::new(Notices::new(deps.notifiers));
        Self {
            create_watch: CreateWatch {
                watches: Arc::clone(&deps.watches),
                sources: Arc::clone(&deps.sources),
                notices: Arc::clone(&notices),
                ids: Arc::clone(&deps.ids),
                clock: Arc::clone(&deps.clock),
            },
            get_watch: GetWatch {
                watches: Arc::clone(&deps.watches),
            },
            list_watches: ListWatches {
                watches: Arc::clone(&deps.watches),
            },
            list_checks: ListWatchChecks {
                watches: Arc::clone(&deps.watches),
            },
            set_watch_state: SetWatchState {
                watches: Arc::clone(&deps.watches),
                clock: Arc::clone(&deps.clock),
            },
            remove_watch: RemoveWatch {
                watches: Arc::clone(&deps.watches),
                clock: Arc::clone(&deps.clock),
            },
            check_watches: CheckWatches {
                watches: deps.watches,
                sources: deps.sources,
                owners: deps.owners,
                notices: Arc::clone(&notices),
                ids: deps.ids,
                clock: deps.clock,
            },
            notices,
        }
    }
}
