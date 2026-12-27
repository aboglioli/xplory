use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use xplory::access::contract::Caller;
use xplory::browsing::contract::{PageAction, SessionDto, SessionStep, Viewport};
use xplory::kernel::Listed;
use xplory::reading::application::{
    ReadContentDto, ReadOpenPageCommand, SelectOptions, WantedPart,
};

use super::problem::{ApiJson, ApiPath, ProblemBody};
use super::{ApiResult, ApiState, charged};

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
        state.xplory.browsing.open_session.cost().units(),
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

/// What to do on the page of a session and what to take from it, in that order. An empty body reads the page as it
/// is now.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct DriveSessionRequest {
    /// At most 50. When one fails the rest is not tried, and the ones before it stay done.
    #[schema(max_items = 50)]
    steps: Vec<SessionStepRequest>,
    /// The parts to return, as in a read. Without it and without `select` or `page`, a request with steps returns only what the
    /// steps answered, and one without steps returns `metadata` and `markdown`. `http`, `network`, `accessibility`
    /// and `file` belong to a read.
    want: Vec<WantedPart>,
    /// Which content to keep, as in a read.
    select: SelectOptions,
    page: OpenPageOptions,
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct OpenPageOptions {
    /// Return a screenshot of the whole page, instead of what the viewport shows.
    full_page: bool,
}

/// One step, named by `do`: any action of `page.actions` of a read, or `goto`, `evaluate` or `find`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(untagged)]
pub(crate) enum SessionStepRequest {
    Page(PageStep),
    Act(PageAction),
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PageStep {
    /// Load an address.
    Goto {
        url: String,
        /// Load it even when the site's robots.txt asks robots not to. Needs the `ignore_robots` capability.
        #[serde(default)]
        ignore_robots: bool,
    },
    /// Run a function inside the page; its value comes back.
    Evaluate {
        /// One function: `(argument) => value`.
        script: String,
        /// Any JSON, passed to the function.
        #[serde(default)]
        #[schema(value_type = Value)]
        argument: Value,
    },
    /// Look for elements whose own text, label or placeholder contains this text. The value is a list
    /// of `{selector, tag, text, href?}`.
    Find { text: String },
}

impl<'de> Deserialize<'de> for SessionStepRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let step = Value::deserialize(deserializer)?;
        let read = match step.get("do").and_then(Value::as_str) {
            Some("goto" | "evaluate" | "find") => PageStep::deserialize(step).map(Self::Page),
            _ => PageAction::deserialize(step).map(Self::Act),
        };
        read.map_err(|error| {
            let reason = error.to_string();
            if reason.starts_with("unknown variant") {
                return D::Error::custom(format!("{reason}, `goto`, `evaluate`, `find`"));
            }
            D::Error::custom(reason)
        })
    }
}

impl From<SessionStepRequest> for SessionStep {
    fn from(step: SessionStepRequest) -> Self {
        match step {
            SessionStepRequest::Act(action) => Self::Act { action },
            SessionStepRequest::Page(PageStep::Goto { url, ignore_robots }) => {
                Self::Goto { url, ignore_robots }
            }
            SessionStepRequest::Page(PageStep::Evaluate { script, argument }) => {
                Self::Evaluate { script, argument }
            }
            SessionStepRequest::Page(PageStep::Find { text }) => Self::Find { text },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DrivenSessionDto {
    /// The address the page is at now. Absent until it opens one.
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// One answer per step, in the same order. Absent without steps.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steps: Vec<StepAnswerDto>,
    /// What `want`, `select` and `page` asked for, in the shape of a read's `content`.
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<ReadContentDto>,
}

/// What a step answered; `{}` when it only did something.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StepAnswerDto {
    /// The HTTP status of the page a `goto` loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    /// What `evaluate` returned, or what `find` found.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Value>)]
    value: Option<Value>,
}

#[utoipa::path(
    post,
    path = "/v1/sessions/{id}",
    tag = "sessions",
    params(("id" = String, Path, description = "The id of an open session")),
    request_body = DriveSessionRequest,
    responses(
        (status = 200, body = DrivenSessionDto),
        (status = 403, description = "The site may not be visited, or your key may not ask for this", body = ProblemBody),
        (status = 404, body = ProblemBody),
        (status = 409, description = "The session has not opened a page yet", body = ProblemBody),
        (status = 422, description = "The request is not valid, and nothing was done; or a step failed, and `errors` names it: `steps[1]`", body = ProblemBody),
        (status = 503, description = "The browser did not answer in time", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn drive_session(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(session_id): ApiPath<String>,
    ApiJson(request): ApiJson<DriveSessionRequest>,
) -> ApiResult<Response> {
    let (browsing, reading) = (&state.xplory.browsing, &state.xplory.reading);
    let steps: Vec<SessionStep> = request.steps.into_iter().map(SessionStep::from).collect();
    let command = ReadOpenPageCommand::new(
        caller.clone(),
        session_id.clone(),
        request.want,
        request.select,
        request.page.full_page,
    );
    let read = (steps.is_empty() || command.asks_for_something())
        .then(|| reading.read_open_page.check(command))
        .transpose()?;
    let answers = browsing
        .run_session_steps
        .execute(&caller, &session_id, steps)
        .await?;
    let mut driven = DrivenSessionDto {
        url: answers.last().and_then(|answer| answer.url.clone()),
        steps: answers
            .into_iter()
            .map(|answer| StepAnswerDto {
                status: answer.status,
                value: answer.value,
            })
            .collect(),
        content: None,
    };
    if let Some(read) = read {
        let page = reading.read_open_page.take(read).await?;
        driven.url = Some(page.url);
        driven.content = Some(page.content);
    }
    Ok(charged(StatusCode::OK, &driven, 0))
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
