use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result, RetryAdvice, unreadable_input};

use crate::reading::domain::ContentAllowance;

use super::asked::{AskedWith, given, given_group, group};
use super::crawl_site::{CrawlSite, CrawlStart, FollowOptions, FollowedDto};
use super::encoded_size::encoded_size;
use super::read_dto::{
    FailureCodeDto, FailureDto, ReadContentDto, ReadDto, ReadNoteDto, TraceStepDto,
};
use super::read_page::ReadPage;
use super::read_request::{LimitOptions, PageOptions, ReadPageRequest, RequestOptions};
use super::select_options::{ScopeOptions, SelectOptions};

pub(super) const MAX_READS: usize = 20;
const READS_AT_ONCE: usize = 4;
const MAX_KEY_CHARS: usize = 100;
pub(super) const MAX_SECONDS: u64 = 600;

/// Several reads in one request, each answered on its own: one that fails or is not valid does not affect the others.
/// With `follow` there is one read to start from, and the pages it links to are read the same way.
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
    /// Also read the pages the first one links to, then theirs: `true`, or how far to go. It takes exactly one read, and every
    /// page found is asked for the same as that one. Without it no link is followed.
    #[serde(default, deserialize_with = "given")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub follow: Option<AskedWith<FollowOptions>>,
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

/// One read of a batch: the body of `POST /v1/reads`, plus a `key` of your own. A group it names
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
    /// No read starts once the batch has spent this much. Reads run a few at a time, so the batch may spend somewhat more.
    /// A read of `reads` that did not start answers `budget_exceeded`; a link that was not followed is only counted.
    pub max_cost: Option<u64>,
    /// No read starts after this long; a read of `reads` that did not start answers `timeout`. 120 with `follow` when left out.
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 600))]
    pub max_seconds: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadBatchDto {
    /// Cost units charged for the whole batch.
    pub cost: u64,
    /// One answer per read asked for, in the same order. With `follow`, one per page read, nearest to the first one first.
    pub reads: Vec<BatchReadDto>,
    /// Present when the request had `follow`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow: Option<FollowedDto>,
}

/// The answer to one read of a batch: a read, as `POST /v1/reads` returns it, with your `key`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchReadDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Links between the first page and this one. Only with `follow`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<usize>,
    /// The page whose link led here. Only with `follow`, and absent for the first page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found_on: Option<String>,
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
    crawl_site: CrawlSite,
    max_bytes: u64,
}

#[derive(Default)]
struct Gathered {
    cost: AtomicU64,
    is_full: AtomicBool,
}

struct BatchRead {
    key: Option<String>,
    url: Option<String>,
    request: Result<ReadPageRequest>,
}

impl ReadPages {
    pub fn new(read_page: Arc<ReadPage>, max_bytes: u64) -> Self {
        Self {
            crawl_site: CrawlSite::new(Arc::clone(&read_page), max_bytes),
            read_page,
            max_bytes,
        }
    }

    pub async fn execute(&self, caller: Caller, request: ReadPagesRequest) -> Result<ReadBatchDto> {
        if request.reads.is_empty() || request.reads.len() > MAX_READS {
            return Err(DomainError::validation(
                "reads",
                format!("takes between 1 and {MAX_READS} reads"),
            ));
        }
        if let Some(seconds) = request.limits.max_seconds
            && !(1..=MAX_SECONDS).contains(&seconds)
        {
            return Err(DomainError::validation(
                "limits.max_seconds",
                format!("must be between 1 and {MAX_SECONDS}"),
            ));
        }
        let ReadPagesRequest {
            defaults,
            mut reads,
            follow,
            limits,
        } = request;
        if let Some(follow) = follow {
            let (Some(first), true) = (reads.pop(), reads.is_empty()) else {
                return Err(DomainError::contradiction(
                    "reads",
                    "follow",
                    "must hold exactly one read with follow: the page to start from",
                ));
            };
            let BatchRead { key, request, .. } = batch_read(0, first, &defaults);
            let first = CrawlStart {
                key,
                request: request?,
            };
            let options = follow.options().cloned().unwrap_or_default();
            return self
                .crawl_site
                .execute(caller, first, &options, &limits)
                .await;
        }
        let deadline = limits
            .max_seconds
            .map(|seconds| Instant::now() + Duration::from_secs(seconds));
        let gathered = Gathered::default();
        let mut allowance = ContentAllowance::new(self.max_bytes);
        let reads: Vec<BatchReadDto> = stream::iter(reads.into_iter().enumerate())
            .map(|(index, read)| (index, batch_read(index, read, &defaults)))
            .map(|(index, read)| {
                self.answer(&caller, index, read, limits.max_cost, deadline, &gathered)
            })
            .buffered(READS_AT_ONCE)
            .map(|mut read| {
                read.fit(&mut allowance);
                gathered
                    .is_full
                    .store(allowance.is_exhausted(), Ordering::Relaxed);
                read
            })
            .collect()
            .await;
        Ok(ReadBatchDto {
            cost: gathered.cost.load(Ordering::Relaxed),
            reads,
            follow: None,
        })
    }

    async fn answer(
        &self,
        caller: &Caller,
        index: usize,
        read: BatchRead,
        budget: Option<u64>,
        deadline: Option<Instant>,
        gathered: &Gathered,
    ) -> BatchReadDto {
        let BatchRead { key, url, request } = read;
        let request = match request {
            Ok(request) => request,
            Err(error) => return BatchReadDto::unread(key, url, FailureDto::of(&error)),
        };
        let spent = gathered.cost.load(Ordering::Relaxed);
        let is_too_large = gathered.is_full.load(Ordering::Relaxed);
        let missed = if budget.is_some_and(|budget| spent >= budget) {
            Some((FailureCodeDto::BudgetExceeded, "reached its max_cost"))
        } else if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            Some((FailureCodeDto::Timeout, "reached its max_seconds"))
        } else {
            is_too_large.then_some((
                FailureCodeDto::TooLarge,
                "holds as much content as this server returns",
            ))
        };
        if let Some((code, reason)) = missed {
            let detail = format!("the batch {reason} before this read started");
            let failure = FailureDto::new(code, detail, RetryAdvice::WithChanges);
            return BatchReadDto::unread(key, url, failure);
        }
        let command = request.into_command(caller.clone());
        match self.read_page.execute(command).await {
            Ok(answer) => {
                gathered.cost.fetch_add(answer.cost, Ordering::Relaxed);
                BatchReadDto::read(key, answer)
            }
            Err(error) => {
                let error = error.within(&format!("reads[{index}]"));
                BatchReadDto::unread(key, url, FailureDto::of(&error))
            }
        }
    }
}

impl ReadDefaults {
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
    pub(super) fn fit(&mut self, allowance: &mut ContentAllowance) {
        if let Some(content) = &self.content
            && !allowance.accepts(encoded_size(content))
        {
            self.content = None;
            self.ok = false;
            self.failure = Some(FailureDto::new(FailureCodeDto::TooLarge, "the read completed but its content exceeds the batch allowance; retrieve the stored read by id instead of repeating it".to_owned(), RetryAdvice::Never));
        }
    }

    pub(super) fn read(key: Option<String>, read: ReadDto) -> Self {
        Self {
            key,
            depth: None,
            found_on: None,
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
            depth: None,
            found_on: None,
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

fn batch_read(index: usize, read: Value, defaults: &ReadDefaults) -> BatchRead {
    let url = read.get("url").and_then(Value::as_str).map(str::to_owned);
    let key = read
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| key.chars().count() <= MAX_KEY_CHARS)
        .map(str::to_owned);
    let place = format!("reads[{index}]");
    let request = serde_path_to_error::deserialize::<_, BatchReadRequest>(read)
        .map_err(|error| {
            let path = match error.path().to_string() {
                path if path == "." => place.clone(),
                path => format!("{place}.{path}"),
            };
            unreadable_input(Some(&path), &error.inner().to_string())
        })
        .and_then(|read| {
            if read
                .key
                .as_ref()
                .is_some_and(|key| key.chars().count() > MAX_KEY_CHARS)
            {
                return Err(DomainError::validation(
                    format!("{place}.key"),
                    format!("is text of at most {MAX_KEY_CHARS} characters"),
                ));
            }
            Ok(defaults.filling(read))
        });
    BatchRead { key, url, request }
}
