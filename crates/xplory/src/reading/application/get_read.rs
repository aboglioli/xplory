use std::str::FromStr;
use std::sync::Arc;

use serde::Deserialize;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{Clock, DomainError, Listed, Result};
use crate::reading::contract::{ReadDto, ReadId, SnapshotPart};
use crate::reading::domain::{
    BodyStore, ReadOutcome, ReadRecordQuery, ReadRecordRepository, TextWindow,
};

use super::content_archive::ContentArchive;

const MAX_PAGE_SIZE: usize = 200;

#[derive(Debug, Clone)]
pub struct GetReadQuery {
    pub caller: Caller,
    pub read_id: String,
    pub snapshot: SnapshotQuery,
}

#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SnapshotQuery {
    /// The part to read on, from what `limits.snapshot_chars` kept. Without it, the original answer.
    #[cfg_attr(feature = "openapi", param(inline))]
    pub part: Option<SnapshotPart>,
    /// Where the slice starts, in characters: the `next_offset` of the slice before. 0 without it. Needs `part`.
    pub offset: Option<usize>,
    /// The most characters to answer; without it, all that was kept. Needs `part`.
    #[cfg_attr(feature = "openapi", param(minimum = 1))]
    pub max_chars: Option<usize>,
}

impl SnapshotQuery {
    fn window(self) -> Result<Option<(SnapshotPart, TextWindow)>> {
        let Some(part) = self.part else {
            if self.offset.is_some() || self.max_chars.is_some() {
                return Err(DomainError::validation(
                    "part",
                    "is required to page through a snapshot",
                ));
            }
            return Ok(None);
        };
        let window = TextWindow::new(
            "max_chars",
            self.offset.unwrap_or_default(),
            self.max_chars.unwrap_or(usize::MAX),
        )?;
        Ok(Some((part, window)))
    }
}

#[derive(Debug, Clone)]
pub struct ListReadsQuery {
    pub caller: Caller,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub should_include_every_key: bool,
}

pub struct GetRead {
    records: Arc<dyn ReadRecordRepository>,
    archive: ContentArchive,
}

pub struct ListReads {
    records: Arc<dyn ReadRecordRepository>,
    page_size: usize,
}

impl GetRead {
    pub fn new(
        records: Arc<dyn ReadRecordRepository>,
        bodies: Arc<dyn BodyStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            records,
            archive: ContentArchive::new(bodies, clock),
        }
    }

    pub async fn execute(&self, query: GetReadQuery) -> Result<ReadDto> {
        query.caller.require(Capability::Read)?;
        let id = ReadId::from_str(&query.read_id)
            .map_err(|_| DomainError::validation("id", "is not a read id"))?;
        let record = self
            .records
            .find(&id)
            .await?
            .filter(|record| {
                record.is_readable_by(query.caller.key_id(), query.caller.can(Capability::Admin))
            })
            .ok_or_else(|| DomainError::not_found("read", id))?;
        let window = query.snapshot.window()?;
        let answer = match record.content() {
            Some(stored) => Some(self.archive.open(stored).await?),
            None => None,
        };
        let answer = match window {
            Some((part, window)) => Some(
                answer
                    .and_then(|answer| answer.snapshot(part, window))
                    .ok_or_else(|| {
                        DomainError::validation(
                            "part",
                            "this read did not retain a snapshot of that part",
                        )
                    })?,
            ),
            None => answer,
        };
        let read = ReadDto::new(&record, answer);
        let ReadOutcome::ServedFromCache { source, .. } = record.outcome() else {
            return Ok(read);
        };
        Ok(match self.records.find(source).await? {
            Some(source) => read.served_from(&source),
            None => read,
        })
    }
}

impl ListReads {
    pub fn new(records: Arc<dyn ReadRecordRepository>, page_size: usize) -> Self {
        Self { records, page_size }
    }

    pub async fn execute(&self, query: ListReadsQuery) -> Result<Listed<ReadDto>> {
        query.caller.require(Capability::Read)?;
        if query.should_include_every_key {
            query.caller.require(Capability::Admin)?;
        }
        let limit = query.limit.unwrap_or(self.page_size);
        if !(1..=MAX_PAGE_SIZE).contains(&limit) {
            return Err(DomainError::validation(
                "limit",
                format!("must be between 1 and {MAX_PAGE_SIZE}"),
            ));
        }
        let before = query
            .cursor
            .as_deref()
            .map(|text| {
                ReadId::from_str(text)
                    .map_err(|_| DomainError::validation("cursor", "is not a cursor of this list"))
            })
            .transpose()?;
        let mut records = self
            .records
            .search(&ReadRecordQuery {
                key_id: (!query.should_include_every_key).then(|| query.caller.key_id()),
                before,
                limit: limit + 1,
            })
            .await?;
        let has_more = records.len() > limit;
        records.truncate(limit);
        let next_cursor = has_more
            .then(|| records.last().map(|record| record.id().to_string()))
            .flatten();
        Ok(Listed::page(
            records
                .iter()
                .map(|record| ReadDto::new(record, None))
                .collect(),
            next_cursor,
        ))
    }
}
