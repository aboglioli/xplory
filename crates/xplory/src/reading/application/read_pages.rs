use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::StreamExt;
use futures::stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result, RetryAdvice};

use super::asked::{given_group, group};
use super::read_dto::{
    FailureCodeDto, FailureDto, ReadContentDto, ReadDto, ReadNoteDto, TraceStepDto,
};
use super::read_page::ReadPage;
use super::read_request::{LimitOptions, PageOptions, ReadPageRequest, RequestOptions};
use super::select_options::{ScopeOptions, SelectOptions};

const MAX_READS: usize = 20;
const READS_AT_ONCE: usize = 4;
const MAX_KEY_CHARS: usize = 100;

/// Several reads in one request. Each is answered on its own: one that fails or is not valid
/// does not affect the others.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPagesRequest {
    /// What every read asks unless it says otherwise.
    #[serde(default, deserialize_with = "group")]
    pub defaults: ReadDefaults,
    /// Between 1 and 20 reads.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<BatchReadRequest>, min_items = 1, max_items = 20))]
    pub reads: Vec<Value>,
    #[serde(default, deserialize_with = "group")]
    pub limits: BatchLimits,
}

/// The groups of a read, each used by every read of the batch that does not name that group.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadDefaults {
    #[serde(deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub request: Option<RequestOptions>,
    #[serde(deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub page: Option<PageOptions>,
    #[serde(deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub scope: Option<ScopeOptions>,
    #[serde(deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub select: Option<SelectOptions>,
    #[serde(deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub limits: Option<LimitOptions>,
}

/// One read of a batch: the body of `POST /v1/read`, plus a `key` of your own. A group it names
/// replaces the same group of `defaults` whole.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchReadRequest {
    /// Any text of at most 100 characters; it comes back on the answer to this read.
    #[serde(default)]
    pub key: Option<String>,
    #[cfg_attr(feature = "openapi", schema(example = "https://example.com/article"))]
    pub url: String,
    #[serde(default, deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub request: Option<RequestOptions>,
    #[serde(default, deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub page: Option<PageOptions>,
    #[serde(default, deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub scope: Option<ScopeOptions>,
    #[serde(default, deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub select: Option<SelectOptions>,
    #[serde(default, deserialize_with = "given_group")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub limits: Option<LimitOptions>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BatchLimits {
    /// No read starts once the batch has spent this much; those answer `budget_exceeded`. Reads
    /// run a few at a time, so the batch may spend somewhat more than this.
    pub max_cost: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadBatchDto {
    /// Cost units charged for the whole batch.
    pub cost: u64,
    /// One answer per read asked for, in the same order.
    pub reads: Vec<BatchReadDto>,
}

/// The answer to one read of a batch: a read, as `POST /v1/read` returns it, with your `key`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchReadDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Absent when the read never started: a request that is not valid, or a spent batch budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub ok: bool,
    /// Absent when the read did not name one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub cached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<String>,
    pub cost: u64,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<ReadContentDto>,
    /// What came back incomplete and why. Absent when nothing did.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ReadNoteDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trace: Vec<TraceStepDto>,
}

pub struct ReadPages {
    read_page: Arc<ReadPage>,
}

struct BatchRead {
    key: Option<String>,
    url: Option<String>,
    request: std::result::Result<ReadPageRequest, String>,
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
        let defaults = request.defaults;
        let budget = request.limits.max_cost;
        let spent = AtomicU64::new(0);
        let reads: Vec<BatchReadDto> = stream::iter(request.reads)
            .map(|read| batch_read(read, &defaults))
            .map(|read| self.answer(&caller, read, budget, &spent))
            .buffered(READS_AT_ONCE)
            .collect()
            .await;
        Ok(ReadBatchDto {
            cost: spent.load(Ordering::Relaxed),
            reads,
        })
    }

    async fn answer(
        &self,
        caller: &Caller,
        read: BatchRead,
        budget: Option<u64>,
        spent: &AtomicU64,
    ) -> BatchReadDto {
        let request = match read.request {
            Ok(request) => request,
            Err(detail) => {
                return BatchReadDto::unread(
                    read.key,
                    read.url,
                    FailureDto::new(FailureCodeDto::Validation, detail, RetryAdvice::WithChanges),
                );
            }
        };
        if budget.is_some_and(|budget| spent.load(Ordering::Relaxed) >= budget) {
            return BatchReadDto::unread(
                read.key,
                read.url,
                FailureDto::new(
                    FailureCodeDto::BudgetExceeded,
                    "the batch had spent its max_cost before this read started",
                    RetryAdvice::WithChanges,
                ),
            );
        }
        let command = request.into_command(caller.clone());
        match self.read_page.execute(command).await {
            Ok(answer) => {
                spent.fetch_add(answer.cost, Ordering::Relaxed);
                BatchReadDto::read(read.key, answer)
            }
            Err(error) => BatchReadDto::unread(read.key, read.url, FailureDto::of(&error)),
        }
    }
}

impl ReadDefaults {
    pub(super) fn request_for(&self, url: String) -> ReadPageRequest {
        self.filling(BatchReadRequest {
            key: None,
            url,
            request: None,
            page: None,
            scope: None,
            select: None,
            limits: None,
        })
    }

    fn filling(&self, read: BatchReadRequest) -> ReadPageRequest {
        ReadPageRequest {
            url: read.url,
            request: chosen(read.request, &self.request),
            page: chosen(read.page, &self.page),
            scope: chosen(read.scope, &self.scope),
            select: chosen(read.select, &self.select),
            limits: chosen(read.limits, &self.limits),
        }
    }
}

impl BatchReadDto {
    pub(super) fn read(key: Option<String>, read: ReadDto) -> Self {
        Self {
            key,
            id: Some(read.id),
            ok: read.ok,
            url: Some(read.url),
            final_url: read.final_url,
            status: read.status,
            via: read.via,
            cached: read.cached,
            cached_from: read.cached_from,
            cached_at: read.cached_at,
            cost: read.cost,
            elapsed_ms: read.elapsed_ms,
            recorded_at: Some(read.recorded_at),
            failure: read.failure,
            content: read.content,
            notes: read.notes,
            trace: read.trace,
        }
    }

    pub(super) fn unread(key: Option<String>, url: Option<String>, failure: FailureDto) -> Self {
        Self {
            key,
            id: None,
            ok: false,
            url,
            final_url: None,
            status: None,
            via: None,
            cached: false,
            cached_from: None,
            cached_at: None,
            cost: 0,
            elapsed_ms: 0,
            recorded_at: None,
            failure: Some(failure),
            content: None,
            notes: Vec::new(),
            trace: Vec::new(),
        }
    }
}

fn chosen<T: Clone + Default>(own: Option<T>, default: &Option<T>) -> T {
    own.or_else(|| default.clone()).unwrap_or_default()
}

fn batch_read(read: Value, defaults: &ReadDefaults) -> BatchRead {
    let url = read.get("url").and_then(Value::as_str).map(str::to_owned);
    let key = read
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| key.chars().count() <= MAX_KEY_CHARS)
        .map(str::to_owned);
    let request = serde_path_to_error::deserialize::<_, BatchReadRequest>(read)
        .map_err(|error| error.to_string())
        .and_then(|read| {
            if read
                .key
                .as_ref()
                .is_some_and(|key| key.chars().count() > MAX_KEY_CHARS)
            {
                return Err(format!("key is text of at most {MAX_KEY_CHARS} characters"));
            }
            Ok(defaults.filling(read))
        });
    BatchRead { key, url, request }
}
