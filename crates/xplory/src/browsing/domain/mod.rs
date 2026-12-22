mod browser_engine;
mod destination_guard;
mod profile;
mod scoped_headers;

pub use browser_engine::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserCookie, BrowserEngine, BrowserPage,
    Landing, PageExchange, PageOptions,
};
pub use destination_guard::DestinationGuard;
pub use profile::{ProfileName, ProfileStore};
pub use scoped_headers::ScopedHeaders;
