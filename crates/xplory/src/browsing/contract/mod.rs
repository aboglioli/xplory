mod browse_failure;
mod facade;
mod network_filter;
mod page_action;
mod selector_syntax;

pub use browse_failure::{BrowseFailure, BrowseFailureKind, BrowseResult, RenderFailure};
pub use facade::{
    AccessibleNode, BrowserTrafficDto, BrowsingFacade, OpenedSessionDto, PageExchangeDto,
    RenderPageCommand, RenderedPageDto, RunSessionCommand, SessionDto, SessionRunDto, SessionStep,
    SessionStepCommand, SessionStepDto, SessionView, SessionViewDto,
};
pub use network_filter::NetworkFilter;
pub use page_action::{BlockedResource, MAX_ACTIONS, PageAction, Viewport};
pub(crate) use page_action::{REDACTED, check_filled, check_selector, selector_parts};
