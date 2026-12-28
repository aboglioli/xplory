use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::header::{CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use utoipa::ToSchema;
use xplory::kernel::{DomainError, RetryAdvice, unreadable_input};
use xplory::reading::application::{FailureCodeDto, FailureDto, FieldErrorDto};

use super::unique_keys::refuse_repeated_keys;

const TYPE_BASE: &str = "https://github.com/aboglioli/xplory/blob/main/README.md#errors";

#[derive(Debug)]
pub(crate) struct Problem(pub(crate) DomainError);

/// A request this server did not carry out, as RFC 9457 problem details. `code`, `detail` and
/// `retry` mean the same as in the `failure` of an answer.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ProblemBody {
    /// A URI that names the kind of problem.
    #[serde(rename = "type")]
    kind: String,
    title: String,
    /// The HTTP status of this answer.
    status: u16,
    /// One sentence for a person.
    detail: String,
    code: FailureCodeDto,
    /// What to do next.
    retry: RetryAdvice,
    /// How long to wait before trying again; also sent as `Retry-After`.
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_seconds: Option<u64>,
    /// The fields of the request that were refused.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<FieldErrorDto>,
}

pub(crate) struct ApiJson<T>(pub(crate) T);

pub(crate) struct ApiPath<T>(pub(crate) T);

pub(crate) struct ApiQuery<T>(pub(crate) T);

impl From<DomainError> for Problem {
    fn from(error: DomainError) -> Self {
        Self(error)
    }
}

impl Problem {
    pub(crate) fn status(&self) -> StatusCode {
        match &self.0 {
            DomainError::Validation { .. } => StatusCode::UNPROCESSABLE_ENTITY,
            DomainError::NotFound { .. } => StatusCode::NOT_FOUND,
            DomainError::Conflict(_) => StatusCode::CONFLICT,
            DomainError::Forbidden(_) => StatusCode::FORBIDDEN,
            DomainError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            DomainError::Limited { .. } => StatusCode::TOO_MANY_REQUESTS,
            DomainError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = self.status();
        let failure = FailureDto::of(&self.0);
        let code = self.0.code().as_str();
        let body = ProblemBody {
            kind: format!("{TYPE_BASE}-{code}"),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            detail: failure.detail,
            code: failure.code,
            retry: failure.retry,
            retry_after_seconds: failure.retry_after_seconds,
            errors: failure.errors,
        };
        let mut response = (status, Json(body)).into_response();
        let headers = response.headers_mut();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        match &self.0 {
            DomainError::Unauthorized(_) => {
                headers.insert(
                    WWW_AUTHENTICATE,
                    HeaderValue::from_static("Bearer realm=\"xplory\""),
                );
            }
            DomainError::Limited { retry_after, .. } => {
                headers.insert(RETRY_AFTER, HeaderValue::from(retry_after.as_secs().max(1)));
            }
            _ => {}
        }
        response
    }
}

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for ApiJson<T> {
    type Rejection = Problem;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (parts, body) = request.into_parts();
        let bytes = Bytes::from_request(Request::from_parts(parts.clone(), body), state)
            .await
            .map_err(|rejection| Problem(DomainError::validation("body", rejection.body_text())))?;
        let request = Request::from_parts(parts, Body::from(bytes.clone()));
        let read = Json::<T>::from_request(request, state).await;
        if let Err(rejection @ JsonRejection::MissingJsonContentType(_)) = &read {
            let message = rejection.body_text();
            return Err(Problem(DomainError::validation("content-type", message)));
        }
        refuse_repeated_keys(&bytes).map_err(Problem)?;
        match read {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => Err(Problem(body_problem(&rejection.body_text()))),
        }
    }
}

fn body_problem(rejection: &str) -> DomainError {
    let reason = rejection
        .split_once("into the target type: ")
        .or_else(|| rejection.split_once("Failed to parse the request body as JSON: "))
        .map_or(rejection, |(_, reason)| reason);
    let reason = reason
        .rsplit_once(" at line ")
        .map_or(reason, |(reason, _)| reason);
    let path = reason.split_once(": ").filter(|(path, _)| {
        !path.is_empty()
            && path
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.[]".contains(c))
    });
    match path {
        Some((path, reason)) => unreadable_input(Some(path), reason),
        None => unreadable_input(None, reason),
    }
}

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for ApiPath<T> {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match axum::extract::Path::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Path(value)) => Ok(Self(value)),
            Err(rejection) => Err(Problem(DomainError::validation(
                "path",
                PathRejection::body_text(&rejection),
            ))),
        }
    }
}

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match axum::extract::Query::<T>::from_request_parts(parts, state).await {
            Ok(axum::extract::Query(value)) => Ok(Self(value)),
            Err(rejection) => Err(Problem(DomainError::validation(
                "query",
                QueryRejection::body_text(&rejection),
            ))),
        }
    }
}
