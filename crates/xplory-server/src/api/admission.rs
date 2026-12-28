use std::time::Instant;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use tokio::time::timeout;
use utoipa::ToSchema;
use uuid::Uuid;
use xplory::access::application::{Admission, AdmitRequestCommand};
use xplory::access::contract::{Caller, Cost};
use xplory::kernel::DomainError;

use super::{ApiState, Problem, Spent};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
const COST: HeaderName = HeaderName::from_static("x-xplory-cost");
const LIMIT: HeaderName = HeaderName::from_static("ratelimit-limit");
const REMAINING: HeaderName = HeaderName::from_static("ratelimit-remaining");
const RESET: HeaderName = HeaderName::from_static("ratelimit-reset");

/// What this request cost and what the key has left. It accompanies every JSON answer under `/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub(crate) struct UsageDto {
    /// Cost units this answer was charged; also sent as `X-Xplory-Cost`. A request cut off before it answered says 0, and what
    /// it had already spent still counts in `remaining_cost_today`.
    cost: u64,
    /// Cost units the key may still spend today, without what its requests in progress hold. Absent when the key has no
    /// daily limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    remaining_cost_today: Option<u64>,
    /// Requests the key may still make before the rate window resets. Absent when the key is not rate limited.
    #[serde(skip_serializing_if = "Option::is_none")]
    remaining_requests: Option<u32>,
    /// Seconds until the rate window resets.
    #[serde(skip_serializing_if = "Option::is_none")]
    resets_in_seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct StoredBytes;

pub(crate) async fn admit(
    State(state): State<ApiState>,
    mut request: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let request_id = Uuid::now_v7().to_string();
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let authorization = request.headers().get(AUTHORIZATION).cloned();
    let (mut response, caller, cost) = match admission(&state, authorization).await {
        Err(problem) => (problem.into_response(), None, 0),
        Ok(admission) => {
            request.extensions_mut().insert(admission.caller.clone());
            let mut response = match timeout(state.request_timeout, next.run(request)).await {
                Ok(response) => response,
                Err(_) => Problem(DomainError::unavailable(
                    "the request took longer than this server allows",
                ))
                .into_response(),
            };
            let cost = response
                .extensions()
                .get::<Spent>()
                .map_or(0, |spent| spent.0);
            let remaining_cost = match admission.remaining_cost {
                None => None,
                Some(before) => state
                    .xplory
                    .access
                    .remaining_cost
                    .execute(&admission.caller)
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(%error, request_id, "the remaining budget could not be read");
                        Some(before.less(Cost::new(cost)))
                    }),
            };
            let headers = response.headers_mut();
            headers.insert(COST, HeaderValue::from(cost));
            if admission.is_limited() {
                headers.insert(LIMIT, HeaderValue::from(admission.requests_per_minute));
                headers.insert(REMAINING, HeaderValue::from(admission.remaining_requests));
                headers.insert(
                    RESET,
                    HeaderValue::from(admission.resets_after.as_secs().max(1)),
                );
            }
            let usage = UsageDto {
                cost,
                remaining_cost_today: remaining_cost.map(|remaining| remaining.units()),
                remaining_requests: admission
                    .is_limited()
                    .then_some(admission.remaining_requests),
                resets_in_seconds: admission
                    .is_limited()
                    .then(|| admission.resets_after.as_secs().max(1)),
            };
            let name = admission.caller.name().to_owned();
            drop(admission);
            (with_usage(response, usage).await, Some(name), cost)
        }
    };
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert(REQUEST_ID, value);
    }
    let status = response.status();
    state.metrics.record(status, cost);
    tracing::info!(
        request_id,
        %method,
        path,
        status = status.as_u16(),
        caller = caller.as_deref().unwrap_or("-"),
        cost,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "request"
    );
    response
}

async fn admission(
    state: &ApiState,
    authorization: Option<HeaderValue>,
) -> Result<Admission, Problem> {
    let Some(header) = authorization else {
        if state.is_auth_required {
            return Err(Problem(DomainError::unauthorized(
                "send your key as Authorization: Bearer <key>",
            )));
        }
        return Ok(Admission::trusted(Caller::trusted("local")));
    };
    let token = header
        .to_str()
        .ok()
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
        })
        .map(str::trim)
        .ok_or_else(|| {
            Problem(DomainError::unauthorized(
                "the Authorization header is not a Bearer key",
            ))
        })?;
    let admitted = state
        .xplory
        .access
        .admit_request
        .execute(AdmitRequestCommand {
            token: token.to_owned(),
        })
        .await;
    admitted.map_err(|error| match error {
        DomainError::Validation { .. } | DomainError::NotFound { .. } => {
            Problem(DomainError::unauthorized("the key is not valid"))
        }
        other => Problem(other),
    })
}

async fn with_usage(response: Response, usage: UsageDto) -> Response {
    let is_stored = response.extensions().get::<StoredBytes>().is_some();
    let is_json = !is_stored
        && response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|kind| {
                kind.starts_with("application/json") || kind.starts_with("application/problem+json")
            });
    if !is_json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return Problem(DomainError::unavailable("the answer could not be written"))
            .into_response();
    };
    let described = match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(mut fields)) => {
            fields.insert(
                "usage".to_owned(),
                serde_json::to_value(usage).unwrap_or(Value::Null),
            );
            serde_json::to_vec(&Value::Object(fields)).ok()
        }
        _ => None,
    };
    let Some(described) = described else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    parts.headers.remove(CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(described))
}
