use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use utoipa::IntoParams;
use xplory::access::contract::Caller;
use xplory::reading::application::{
    GetReadQuery, ListReadsQuery, ReadBatchDto, ReadDto, ReadPageRequest, ReadPagesRequest,
};

use super::problem::{ApiJson, ApiPath, ApiQuery, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ListReadsParams {
    /// Only reads recorded before this RFC 3339 instant.
    before: Option<String>,
    limit: Option<usize>,
    /// Reads of every key; needs the admin capability.
    all: bool,
}

#[utoipa::path(
    post,
    path = "/v1/read",
    tag = "read",
    request_body = ReadPageRequest,
    responses(
        (status = 200, description = "The read, whether it succeeded (`ok`) or the page could not be read (`failure`)", body = ReadDto),
        (status = 401, body = ProblemBody),
        (status = 403, body = ProblemBody),
        (status = 422, body = ProblemBody),
        (status = 429, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn read_page(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<ReadPageRequest>,
) -> ApiResult<Response> {
    let read = state
        .xplory
        .reading
        .read_page
        .execute(request.into_command(caller))
        .await?;
    Ok(charged(StatusCode::OK, &read, read.cost))
}

#[utoipa::path(
    post,
    path = "/v1/reads",
    tag = "read",
    request_body = ReadPagesRequest,
    responses(
        (status = 200, description = "One entry per read, in the order asked: the read, or why that one request was refused", body = ReadBatchDto),
        (status = 401, body = ProblemBody),
        (status = 422, body = ProblemBody),
        (status = 429, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn read_pages(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<ReadPagesRequest>,
) -> ApiResult<Response> {
    let batch = state
        .xplory
        .reading
        .read_pages
        .execute(caller, request)
        .await?;
    Ok(charged(StatusCode::OK, &batch, batch.cost))
}

#[utoipa::path(
    get,
    path = "/v1/reads",
    tag = "read",
    params(ListReadsParams),
    responses((status = 200, description = "Past reads, newest first, without their content", body = [ReadDto]), (status = 401, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn list_reads(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiQuery(params): ApiQuery<ListReadsParams>,
) -> ApiResult<Response> {
    let reads = state
        .xplory
        .reading
        .list_reads
        .execute(ListReadsQuery {
            caller,
            before: params.before,
            limit: params.limit,
            should_include_every_key: params.all,
        })
        .await?;
    Ok(charged(StatusCode::OK, &reads, 0))
}

#[utoipa::path(
    get,
    path = "/v1/reads/{id}",
    tag = "read",
    params(("id" = String, Path, description = "The id of a read")),
    responses((status = 200, description = "A past read with its stored content", body = ReadDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn get_read(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(read_id): ApiPath<String>,
) -> ApiResult<Response> {
    let read = state
        .xplory
        .reading
        .get_read
        .execute(GetReadQuery { caller, read_id })
        .await?;
    Ok(charged(StatusCode::OK, &read, 0))
}
