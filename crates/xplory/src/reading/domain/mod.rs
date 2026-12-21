mod destination_policy;
mod document_fetcher;
mod host_resolver;
mod read_failure;

pub use destination_policy::{DestinationPolicy, PrivateAllowance};
pub use document_fetcher::{
    DocumentExtent, DocumentFetcher, DocumentRequest, FetchedDocument, RequestCookie,
    RequestHeader, RobotsRule,
};
pub use host_resolver::HostResolver;
pub use read_failure::{FailureCode, ReadFailure};
