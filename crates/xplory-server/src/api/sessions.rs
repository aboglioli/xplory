use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use xplory::access::contract::Caller;
use xplory::browsing::contract::{
    PageAction, SessionDto, SessionStep, SessionStepCommand, Viewport,
};
use xplory::kernel::{DomainError, Listed};
use xplory::reading::application::{OpenPageDto, ReadOpenPageRequest};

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
    responses((status = 200, description = "Your open sessions", body = Listed<SessionDto>)),
    security(("key" = []))
)]
pub(crate) async fn list_sessions(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Response> {
    let sessions = state.xplory.browsing.list_sessions.execute(caller).await?;
    Ok(charged(StatusCode::OK, &Listed::whole(sessions), 0))
}

/// One thing to do on the page of a session, chosen by `step`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum SessionStepRequest {
    /// Load an address.
    Goto {
        url: String,
        /// Load it even when the site's robots.txt asks robots not to. Needs the `ignore_robots` capability.
        #[serde(default)]
        ignore_robots: bool,
    },
    /// Do these on the page, in order: the same actions as `page.actions` of a read.
    Act { actions: Vec<PageAction> },
    /// Run a function inside the page and return its value.
    Evaluate {
        /// One function: `(argument) => value`.
        script: String,
        /// Any JSON, passed to the function.
        #[serde(default)]
        #[schema(value_type = Object)]
        argument: Value,
    },
    /// Look for elements whose own text, label or placeholder contains this text. `value` is a list
    /// of `{selector, tag, text, href}`.
    Find { text: String },
}

/// Where the page is after a step. To read the page, use `POST /v1/sessions/{id}/read`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SessionStepAnswerDto {
    /// The address the page is at now.
    url: Option<String>,
    /// The HTTP status of the page a `goto` loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    /// What `evaluate` returned, or what `find` found.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    value: Option<Value>,
}

#[utoipa::path(
    post,
    path = "/v1/sessions/{id}/steps",
    tag = "sessions",
    params(("id" = String, Path, description = "The id of an open session")),
    request_body = SessionStepRequest,
    responses(
        (status = 200, body = SessionStepAnswerDto),
        (status = 404, body = ProblemBody),
        (status = 422, description = "The step is not valid, or the page refused it", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn run_step(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(session_id): ApiPath<String>,
    ApiJson(request): ApiJson<SessionStepRequest>,
) -> ApiResult<Response> {
    let (steps, should_ignore_robots) = match request {
        SessionStepRequest::Goto { url, ignore_robots } => {
            (vec![SessionStep::Goto { url }], ignore_robots)
        }
        SessionStepRequest::Act { actions } if actions.is_empty() || actions.len() > 50 => {
            return Err(Problem(DomainError::validation(
                "actions",
                "takes between 1 and 50 actions",
            )));
        }
        SessionStepRequest::Act { actions } => (
            actions
                .into_iter()
                .map(|action| SessionStep::Act { action })
                .collect(),
            false,
        ),
        SessionStepRequest::Evaluate { script, argument } => {
            (vec![SessionStep::Evaluate { script, argument }], false)
        }
        SessionStepRequest::Find { text } => (vec![SessionStep::Find { text }], false),
    };
    let mut answer = SessionStepAnswerDto {
        url: None,
        status: None,
        value: None,
    };
    for step in steps {
        let outcome = state
            .xplory
            .browsing
            .run_session_step
            .execute(SessionStepCommand {
                caller: caller.clone(),
                session_id: session_id.clone(),
                step,
                should_ignore_robots,
            })
            .await?;
        answer = SessionStepAnswerDto {
            url: outcome.url,
            status: outcome.status,
            value: outcome.value,
        };
    }
    Ok(charged(StatusCode::OK, &answer, 0))
}

#[utoipa::path(
    post,
    path = "/v1/sessions/{id}/read",
    tag = "sessions",
    params(("id" = String, Path, description = "The id of an open session")),
    request_body = ReadOpenPageRequest,
    responses(
        (status = 200, description = "The page as it is now, in the shape of a read's `content`", body = OpenPageDto),
        (status = 404, body = ProblemBody),
        (status = 409, description = "The session has not opened a page yet", body = ProblemBody),
        (status = 422, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn read_open_page(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(session_id): ApiPath<String>,
    ApiJson(request): ApiJson<ReadOpenPageRequest>,
) -> ApiResult<Response> {
    let page = state
        .xplory
        .reading
        .read_open_page
        .execute(request.into_command(caller, session_id))
        .await?;
    Ok(charged(StatusCode::OK, &page, 0))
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
