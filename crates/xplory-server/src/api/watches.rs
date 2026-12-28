use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, to_value};
use utoipa::{IntoParams, ToSchema};
use xplory::access::contract::Caller;
use xplory::kernel::{DomainError, Listed};
use xplory::reading::application::{
    Asked, AskedWith, LimitOptions, PageOptions, PartDto, ReadPageRequest, RequestOptions,
    ScopeOptions, SelectOptions, given_group, group,
};
use xplory::watching::application::{CreateWatchCommand, WatchCheckDto, WatchDto, WatchState};
use xplory::watching::contract::WatchId;
use xplory::watching::domain::{WatchCondition, WatchedSource};

use super::problem::{ApiJson, ApiPath, ApiQuery, ProblemBody};
use super::{ApiResult, ApiState, charged};

const COMPARED: [PartDto; 7] = [
    PartDto::Text,
    PartDto::Markdown,
    PartDto::Html,
    PartDto::Metadata,
    PartDto::Links,
    PartDto::Fields,
    PartDto::Matches,
];

/// What to check on a schedule, and what makes a check worth telling you. It either reads an address (`url`, with `read`
/// to say how) or runs a stored program (`run`).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateWatchRequest {
    #[serde(default)]
    #[schema(example = "https://shop.example/product/1")]
    url: Option<String>,
    /// Shown in notices. The address or the name of the program without it.
    #[serde(default)]
    name: Option<String>,
    #[serde(default, deserialize_with = "given_group")]
    #[schema(nullable = false)]
    read: Option<WatchedRead>,
    #[serde(default, deserialize_with = "given_group")]
    #[schema(nullable = false)]
    run: Option<WatchedRun>,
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

/// How the address is read at every check, with the groups of `POST /v1/reads`. `select` asks for exactly one of `text`,
/// `markdown`, `html`, `metadata`, `links`, `fields` or `matches`, and that is what is compared; without it, `text`. To
/// follow a number, such as a price, take one field.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct WatchedRead {
    #[serde(deserialize_with = "group")]
    request: RequestOptions,
    #[serde(deserialize_with = "group")]
    page: PageOptions,
    #[serde(deserialize_with = "group")]
    scope: ScopeOptions,
    #[serde(deserialize_with = "group")]
    select: SelectOptions,
    #[serde(deserialize_with = "group")]
    limits: LimitOptions,
}

/// A stored program to run at every check; what it returns is what is compared.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WatchedRun {
    #[schema(pattern = "^[a-z][a-z0-9_-]{0,63}$", min_length = 1, max_length = 64)]
    program: String,
    /// Any JSON, passed to the program.
    #[serde(default)]
    #[schema(value_type = Value)]
    input: Value,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChangeWatchRequest {
    /// `paused` stops the checks and keeps the watch; `active` checks it at once and goes on.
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

impl CreateWatchRequest {
    pub(crate) fn into_command(self, caller: Caller) -> Result<CreateWatchCommand, DomainError> {
        let source = match (self.url, self.read, self.run) {
            (Some(url), read, None) => read.unwrap_or_default().into_source(url)?,
            (None, None, Some(run)) => WatchedSource::Program {
                name: run.program,
                input: run.input,
            },
            (None, _, None) => {
                return Err(DomainError::missing(
                    "url",
                    "say what to watch: an address in url, or a stored program in run",
                ));
            }
            (url, _, Some(_)) => {
                return Err(DomainError::contradiction(
                    "run",
                    if url.is_some() { "url" } else { "read" },
                    "does not go with url or read: the program decides what to read, and run.input can carry an address",
                ));
            }
        };
        Ok(CreateWatchCommand {
            caller,
            name: self.name,
            source,
            condition: self.condition,
            every_minutes: self.every_minutes,
            notify: self.notify,
        })
    }
}

impl WatchedRead {
    fn into_source(self, url: String) -> Result<WatchedSource, DomainError> {
        if self.limits.max_age_seconds.is_some() {
            return Err(DomainError::validation(
                "read.limits.max_age_seconds",
                "does not apply to a watch: every check asks the site again",
            ));
        }
        let read = ReadPageRequest {
            url: url.clone(),
            request: self.request,
            page: self.page,
            scope: self.scope,
            select: compared(self.select)?,
            limits: self.limits,
        };
        Ok(WatchedSource::Page {
            address: url,
            request: to_value(read)
                .map_err(|error| DomainError::validation("read", error.to_string()))?,
        })
    }
}

fn compared(select: SelectOptions) -> Result<SelectOptions, DomainError> {
    match select.parts().as_slice() {
        [] => Ok(SelectOptions {
            text: Some(AskedWith::Plainly(Asked)),
            ..SelectOptions::default()
        }),
        [part] if COMPARED.contains(part) => Ok(select),
        _ => Err(DomainError::validation(
            "read.select",
            "a watch compares exactly one of text, markdown, html, metadata, links, fields or matches",
        )),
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
        (status = 422, description = "Also when the address cannot be read or the program fails now, or the condition compares a number and none was found: such a watch could never fire", body = ProblemBody),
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
    patch,
    path = "/v1/watches/{id}",
    tag = "watches",
    request_body = ChangeWatchRequest,
    responses((status = 200, description = "A watch made active again is checked at once", body = WatchDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn change_watch(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(id): ApiPath<String>,
    ApiJson(request): ApiJson<ChangeWatchRequest>,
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
    path = "/v1/watches/{id}/checks",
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
