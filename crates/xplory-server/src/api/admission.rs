use std::time::Instant;

use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::time::timeout;
use uuid::Uuid;
use xplory::access::application::{Admission, AdmitRequestCommand, RecordCostCommand};
use xplory::access::contract::{Caller, Cost};
use xplory::kernel::DomainError;

use super::{ApiState, Problem, Spent};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
const COST: HeaderName = HeaderName::from_static("x-xplory-cost");
const LIMIT: HeaderName = HeaderName::from_static("ratelimit-limit");
const REMAINING: HeaderName = HeaderName::from_static("ratelimit-remaining");
const RESET: HeaderName = HeaderName::from_static("ratelimit-reset");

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
            let recorded = state
                .xplory
                .access
                .record_cost
                .execute(RecordCostCommand {
                    key_id: admission.caller.key_id(),
                    cost: Cost::new(cost),
                })
                .await;
            if let Err(error) = recorded {
                tracing::warn!(%error, request_id, "the cost of a request could not be recorded");
            }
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
            let name = admission.caller.name().to_owned();
            drop(admission);
            (response, Some(name), cost)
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
