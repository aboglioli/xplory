use std::sync::Arc;

use futures::StreamExt;
use futures::stream;
use serde::{Deserialize, Serialize};

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};

use super::read_dto::ReadDto;
use super::read_page::{ReadPage, ReadPageRequest};

const MAX_READS: usize = 20;
const READS_AT_ONCE: usize = 4;

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPagesRequest {
    /// Up to 20 reads, each shaped like the body of `POST /v1/read`.
    pub reads: Vec<ReadPageRequest>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadBatchDto {
    /// One entry per read asked for, in the same order.
    pub reads: Vec<BatchReadDto>,
    pub cost: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchReadDto {
    /// The read, when the request was valid: look at its `ok`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read: Option<ReadDto>,
    /// Why this one request was refused; the others are unaffected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<RefusedReadDto>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedReadDto {
    pub code: String,
    pub detail: String,
}

pub struct ReadPages {
    read_page: Arc<ReadPage>,
}

impl ReadPages {
    pub fn new(read_page: Arc<ReadPage>) -> Self {
        Self { read_page }
    }

    pub async fn execute(&self, caller: Caller, request: ReadPagesRequest) -> Result<ReadBatchDto> {
        if request.reads.is_empty() || request.reads.len() > MAX_READS {
            return Err(DomainError::validation(
                "reads",
                format!("takes between 1 and {MAX_READS} reads"),
            ));
        }
        let reads: Vec<BatchReadDto> = stream::iter(request.reads)
            .map(|read| {
                let command = read.into_command(caller.clone());
                async move {
                    match self.read_page.execute(command).await {
                        Ok(read) => BatchReadDto {
                            read: Some(read),
                            refused: None,
                        },
                        Err(error) => BatchReadDto {
                            read: None,
                            refused: Some(RefusedReadDto {
                                code: error.code().to_string(),
                                detail: error.to_string(),
                            }),
                        },
                    }
                }
            })
            .buffered(READS_AT_ONCE)
            .collect()
            .await;
        let cost = reads
            .iter()
            .filter_map(|entry| entry.read.as_ref())
            .map(|read| read.cost)
            .sum();
        Ok(ReadBatchDto { reads, cost })
    }
}
