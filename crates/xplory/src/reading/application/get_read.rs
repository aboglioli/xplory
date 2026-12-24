use std::str::FromStr;
use std::sync::Arc;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Listed, Result};
use crate::reading::contract::ReadId;
use crate::reading::domain::{BodyStore, ReadOutcome, ReadRecordQuery, ReadRecordRepository};

use super::read_dto::{ReadContentDto, ReadDto};

#[derive(Debug, Clone)]
pub struct GetReadQuery {
    pub caller: Caller,
    pub read_id: String,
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
    bodies: Arc<dyn BodyStore>,
}

pub struct ListReads {
    records: Arc<dyn ReadRecordRepository>,
    page_size: usize,
}

impl GetRead {
    pub fn new(records: Arc<dyn ReadRecordRepository>, bodies: Arc<dyn BodyStore>) -> Self {
        Self { records, bodies }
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
        let content = match record.content() {
            Some(stored) => self
                .bodies
                .get(&stored.digest)
                .await?
                .and_then(|body| serde_json::from_slice::<ReadContentDto>(&body).ok())
                .map(|content| ReadContentDto {
                    trail: None,
                    ..content
                }),
            None => None,
        };
        let read = ReadDto::new(&record, content);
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
        let limit = query.limit.unwrap_or(self.page_size).clamp(1, 200);
        let before = query
            .cursor
            .as_deref()
            .map(|text| {
                ReadId::from_str(text)
                    .map_err(|_| DomainError::validation("cursor", "is not a cursor of this list"))
            })
            .transpose()?;
        let records = self
            .records
            .search(&ReadRecordQuery {
                key_id: (!query.should_include_every_key).then(|| query.caller.key_id()),
                before,
                limit,
            })
            .await?;
        let next_cursor = (records.len() == limit)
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
