mod browser_engine;
mod destination_guard;
mod profile;

pub use browser_engine::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserCookie, BrowserEngine, BrowserPage,
    PageExchange, PageOptions,
};
pub use destination_guard::DestinationGuard;
pub use profile::{ProfileName, ProfileStore};
