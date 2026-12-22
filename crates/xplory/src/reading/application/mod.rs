mod admit_destination;
mod describe_ways;
mod expire_reads;
mod get_read;
mod read_dto;
mod read_page;
mod read_settings;

#[cfg(test)]
mod read_page_tests;

use std::sync::Arc;
use std::time::Duration;

pub use admit_destination::AdmitDestination;
pub use describe_ways::{DescribeWays, ReadWayDto};
pub use expire_reads::ExpireReads;
pub use get_read::{GetRead, GetReadQuery, ListReads, ListReadsQuery};
pub use read_dto::{FailureDto, ReadContentDto, ReadDto, ResponseDto, ScreenshotDto, TraceStepDto};
pub use read_page::{
    FieldRuleSpec, FieldSpec, LimitOptions, PageOptions, ReadPage, ReadPageCommand, ReadPageDeps,
    ReadPageRequest, RequestOptions, SelectOptions, Selectors,
};
pub use read_settings::ReadSettings;

pub struct ReadingApplication {
    pub read_page: ReadPage,
    pub get_read: GetRead,
    pub list_reads: ListReads,
    pub expire_reads: ExpireReads,
    pub describe_ways: DescribeWays,
}

impl ReadingApplication {
    pub fn new(deps: ReadPageDeps, retention: Duration) -> Self {
        Self {
            get_read: GetRead::new(Arc::clone(&deps.records), Arc::clone(&deps.bodies)),
            list_reads: ListReads::new(Arc::clone(&deps.records), deps.settings.history_page_size),
            expire_reads: ExpireReads::new(
                Arc::clone(&deps.records),
                Arc::clone(&deps.bodies),
                Arc::clone(&deps.clock),
                retention,
            ),
            describe_ways: DescribeWays::new(
                Arc::clone(&deps.renderer),
                deps.site_resolvers.iter().map(Arc::clone).collect(),
                deps.settings.clone(),
            ),
            read_page: ReadPage::new(deps),
        }
    }
}
