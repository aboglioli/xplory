use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::to_value;
use utoipa::{IntoParams, ToSchema};
use xplory::access::contract::Caller;
use xplory::kernel::{DomainError, Listed};
use xplory::reading::application::{
    LimitOptions, PageOptions, ReadPageRequest, RequestOptions, SelectOptions, WantedPart,
};
use xplory::watching::application::{CreateWatchCommand, WatchCheckDto, WatchDto, WatchState};
use xplory::watching::contract::WatchId;
use xplory::watching::domain::WatchCondition;

use super::problem::{ApiJson, ApiPath, ApiQuery, ProblemBody};
use super::{ApiResult, ApiState, charged};

const COMPARED: [WantedPart; 5] = [
    WantedPart::Text,
    WantedPart::Markdown,
    WantedPart::Html,
    WantedPart::Metadata,
    WantedPart::Links,
];

/// An address to check on a schedule, and what makes a check worth telling you.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateWatchRequest {
    #[schema(example = "https://shop.example/product/1")]
    url: String,
    /// Shown in notices. The address without it.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    read: WatchedRead,
    condition: WatchCondition,
    /// Between 5 minutes and 30 days.
    #[serde(default = "hourly")]
    #[schema(minimum = 5, maximum = 43200, default = 60)]
    every_minutes: u32,
    /// Destinations of this server, by name; `GET /v1/capabilities` lists them. Without any, the
    /// checks are only kept.
    #[serde(default)]
    notify: Vec<String>,
}

/// How the address is read at every check, with the groups of `POST /v1/read`. It compares exactly one thing:
/// `select.fields`, `select.query`, a program's value, or one part of `want` (`text`, `markdown`, `html`,
/// `metadata` or `links`). To follow a number, such as a price, name one field.
#[derive(Debug, Default, Deserialize, Serialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WatchedRead {
    /// `text` without it, unless `select.fields`, `select.query` or a program says what to compare.
    want: Vec<WantedPart>,
    via: Option<String>,
    request: RequestOptions,
    page: Option<PageOptions>,
    select: SelectOptions,
    limits: LimitOptions,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WatchStateRequest {
    state: WatchState,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ListWatchesParams {
    /// Watches of every key; needs the admin capability.
    all: bool,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ListChecksParams {
    /// The `next_cursor` of the page before this one.
    cursor: Option<String>,
    /// Between 1 and 200.
    limit: Option<usize>,
}

fn compared(
    want: Vec<WantedPart>,
    select: &SelectOptions,
    page: Option<&PageOptions>,
) -> Result<Vec<WantedPart>, DomainError> {
    let extras = [
        (
            "read.page.capture",
            page.is_some_and(|page| !page.capture.is_empty()),
        ),
        (
            "read.page.full_page",
            page.is_some_and(|page| page.full_page),
        ),
        (
            "read.page.inline_screenshot",
            page.is_some_and(|page| page.inline_screenshot),
        ),
    ];
    if let Some((option, _)) = extras.into_iter().find(|(_, is_given)| *is_given) {
        return Err(DomainError::validation(
            option,
            "is not something a watch can compare",
        ));
    }
    if want.iter().any(|part| !COMPARED.contains(part)) {
        return Err(DomainError::validation(
            "read.want",
            "a watch compares text, markdown, html, metadata or links",
        ));
    }
    let options = usize::from(select.fields.is_some()) + usize::from(select.query.is_some());
    if want.len() + options > 1 {
        return Err(DomainError::validation(
            if want.is_empty() {
                "read.select"
            } else {
                "read.want"
            },
            "a watch compares exactly one thing: one part, select.fields or select.query",
        ));
    }
    if want.is_empty() && options == 0 {
        return Ok(vec![WantedPart::Text]);
    }
    Ok(want)
}

impl CreateWatchRequest {
    pub(crate) fn into_command(self, caller: Caller) -> Result<CreateWatchCommand, DomainError> {
        let WatchedRead {
            mut want,
            via,
            request,
            page,
            select,
            limits,
        } = self.read;
        if limits.max_age_seconds.is_some() {
            return Err(DomainError::validation(
                "read.limits.max_age_seconds",
                "does not apply to a watch: every check asks the site again",
            ));
        }
        let is_program = via
            .as_deref()
            .is_some_and(|via| via.starts_with("program:"));
        if !is_program {
            want = compared(want, &select, page.as_ref())?;
        }
        let read = to_value(ReadPageRequest {
            url: self.url.clone(),
            want,
            via,
            request,
            page,
            select,
            limits,
        })
        .map_err(|error| DomainError::validation("read", error.to_string()))?;
        Ok(CreateWatchCommand {
            caller,
            name: self.name,
            url: self.url,
            read,
            condition: self.condition,
            every_minutes: self.every_minutes,
            notify: self.notify,
        })
    }
}

fn hourly() -> u32 {
    60
}

fn watch_id(text: &str) -> Result<WatchId, DomainError> {
    text.parse()
        .map_err(|_| DomainError::not_found("watch", text))
}

#[utoipa::path(
    post,
    path = "/v1/watches",
    tag = "watches",
    request_body = CreateWatchRequest,
    responses(
        (status = 201, description = "The watch, after its first check", body = WatchDto),
        (status = 409, description = "The key has too many watches", body = ProblemBody),
        (status = 422, description = "Also when the address cannot be read now, or the condition compares a number and none was found: such a watch could never fire", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn create_watch(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<CreateWatchRequest>,
) -> ApiResult<Response> {
    let created = state
        .xplory
        .watching
        .create_watch
        .execute(request.into_command(caller)?)
        .await?;
    Ok(charged(StatusCode::CREATED, &created.watch, created.cost))
}

#[utoipa::path(
    get,
    path = "/v1/watches",
    tag = "watches",
    params(ListWatchesParams),
    responses((status = 200, description = "Your watches, oldest first", body = Listed<WatchDto>)),
    security(("key" = []))
)]
pub(crate) async fn list_watches(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiQuery(params): ApiQuery<ListWatchesParams>,
) -> ApiResult<Response> {
    let watches = state
        .xplory
        .watching
        .list_watches
        .execute(caller, params.all)
        .await?;
    Ok(charged(StatusCode::OK, &Listed::whole(watches), 0))
}

#[utoipa::path(
    get,
    path = "/v1/watches/{id}",
    tag = "watches",
    responses((status = 200, body = WatchDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn get_watch(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
) -> ApiResult<Response> {
    let watch = state
        .xplory
        .watching
        .get_watch
        .execute(caller, watch_id(&id)?)
        .await?;
    Ok(charged(StatusCode::OK, &watch, 0))
}

#[utoipa::path(
    delete,
    path = "/v1/watches/{id}",
    tag = "watches",
    responses((status = 204), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn remove_watch(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
) -> ApiResult<Response> {
    state
        .xplory
        .watching
        .remove_watch
        .execute(caller, watch_id(&id)?)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[utoipa::path(
    put,
    path = "/v1/watches/{id}/state",
    tag = "watches",
    request_body = WatchStateRequest,
    responses((status = 200, description = "A watch made active again is checked at once", body = WatchDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn set_watch_state(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
    ApiJson(request): ApiJson<WatchStateRequest>,
) -> ApiResult<Response> {
    let watch = state
        .xplory
        .watching
        .set_watch_state
        .execute(caller, watch_id(&id)?, request.state)
        .await?;
    Ok(charged(StatusCode::OK, &watch, 0))
}

#[utoipa::path(
    post,
    path = "/v1/watches/{id}/check",
    tag = "watches",
    responses((status = 200, description = "The watch after checking it now", body = WatchDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn check_watch(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
) -> ApiResult<Response> {
    let (watch, cost) = state
        .xplory
        .watching
        .check_watches
        .check_now(caller, watch_id(&id)?)
        .await?;
    Ok(charged(StatusCode::OK, &watch, cost))
}

#[utoipa::path(
    get,
    path = "/v1/watches/{id}/checks",
    tag = "watches",
    params(ListChecksParams),
    responses((status = 200, description = "What each check saw, newest first", body = Listed<WatchCheckDto>), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn list_checks(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
    ApiQuery(params): ApiQuery<ListChecksParams>,
) -> ApiResult<Response> {
    let checks = state
        .xplory
        .watching
        .list_checks
        .execute(caller, watch_id(&id)?, params.cursor, params.limit)
        .await?;
    Ok(charged(StatusCode::OK, &checks, 0))
}
