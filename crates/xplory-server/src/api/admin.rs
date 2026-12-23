use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use xplory::access::application::{IssueKeyCommand, IssuedKeyDto, KeyDto, RevokeKeyCommand};
use xplory::access::contract::{Caller, Capability};
use xplory::browsing::application::ImportProfileCommand;
use xplory::kernel::Listed;

use super::problem::{ApiJson, ApiPath, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct IssueKeyRequest {
    name: String,
    capabilities: Vec<Capability>,
    /// The profiles this key may browse with; needs the profile capability.
    #[serde(default)]
    profiles: Vec<String>,
    #[serde(default = "default_requests_per_minute")]
    requests_per_minute: u32,
    #[serde(default = "default_concurrent_requests")]
    concurrent_requests: u32,
    /// Cost units a day; 0 means no limit.
    #[serde(default)]
    daily_cost: u64,
    expires_at: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ImportedProfile {
    name: String,
    /// How many cookies the profile now holds.
    cookies: usize,
}

/// The cookies a profile starts with: a browser storage state, or the list alone.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(untagged)]
pub(crate) enum ProfileCookiesRequest {
    StorageState(ProfileStorageState),
    Cookies(Vec<ProfileCookie>),
}

/// The file a browser automation tool saves as its storage state. Only `cookies` is read.
#[derive(Debug, Deserialize, ToSchema)]
pub(crate) struct ProfileStorageState {
    cookies: Vec<ProfileCookie>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub(crate) struct ProfileCookie {
    name: String,
    value: String,
    /// The host the cookie belongs to; a leading dot includes its subdomains.
    domain: String,
    /// `/` when left out.
    #[serde(default)]
    path: Option<String>,
    /// Seconds since 1970. Without it the cookie lasts for the session.
    #[serde(default)]
    expires: Option<f64>,
    /// Also accepted as `httpOnly`.
    #[serde(default, alias = "httpOnly")]
    http_only: bool,
    #[serde(default)]
    secure: bool,
    /// `Strict`, `Lax` or `None`. Also accepted as `sameSite`.
    #[serde(default, alias = "sameSite")]
    same_site: Option<String>,
}

impl ProfileCookiesRequest {
    fn into_cookies_json(self) -> String {
        let (Self::StorageState(ProfileStorageState { cookies }) | Self::Cookies(cookies)) = self;
        let cookies: Vec<Value> = cookies
            .into_iter()
            .map(|cookie| {
                json!({
                    "name": cookie.name,
                    "value": cookie.value,
                    "domain": cookie.domain,
                    "path": cookie.path.unwrap_or_else(|| "/".to_owned()),
                    "expires": cookie
                        .expires
                        .filter(|expires| *expires > 0.0)
                        .map(|expires| expires as i64),
                    "http_only": cookie.http_only,
                    "secure": cookie.secure,
                    "same_site": cookie.same_site,
                })
            })
            .collect();
        Value::Array(cookies).to_string()
    }
}

#[utoipa::path(
    get,
    path = "/v1/keys",
    tag = "admin",
    responses((status = 200, body = Listed<KeyDto>), (status = 403, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn list_keys(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Response> {
    caller.require(Capability::Admin)?;
    let keys = state.xplory.access.list_keys.execute().await?;
    Ok(charged(StatusCode::OK, &Listed::whole(keys), 0))
}

#[utoipa::path(
    post,
    path = "/v1/keys",
    tag = "admin",
    request_body = IssueKeyRequest,
    responses(
        (status = 201, description = "The key and its token, which is shown only this once", body = IssuedKeyDto),
        (status = 403, body = ProblemBody),
        (status = 422, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn issue_key(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<IssueKeyRequest>,
) -> ApiResult<Response> {
    caller.require(Capability::Admin)?;
    let issued = state
        .xplory
        .access
        .issue_key
        .execute(IssueKeyCommand {
            name: request.name,
            capabilities: request
                .capabilities
                .iter()
                .map(|capability| capability.as_str().to_owned())
                .collect(),
            profiles: request.profiles,
            requests_per_minute: request.requests_per_minute,
            concurrent_requests: request.concurrent_requests,
            daily_cost: request.daily_cost,
            expires_at: request.expires_at,
        })
        .await?;
    Ok(charged(StatusCode::CREATED, &issued, 0))
}

#[utoipa::path(
    delete,
    path = "/v1/keys/{id}",
    tag = "admin",
    params(("id" = String, Path, description = "The id of a key")),
    responses((status = 200, description = "The key, now revoked", body = KeyDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn revoke_key(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(key_id): ApiPath<String>,
) -> ApiResult<Response> {
    caller.require(Capability::Admin)?;
    let key = state
        .xplory
        .access
        .revoke_key
        .execute(RevokeKeyCommand { key_id })
        .await?;
    Ok(charged(StatusCode::OK, &key, 0))
}

#[utoipa::path(
    get,
    path = "/v1/profiles",
    tag = "admin",
    responses((status = 200, description = "The names of the stored browser profiles", body = Listed<String>)),
    security(("key" = []))
)]
pub(crate) async fn list_profiles(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Response> {
    let profiles = state.xplory.browsing.list_profiles.execute(caller).await?;
    Ok(charged(StatusCode::OK, &Listed::whole(profiles), 0))
}

#[utoipa::path(
    put,
    path = "/v1/profiles/{name}",
    tag = "admin",
    params(("name" = String, Path, description = "Lowercase letters, digits and dashes")),
    request_body = ProfileCookiesRequest,
    responses((status = 200, body = ImportedProfile), (status = 422, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn import_profile(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(name): ApiPath<String>,
    ApiJson(request): ApiJson<ProfileCookiesRequest>,
) -> ApiResult<Response> {
    let imported = state
        .xplory
        .browsing
        .import_profile
        .execute(ImportProfileCommand {
            caller,
            name: name.clone(),
            cookies_json: request.into_cookies_json(),
        })
        .await?;
    Ok(charged(
        StatusCode::OK,
        &ImportedProfile {
            name,
            cookies: imported,
        },
        0,
    ))
}

#[utoipa::path(
    delete,
    path = "/v1/profiles/{name}",
    tag = "admin",
    params(("name" = String, Path, description = "The name of a profile")),
    responses((status = 204), (status = 403, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn remove_profile(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(name): ApiPath<String>,
) -> ApiResult<StatusCode> {
    state
        .xplory
        .browsing
        .remove_profile
        .execute(caller, name)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn default_requests_per_minute() -> u32 {
    60
}

fn default_concurrent_requests() -> u32 {
    4
}
