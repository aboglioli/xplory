use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::StreamExt;
use futures::stream;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::access::contract::Caller;
use crate::kernel::{DomainError, ErrorCode, Result};

use super::read_dto::{FailureDto, ReadContentDto, ReadDto, TraceStepDto};
use super::read_page::{ReadPage, ReadPageRequest};

const MAX_READS: usize = 20;
const READS_AT_ONCE: usize = 4;
const MAX_KEY_CHARS: usize = 100;
const OWN_TO_EACH_READ: [&str; 2] = ["url", "key"];

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPagesRequest {
    /// What every read asks unless it says otherwise: any field of `POST /v1/read` except `url`.
    /// A read that names `want`, `via`, `request`, `page`, `select` or `limits` replaces that one.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub defaults: Option<Map<String, Value>>,
    /// Up to 20 reads, each shaped like the body of `POST /v1/read`, with an optional `key` of
    /// your own that comes back on its answer.
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<Object>))]
    pub reads: Vec<Value>,
    #[serde(default)]
    pub limits: BatchLimits,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BatchLimits {
    /// No read starts once the batch has spent this much; those answer `budget_exceeded`.
    pub max_cost: Option<u64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadBatchDto {
    pub cost: u64,
    /// One answer per read asked for, in the same order.
    pub reads: Vec<BatchReadDto>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchReadDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Absent when the read never started: an invalid request or a spent batch budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub ok: bool,
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub cached: bool,
    pub cost: u64,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
    pub failure: Option<FailureDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<ReadContentDto>,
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
        let defaults = request.defaults.unwrap_or_default();
        check_defaults(&defaults)?;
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
                return BatchReadDto::unread(read.key, read.url, "invalid_request", detail);
            }
        };
        if budget.is_some_and(|budget| spent.load(Ordering::Relaxed) >= budget) {
            return BatchReadDto::unread(
                read.key,
                read.url,
                "budget_exceeded",
                "the batch had spent its max_cost before this read started".to_owned(),
            );
        }
        match self
            .read_page
            .execute(request.into_command(caller.clone()))
            .await
        {
            Ok(answer) => {
                spent.fetch_add(answer.cost, Ordering::Relaxed);
                BatchReadDto::read(read.key, answer)
            }
            Err(error) => {
                let code = match error.code() {
                    ErrorCode::Validation => "invalid_request".to_owned(),
                    other => other.to_string(),
                };
                BatchReadDto::unread(read.key, read.url, &code, error.to_string())
            }
        }
    }
}

impl BatchReadDto {
    fn read(key: Option<String>, read: ReadDto) -> Self {
        Self {
            key,
            id: Some(read.id),
            ok: read.ok,
            url: Some(read.url),
            final_url: read.final_url,
            status: read.status,
            via: read.via,
            cached: read.cached,
            cost: read.cost,
            elapsed_ms: read.elapsed_ms,
            recorded_at: Some(read.recorded_at),
            failure: read.failure,
            content: read.content,
            trace: read.trace,
        }
    }

    fn unread(key: Option<String>, url: Option<String>, code: &str, detail: String) -> Self {
        Self {
            key,
            id: None,
            ok: false,
            url,
            final_url: None,
            status: None,
            via: None,
            cached: false,
            cost: 0,
            elapsed_ms: 0,
            recorded_at: None,
            failure: Some(FailureDto {
                code: code.to_owned(),
                detail,
            }),
            content: None,
            trace: Vec::new(),
        }
    }
}

fn check_defaults(defaults: &Map<String, Value>) -> Result<()> {
    if let Some(own) = OWN_TO_EACH_READ
        .iter()
        .find(|name| defaults.contains_key(**name))
    {
        return Err(DomainError::validation(
            "defaults",
            format!("{own} belongs to each read"),
        ));
    }
    serde_json::from_value::<ReadPageRequest>(Value::Object(defaults.clone()))
        .map(|_| ())
        .map_err(|error| DomainError::validation("defaults", error.to_string()))
}

fn batch_read(read: Value, defaults: &Map<String, Value>) -> BatchRead {
    let Value::Object(mut read) = read else {
        return BatchRead {
            key: None,
            url: None,
            request: Err("a read is an object with a url".to_owned()),
        };
    };
    let url = read.get("url").and_then(Value::as_str).map(str::to_owned);
    let key = match read.remove("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(key)) if key.chars().count() <= MAX_KEY_CHARS => Some(key),
        Some(_) => {
            return BatchRead {
                key: None,
                url,
                request: Err(format!("key is text of at most {MAX_KEY_CHARS} characters")),
            };
        }
    };
    for (name, value) in defaults {
        if !read.contains_key(name) {
            read.insert(name.clone(), value.clone());
        }
    }
    BatchRead {
        key,
        url,
        request: serde_json::from_value(Value::Object(read)).map_err(|error| error.to_string()),
    }
}
