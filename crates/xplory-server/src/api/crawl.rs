use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use xplory::access::contract::Caller;
use xplory::reading::application::{CrawlDto, CrawlRequest};

use super::problem::{ApiJson, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[utoipa::path(
    post,
    path = "/v1/crawl",
    tag = "read",
    params(("Idempotency-Key" = Option<String>, Header, description = "As in `POST /v1/batch`.")),
    request_body = CrawlRequest,
    responses(
        (status = 200, description = "The pages read, nearest to the first one first, and why the crawl ended", body = CrawlDto),
        (status = 401, body = ProblemBody),
        (status = 422, body = ProblemBody),
        (status = 429, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn crawl_site(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<CrawlRequest>,
) -> ApiResult<Response> {
    let crawl = state
        .xplory
        .reading
        .crawl_site
        .execute(caller, request)
        .await?;
    Ok(charged(StatusCode::OK, &crawl, crawl.cost))
}
