#[cfg(feature = "browser")]
mod body_shares;
mod browser_engine;
mod destination_guard;
mod profile;
mod scoped_headers;

#[cfg(feature = "browser")]
pub(crate) use body_shares::BodyShares;
pub use browser_engine::{
    BrowseFailure, BrowseFailureKind, BrowseResult, BrowserCookie, BrowserEngine, BrowserPage,
    Landing, PageExchange, PageOptions,
};
pub use destination_guard::DestinationGuard;
pub use profile::{ProfileName, ProfileStore};
pub use scoped_headers::ScopedHeaders;
