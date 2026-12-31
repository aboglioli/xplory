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
    AttachmentKind, GetAttachmentQuery, GetReadQuery, ListReadsQuery, ReadBatchDto,
    ReadPagesRequest, SnapshotQuery,
};
use xplory::reading::contract::{ReadDto, ReadPageRequest};

use super::admission::StoredBytes;
use super::problem::{ApiJson, ApiPath, ApiQuery, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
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
    path = "/v1/reads",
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
    params(("id" = String, Path, description = "The id of a read"), SnapshotQuery),
    responses((status = 200, description = "Original read, or one slice of a part retained with limits.snapshot_chars. With part, offset defaults to zero and max_chars to the remaining snapshot. No acquisition or additional cost.", body = ReadDto), (status = 404, body = ProblemBody), (status = 422, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn get_read(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(read_id): ApiPath<String>,
    ApiQuery(snapshot): ApiQuery<SnapshotQuery>,
) -> ApiResult<Response> {
    let read = state
        .xplory
        .reading
        .get_read
        .execute(GetReadQuery {
            caller,
            read_id,
            snapshot,
        })
        .await?;
    Ok(charged(StatusCode::OK, &read, 0))
}

#[utoipa::path(
    get,
    path = "/v1/reads/{id}/{attachment}",
    tag = "read",
    params(
        ("id" = String, Path, description = "The id of a read that asked for it in `select`"),
        ("attachment" = AttachmentKind, Path, description = "Named like its key in `select`"),
    ),
    responses(
        (status = 200, description = "The bytes as they were stored: a screenshot as an image, a file always as a download", content(
            (Vec<u8> = "image/png"),
            (Vec<u8> = "application/octet-stream"),
        )),
        (status = 404, description = "No such read, or it did not ask for this", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn get_attachment(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath((read_id, name)): ApiPath<(String, String)>,
) -> ApiResult<Response> {
    let attachment = state
        .xplory
        .reading
        .get_attachment
        .execute(GetAttachmentQuery {
            caller,
            read_id,
            name,
        })
        .await?;
    let shown = match attachment.kind {
        AttachmentKind::Screenshot => "inline",
        AttachmentKind::File => "attachment",
    };
    let ascii_name: String = attachment
        .name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    Ok((
        Extension(StoredBytes),
        [
            (CONTENT_TYPE, attachment.media_type),
            (
                CONTENT_DISPOSITION,
                format!("{shown}; filename=\"{ascii_name}\""),
            ),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (CONTENT_SECURITY_POLICY, "sandbox".to_owned()),
        ],
        attachment.bytes,
    )
        .into_response())
}
