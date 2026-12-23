use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use xplory::access::contract::Caller;
use xplory::kernel::DomainError;

use super::{ApiState, Problem};

const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");
const REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");
const KEPT_FOR: Duration = Duration::from_secs(24 * 3600);
const MAX_KEPT: usize = 2_000;
const MAX_KEY_CHARS: usize = 255;

pub(crate) struct IdempotentAnswers {
    max_body_bytes: usize,
    answer_by_request: Mutex<HashMap<(String, String), Answer>>,
}

enum Answer {
    Running { fingerprint: [u8; 32] },
    Kept(KeptAnswer),
}

#[derive(Clone)]
struct KeptAnswer {
    fingerprint: [u8; 32],
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
    kept_at: Instant,
}

enum Admitted {
    First,
    Replayed(KeptAnswer),
    StillRunning,
    Different,
}

struct RunningRequest {
    answers: Arc<IdempotentAnswers>,
    request: (String, String),
    is_settled: bool,
}

impl IdempotentAnswers {
    pub(crate) fn new(max_body_bytes: usize) -> Self {
        Self {
            max_body_bytes,
            answer_by_request: Mutex::new(HashMap::new()),
        }
    }

    fn admit(&self, request: &(String, String), fingerprint: [u8; 32]) -> Admitted {
        let Ok(mut answers) = self.answer_by_request.lock() else {
            return Admitted::First;
        };
        answers.retain(|_, answer| match answer {
            Answer::Running { .. } => true,
            Answer::Kept(kept) => kept.kept_at.elapsed() < KEPT_FOR,
        });
        match answers.get(request) {
            Some(Answer::Running { fingerprint: known }) if *known == fingerprint => {
                Admitted::StillRunning
            }
            Some(Answer::Kept(kept)) if kept.fingerprint == fingerprint => {
                Admitted::Replayed(kept.clone())
            }
            Some(_) => Admitted::Different,
            None => {
                if answers.len() >= MAX_KEPT {
                    let oldest = answers
                        .iter()
                        .filter_map(|(request, answer)| match answer {
                            Answer::Kept(kept) => Some((request.clone(), kept.kept_at)),
                            Answer::Running { .. } => None,
                        })
                        .min_by_key(|(_, kept_at)| *kept_at);
                    if let Some((oldest, _)) = oldest {
                        answers.remove(&oldest);
                    }
                }
                answers.insert(request.clone(), Answer::Running { fingerprint });
                Admitted::First
            }
        }
    }

    fn settle(&self, request: &(String, String), answer: Option<KeptAnswer>) {
        let Ok(mut answers) = self.answer_by_request.lock() else {
            return;
        };
        match answer {
            Some(kept) => answers.insert(request.clone(), Answer::Kept(kept)),
            None => answers.remove(request),
        };
    }
}

impl Drop for RunningRequest {
    fn drop(&mut self) {
        if !self.is_settled {
            self.answers.settle(&self.request, None);
        }
    }
}

pub(crate) async fn once_per_key(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    request: Request,
    next: Next,
) -> Response {
    let Some(key) = request.headers().get(IDEMPOTENCY_KEY).cloned() else {
        return next.run(request).await;
    };
    let key = match key.to_str() {
        Ok(key) if !key.trim().is_empty() && key.len() <= MAX_KEY_CHARS => key.trim().to_owned(),
        _ => {
            return Problem(DomainError::validation(
                "Idempotency-Key",
                format!("must be between 1 and {MAX_KEY_CHARS} visible characters"),
            ))
            .into_response();
        }
    };
    let answers = Arc::clone(&state.idempotent);
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, answers.max_body_bytes).await else {
        return Problem(DomainError::validation(
            "body",
            "is larger than this server accepts",
        ))
        .into_response();
    };
    let mut hasher = Sha256::new();
    hasher.update(parts.uri.path().as_bytes());
    hasher.update([0]);
    hasher.update(&body);
    let fingerprint: [u8; 32] = hasher.finalize().into();
    let request = (caller.key_id().to_string(), key);
    match answers.admit(&request, fingerprint) {
        Admitted::First => {}
        Admitted::Replayed(kept) => {
            let mut response = (kept.status, kept.body).into_response();
            *response.headers_mut() = kept.headers;
            response
                .headers_mut()
                .insert(REPLAYED, HeaderValue::from_static("true"));
            return response;
        }
        Admitted::StillRunning => {
            return Problem(DomainError::conflict(
                "a request with this Idempotency-Key is still running; wait for it",
            ))
            .into_response();
        }
        Admitted::Different => {
            return Problem(DomainError::validation(
                "Idempotency-Key",
                "was already used with a different request; use a new key",
            ))
            .into_response();
        }
    }
    let mut running = RunningRequest {
        answers: Arc::clone(&answers),
        request,
        is_settled: false,
    };
    let response = next.run(Request::from_parts(parts, Body::from(body))).await;
    if !response.status().is_success() {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(body) = to_bytes(body, usize::MAX).await else {
        return Problem(DomainError::unavailable("the answer could not be written"))
            .into_response();
    };
    answers.settle(
        &running.request,
        Some(KeptAnswer {
            fingerprint,
            status: parts.status,
            headers: parts.headers.clone(),
            body: body.clone(),
            kept_at: Instant::now(),
        }),
    );
    running.is_settled = true;
    Response::from_parts(parts, Body::from(body))
}
