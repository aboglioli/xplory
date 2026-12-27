mod browsing_settings;
mod facade;
mod kept_text;
mod page_pool;
mod profiles;
mod render_page;
mod sessions;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use browsing_settings::BrowsingSettings;
pub use page_pool::PagePool;
pub use profiles::{ImportProfile, ImportProfileCommand, ListProfiles, RemoveProfile};
pub use render_page::RenderPage;
pub use sessions::{
    CloseIdleSessions, CloseSession, ListSessions, OpenSession, RunSessionStep, RunSessionSteps,
    SessionRegistry,
};

use crate::access::contract::Budget;
use crate::browsing::domain::{BrowserEngine, DestinationGuard, ProfileStore};
use crate::kernel::{Clock, IdGenerator};

pub struct BrowsingApplicationDeps {
    pub engine: Arc<dyn BrowserEngine>,
    pub profiles: Arc<dyn ProfileStore>,
    pub guard: Arc<dyn DestinationGuard>,
    pub budget: Budget,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
    pub settings: BrowsingSettings,
}

pub struct BrowsingApplication {
    pub render_page: RenderPage,
    pub open_session: OpenSession,
    pub run_session_step: Arc<RunSessionStep>,
    pub run_session_steps: RunSessionSteps,
    pub close_session: CloseSession,
    pub list_sessions: ListSessions,
    pub close_idle_sessions: CloseIdleSessions,
    pub import_profile: ImportProfile,
    pub list_profiles: ListProfiles,
    pub remove_profile: RemoveProfile,
}

impl BrowsingApplication {
    pub fn new(deps: BrowsingApplicationDeps) -> Self {
        let pool = Arc::new(PagePool::new(
            deps.engine,
            Arc::clone(&deps.profiles),
            deps.settings.max_pages,
        ));
        let registry = Arc::new(SessionRegistry::new(
            Arc::clone(&pool),
            Arc::clone(&deps.guard),
            deps.ids,
            deps.clock,
            deps.settings.clone(),
        ));
        let run_session_step = Arc::new(RunSessionStep::new(Arc::clone(&registry)));
        Self {
            run_session_steps: RunSessionSteps::new(Arc::clone(&run_session_step)),
            run_session_step,
            render_page: RenderPage::new(pool, deps.guard, deps.settings),
            open_session: OpenSession::new(Arc::clone(&registry), deps.budget),
            close_session: CloseSession::new(Arc::clone(&registry)),
            list_sessions: ListSessions::new(Arc::clone(&registry)),
            close_idle_sessions: CloseIdleSessions::new(registry),
            import_profile: ImportProfile::new(Arc::clone(&deps.profiles)),
            list_profiles: ListProfiles::new(Arc::clone(&deps.profiles)),
            remove_profile: RemoveProfile::new(deps.profiles),
        }
    }
}
