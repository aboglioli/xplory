use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use xplory::access::contract::Caller;
use xplory::search::application::{SearchDto, SearchWebRequest};

use super::problem::{ApiJson, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[utoipa::path(
    post,
    path = "/v1/search",
    tag = "search",
    request_body = SearchWebRequest,
    responses(
        (status = 200, body = SearchDto),
        (status = 401, body = ProblemBody),
        (status = 422, body = ProblemBody),
        (status = 503, description = "Search is not configured or the search engine did not answer", body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn search_web(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<SearchWebRequest>,
) -> ApiResult<Response> {
    let found = state
        .xplory
        .search
        .execute(request.into_command(caller))
        .await?;
    Ok(charged(StatusCode::OK, &found, found.cost))
}
