mod destination_policy;
mod document_extractor;
mod document_fetcher;
mod host_resolver;
mod page;
mod read_failure;
mod requested_parts;

pub use destination_policy::{DestinationPolicy, PrivateAllowance};
pub use document_extractor::{
    ContentSelection, DocumentDecoder, DocumentExtractor, DocumentKind, ExtractionRequest,
    PageDocument,
};
pub use document_fetcher::{
    DocumentExtent, DocumentFetcher, DocumentRequest, FetchedDocument, RequestCookie,
    RequestHeader, RobotsRule,
};
pub use host_resolver::HostResolver;
pub use page::{
    ExtractedParts, LinkKind, MetadataSource, PageLink, PageMetadata, PageResource, PageSignals,
    ResourceKind, Sourced, StructuredData,
};
pub use read_failure::{FailureCode, ReadFailure};
pub use requested_parts::{Part, RequestedParts};
