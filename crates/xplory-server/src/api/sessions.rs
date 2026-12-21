use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::Value;
use utoipa::ToSchema;
use xplory::access::contract::Caller;
use xplory::browsing::contract::{
    SessionDto, SessionStep, SessionStepCommand, SessionStepDto, Viewport,
};
use xplory::kernel::DomainError;

use super::problem::{ApiJson, ApiPath, ProblemBody};
use super::{ApiResult, ApiState, Problem, charged};

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct OpenSessionRequest {
    /// A named profile whose cookies the page starts with and saves on close.
    profile: Option<String>,
    viewport: Option<Viewport>,
}

#[utoipa::path(
    post,
    path = "/v1/sessions",
    tag = "sessions",
    request_body = OpenSessionRequest,
    responses(
        (status = 201, description = "A browser page of your own; idle sessions are closed", body = SessionDto),
        (status = 409, description = "Too many open sessions, or the profile is in use", body = ProblemBody),
        (status = 503, description = "No browser is configured or it did not answer", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn open_session(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<OpenSessionRequest>,
) -> ApiResult<Response> {
    let session = state
        .xplory
        .browsing
        .open_session
        .execute(caller, request.profile, request.viewport)
        .await?;
    Ok(charged(
        StatusCode::CREATED,
        &session,
        state.session_cost.units(),
    ))
}

#[utoipa::path(
    get,
    path = "/v1/sessions",
    tag = "sessions",
    responses((status = 200, description = "Your open sessions", body = [SessionDto])),
    security(("key" = []))
)]
pub(crate) async fn list_sessions(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Response> {
    let sessions = state.xplory.browsing.list_sessions.execute(caller).await?;
    Ok(charged(StatusCode::OK, &sessions, 0))
}

#[utoipa::path(
    post,
    path = "/v1/sessions/{id}/steps",
    tag = "sessions",
    params(("id" = String, Path, description = "The id of an open session")),
    request_body(
        content = Object,
        description = "One step, chosen by `step`: `goto` (`url`), `act` (an action as in a read's `actions`), `evaluate` (`script`, `argument`), `content`, `text`, `find` (`text`) or `screenshot` (`full_page`). `ignore_robots` may accompany `goto`."
    ),
    responses(
        (status = 200, body = SessionStepDto),
        (status = 404, body = ProblemBody),
        (status = 422, description = "The step is not valid, or the page refused it", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn run_step(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(session_id): ApiPath<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult<Response> {
    let Value::Object(mut fields) = body else {
        return Err(Problem(DomainError::validation(
            "body",
            "must be an object with a step",
        )));
    };
    let should_ignore_robots = match fields.remove("ignore_robots") {
        None => false,
        Some(Value::Bool(flag)) => flag,
        Some(_) => {
            return Err(Problem(DomainError::validation(
                "ignore_robots",
                "must be true or false",
            )));
        }
    };
    let step: SessionStep = serde_json::from_value(Value::Object(fields))
        .map_err(|error| Problem(DomainError::validation("step", error.to_string())))?;
    let outcome = state
        .xplory
        .browsing
        .run_session_step
        .execute(SessionStepCommand {
            caller,
            session_id,
            step,
            should_ignore_robots,
        })
        .await?;
    Ok(charged(StatusCode::OK, &outcome, 0))
}

#[utoipa::path(
    delete,
    path = "/v1/sessions/{id}",
    tag = "sessions",
    params(("id" = String, Path, description = "The id of an open session")),
    responses((status = 204), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn close_session(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(session_id): ApiPath<String>,
) -> ApiResult<StatusCode> {
    state
        .xplory
        .browsing
        .close_session
        .execute(caller, session_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
