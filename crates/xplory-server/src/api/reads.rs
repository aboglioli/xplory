use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::{
    CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa::IntoParams;
use xplory::access::contract::Caller;
use xplory::kernel::Listed;
use xplory::reading::application::{
    AttachmentKind, GetAttachmentQuery, GetReadQuery, ListReadsQuery, ReadBatchDto, ReadDto,
    ReadPageRequest, ReadPagesRequest,
};

use super::admission::StoredBytes;
use super::problem::{ApiJson, ApiPath, ApiQuery, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ListReadsParams {
    /// The `next_cursor` of the page before this one.
    cursor: Option<String>,
    /// Between 1 and 200.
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
    path = "/v1/batch",
    tag = "read",
    params(("Idempotency-Key" = Option<String>, Header, description = "Any text of your own, up to 255 characters. A repeat with the same key and the same body gets the first answer back with `Idempotent-Replayed: true` and costs nothing; the same key with another body is refused. Answers are kept for a day, in the memory of this process.")),
    request_body = ReadPagesRequest,
    responses(
        (status = 200, description = "One answer per read, in the order asked; each has its own `ok`", body = ReadBatchDto),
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
    responses((status = 200, description = "Past reads, newest first, without their content", body = Listed<ReadDto>), (status = 401, body = ProblemBody)),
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
            cursor: params.cursor,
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

#[utoipa::path(
    get,
    path = "/v1/reads/{id}/screenshot",
    tag = "read",
    params(("id" = String, Path, description = "The id of a read that asked for `screenshot`")),
    responses(
        (status = 200, description = "The image", content_type = "image/png", body = Vec<u8>),
        (status = 404, description = "No such read, or it has no screenshot", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn get_screenshot(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(read_id): ApiPath<String>,
) -> ApiResult<Response> {
    let image = state
        .xplory
        .reading
        .get_attachment
        .execute(GetAttachmentQuery {
            caller,
            read_id,
            kind: AttachmentKind::Screenshot,
        })
        .await?;
    Ok(([(CONTENT_TYPE, image.media_type)], image.bytes).into_response())
}

#[utoipa::path(
    get,
    path = "/v1/reads/{id}/file",
    tag = "read",
    params(("id" = String, Path, description = "The id of a read that asked for `file`")),
    responses(
        (status = 200, description = "The file as the site sent it, always as a download", content_type = "application/octet-stream", body = Vec<u8>),
        (status = 404, description = "No such read, or it has no file", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn get_file(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(read_id): ApiPath<String>,
) -> ApiResult<Response> {
    let file = state
        .xplory
        .reading
        .get_attachment
        .execute(GetAttachmentQuery {
            caller,
            read_id,
            kind: AttachmentKind::File,
        })
        .await?;
    let ascii_name: String = file
        .name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    Ok((
        Extension(StoredBytes),
        [
            (CONTENT_TYPE, file.media_type),
            (
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"{ascii_name}\""),
            ),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (CONTENT_SECURITY_POLICY, "sandbox".to_owned()),
        ],
        file.bytes,
    )
        .into_response())
}
