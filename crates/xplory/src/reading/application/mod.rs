mod admit_destination;
mod asked;
mod content_archive;
mod crawl_site;
mod describe_limits;
mod describe_ways;
mod encoded_size;
mod expire_reads;
mod field_spec;
mod get_attachment;
mod get_read;
mod network_selection;
mod read_dto;
mod read_open_page;
mod read_page;
mod read_pages;
mod read_request;
mod read_settings;
mod select_options;
mod selection;

#[cfg(test)]
mod read_page_tests;

use std::sync::Arc;
use std::time::Duration;

pub use admit_destination::AdmitDestination;
pub use asked::{Asked, AskedWith, given_group, group};
pub use crawl_site::{FollowOptions, FollowStop, FollowedDto};
pub use describe_limits::DescribeLimits;
pub use describe_ways::{DescribeWays, ReadWayDto};
pub use expire_reads::ExpireReads;
pub use field_spec::{FieldKind, FieldRuleSpec, FieldSpec};
pub use get_attachment::{AttachmentDto, AttachmentKind, GetAttachment, GetAttachmentQuery};
pub use get_read::{GetRead, GetReadQuery, ListReads, ListReadsQuery, SnapshotQuery};
pub use read_dto::{
    AssetDto, AssetKindDto, DataDto, ExchangeDto, FailureCodeDto, FailureDto, FieldErrorDto,
    FileDto, HeaderDto, HttpDto, LinkDto, LinkKindDto, MatchesDto, MetadataDto, NetworkDto,
    PartDto, ReadContentDto, ReadDto, ReadNoteCode, ReadNoteDto, ScreenshotDto, ShortfallDto,
    SnapshotPart, StepOutcomeDto, StepReasonDto, TraceStepDto,
};
pub use read_open_page::{OpenPageDto, ReadOpenPage, ReadOpenPageCommand};
pub use read_page::{ReadPage, ReadPageDeps};
pub use read_pages::{
    BatchLimits, BatchReadDto, BatchReadRequest, ReadBatchDto, ReadDefaults, ReadPages,
    ReadPagesRequest,
};
pub use read_request::{
    LimitOptions, PageOptions, ReadPageCommand, ReadPageRequest, RequestOptions,
};
pub use read_settings::ReadSettings;
pub use select_options::{
    HtmlOptions, MatchesOptions, NetworkBodyOptions, NetworkOptions, NetworkRuleOptions, QuerySpec,
    ScopeOptions, ScreenshotOptions, SelectOptions, TextOptions,
};

pub struct ReadingApplication {
    pub read_page: Arc<ReadPage>,
    pub read_pages: ReadPages,
    pub read_open_page: ReadOpenPage,
    pub get_read: GetRead,
    pub get_attachment: GetAttachment,
    pub list_reads: ListReads,
    pub expire_reads: ExpireReads,
    pub describe_ways: DescribeWays,
    pub describe_limits: DescribeLimits,
}

impl ReadingApplication {
    pub fn new(deps: ReadPageDeps, retention: Duration) -> Self {
        let records = Arc::clone(&deps.records);
        let bodies = Arc::clone(&deps.bodies);
        let clock = Arc::clone(&deps.clock);
        let history_page_size = deps.settings.history_page_size;
        let read_open_page = ReadOpenPage::new(
            Arc::clone(&deps.open_pages),
            Arc::clone(&deps.extractor),
            Arc::clone(&deps.picker),
            deps.settings.clone(),
        );
        let describe_ways = DescribeWays::new(
            Arc::clone(&deps.renderer),
            deps.site_resolvers.iter().map(Arc::clone).collect(),
            deps.settings.clone(),
        );
        let max_batch_bytes = deps.settings.max_batch_bytes;
        let describe_limits = DescribeLimits::new(deps.settings.clone());
        let read_page = Arc::new(ReadPage::new(deps));
        Self {
            get_read: GetRead::new(
                Arc::clone(&records),
                Arc::clone(&bodies),
                Arc::clone(&clock),
            ),
            get_attachment: GetAttachment::new(
                Arc::clone(&records),
                Arc::clone(&bodies),
                Arc::clone(&clock),
            ),
            list_reads: ListReads::new(Arc::clone(&records), history_page_size),
            expire_reads: ExpireReads::new(records, bodies, clock, retention),
            describe_ways,
            describe_limits,
            read_open_page,
            read_pages: ReadPages::new(Arc::clone(&read_page), max_batch_bytes),
            read_page,
        }
    }
}
