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
const MAX_KEPT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ANSWER_BYTES: usize = MAX_KEPT_BYTES / 4;
const MAX_KEY_CHARS: usize = 255;

pub(crate) struct IdempotentAnswers {
    max_body_bytes: usize,
    shelf: Mutex<Shelf>,
}

struct Shelf {
    answer_by_request: HashMap<(String, String), Answer>,
    max_answers: usize,
    max_bytes: usize,
}

enum Answer {
    Running { fingerprint: [u8; 32] },
    Kept(KeptAnswer),
}

#[derive(Clone)]
struct KeptAnswer {
    fingerprint: [u8; 32],
    kept_at: Instant,
    answer: Option<WholeAnswer>,
}

#[derive(Clone)]
struct WholeAnswer {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

enum Admitted {
    First,
    Replayed(WholeAnswer),
    TooLargeToReplay,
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
            shelf: Mutex::new(Shelf::new(MAX_KEPT, MAX_KEPT_BYTES)),
        }
    }

    fn admit(&self, request: &(String, String), fingerprint: [u8; 32]) -> Admitted {
        let Ok(mut shelf) = self.shelf.lock() else {
            return Admitted::First;
        };
        let answers = &mut shelf.answer_by_request;
        answers.retain(|_, answer| match answer {
            Answer::Running { .. } => true,
            Answer::Kept(kept) => kept.kept_at.elapsed() < KEPT_FOR,
        });
        match answers.get(request) {
            Some(Answer::Running { fingerprint: known }) if *known == fingerprint => {
                Admitted::StillRunning
            }
            Some(Answer::Kept(kept)) if kept.fingerprint == fingerprint => kept
                .answer
                .clone()
                .map_or(Admitted::TooLargeToReplay, Admitted::Replayed),
            Some(_) => Admitted::Different,
            None => {
                shelf.put(request.clone(), Answer::Running { fingerprint });
                Admitted::First
            }
        }
    }

    fn settle(&self, request: &(String, String), answer: Option<KeptAnswer>) {
        let Ok(mut shelf) = self.shelf.lock() else {
            return;
        };
        match answer {
            Some(kept) => shelf.put(request.clone(), Answer::Kept(kept)),
            None => {
                shelf.answer_by_request.remove(request);
            }
        }
    }
}

impl Shelf {
    fn new(max_answers: usize, max_bytes: usize) -> Self {
        Self {
            answer_by_request: HashMap::new(),
            max_answers,
            max_bytes,
        }
    }

    fn put(&mut self, request: (String, String), answer: Answer) {
        let bytes = answer.bytes();
        self.answer_by_request.remove(&request);
        while self.answer_by_request.len() >= self.max_answers
            || self.bytes().saturating_add(bytes) > self.max_bytes
        {
            let Some(oldest) = self.oldest() else {
                break;
            };
            self.answer_by_request.remove(&oldest);
        }
        self.answer_by_request.insert(request, answer);
    }

    fn bytes(&self) -> usize {
        self.answer_by_request.values().map(Answer::bytes).sum()
    }

    fn oldest(&self) -> Option<(String, String)> {
        self.answer_by_request
            .iter()
            .filter_map(|(request, answer)| match answer {
                Answer::Kept(kept) => Some((request, kept.kept_at)),
                Answer::Running { .. } => None,
            })
            .min_by_key(|(_, kept_at)| *kept_at)
            .map(|(request, _)| request.clone())
    }
}

impl Answer {
    fn bytes(&self) -> usize {
        match self {
            Self::Kept(KeptAnswer {
                answer: Some(whole),
                ..
            }) => whole.body.len(),
            _ => 0,
        }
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
        Admitted::TooLargeToReplay => {
            return Problem(DomainError::conflict(
                "the request with this Idempotency-Key already ran, and its answer was too large to keep; what it read is in GET /v1/reads",
            ))
            .into_response();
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
            kept_at: Instant::now(),
            answer: (body.len() <= MAX_ANSWER_BYTES).then(|| WholeAnswer {
                status: parts.status,
                headers: parts.headers.clone(),
                body: body.clone(),
            }),
        }),
    );
    running.is_settled = true;
    Response::from_parts(parts, Body::from(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> (String, String) {
        ("key".to_owned(), name.to_owned())
    }

    fn kept(bytes: usize) -> Answer {
        Answer::Kept(KeptAnswer {
            fingerprint: [0; 32],
            kept_at: Instant::now(),
            answer: Some(WholeAnswer {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: Bytes::from(vec![b'x'; bytes]),
            }),
        })
    }

    #[test]
    fn the_oldest_answers_leave_when_the_bytes_run_out() {
        let mut shelf = Shelf::new(10, 100);
        for (name, bytes) in [("a", 40), ("b", 40), ("c", 60)] {
            shelf.put(named(name), kept(bytes));
        }
        assert!(!shelf.answer_by_request.contains_key(&named("a")));
        assert!(shelf.answer_by_request.contains_key(&named("b")));
        assert_eq!(shelf.bytes(), 100);
    }

    #[test]
    fn a_running_request_is_never_forgotten_to_make_room() {
        let mut shelf = Shelf::new(1, 100);
        let running = Answer::Running {
            fingerprint: [0; 32],
        };
        shelf.put(named("running"), running);
        shelf.put(named("kept"), kept(10));
        assert_eq!(shelf.answer_by_request.len(), 2);
    }

    #[test]
    fn an_answer_too_large_to_keep_is_remembered_without_its_body() {
        let answers = IdempotentAnswers::new(1024);
        let request = named("large");
        assert!(matches!(answers.admit(&request, [1; 32]), Admitted::First));
        answers.settle(
            &request,
            Some(KeptAnswer {
                fingerprint: [1; 32],
                kept_at: Instant::now(),
                answer: None,
            }),
        );
        assert!(matches!(
            answers.admit(&request, [1; 32]),
            Admitted::TooLargeToReplay
        ));
        assert!(matches!(
            answers.admit(&request, [2; 32]),
            Admitted::Different
        ));
    }
}
