mod admit_destination;
mod content_archive;
mod crawl_site;
mod describe_limits;
mod describe_ways;
mod encoded_size;
mod expire_reads;
mod facade;
mod field_rules_parser;
mod get_attachment;
mod get_read;
mod network_selection;
mod read_dto;
mod read_open_page;
mod read_page;
mod read_page_command;
mod read_pages;
mod read_settings;
mod selection;
mod stored_answer;

#[cfg(test)]
mod read_page_tests;

use std::sync::Arc;
use std::time::Duration;

pub use admit_destination::AdmitDestination;
pub use crawl_site::{FollowOptions, FollowStop, FollowedDto};
pub use describe_limits::DescribeLimits;
pub use describe_ways::{DescribeWays, ReadWayDto};
pub use expire_reads::ExpireReads;
pub use get_attachment::{AttachmentDto, AttachmentKind, GetAttachment, GetAttachmentQuery};
pub use get_read::{GetRead, GetReadQuery, ListReads, ListReadsQuery, SnapshotQuery};
pub use read_open_page::ReadOpenPage;
pub use read_page::{ReadPage, ReadPageDeps};
pub use read_page_command::ReadPageCommand;
pub use read_pages::{
    BatchLimits, BatchReadDto, BatchReadRequest, ReadBatchDto, ReadDefaults, ReadPages,
    ReadPagesRequest,
};
pub use read_settings::ReadSettings;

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
            Arc::clone(&deps.inspector),
            Arc::clone(&deps.picker),
            deps.settings.clone(),
        );
        let describe_ways = DescribeWays::new(
            deps.sources.clone(),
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
