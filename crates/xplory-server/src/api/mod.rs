mod admin;
mod admission;
mod crawl;
mod idempotency;
mod mcp;
mod meta;
mod problem;
mod reads;
mod scripts;
mod search;
mod sessions;
mod watches;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Serialize;
use xplory::Xplory;
use xplory::access::contract::Cost;

pub(crate) use idempotency::IdempotentAnswers;
pub(crate) use problem::Problem;

pub(crate) type ApiResult<T> = Result<T, Problem>;

#[derive(Clone)]
pub(crate) struct ApiState {
    pub(crate) xplory: Arc<Xplory>,
    pub(crate) is_auth_required: bool,
    pub(crate) request_timeout: Duration,
    pub(crate) session_cost: Cost,
    pub(crate) metrics: Arc<Metrics>,
    pub(crate) idempotent: Arc<IdempotentAnswers>,
}

#[derive(Default)]
pub(crate) struct Metrics {
    requests: AtomicU64,
    refused: AtomicU64,
    failed: AtomicU64,
    cost: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Spent(pub(crate) u64);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Enveloped;

impl Metrics {
    pub(crate) fn record(&self, status: StatusCode, cost: u64) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if status.is_client_error() {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        if status.is_server_error() {
            self.failed.fetch_add(1, Ordering::Relaxed);
        }
        self.cost.fetch_add(cost, Ordering::Relaxed);
    }

    pub(crate) fn render(&self) -> String {
        let line = |name: &str, help: &str, value: &AtomicU64| {
            format!(
                "# HELP {name} {help}\n# TYPE {name} counter\n{name} {}\n",
                value.load(Ordering::Relaxed)
            )
        };
        [
            line(
                "xplory_requests_total",
                "Requests answered under /v1.",
                &self.requests,
            ),
            line(
                "xplory_requests_refused_total",
                "Requests answered with a 4xx status.",
                &self.refused,
            ),
            line(
                "xplory_requests_failed_total",
                "Requests answered with a 5xx status.",
                &self.failed,
            ),
            line(
                "xplory_cost_units_total",
                "Cost units charged to keys.",
                &self.cost,
            ),
        ]
        .concat()
    }
}

pub(crate) fn charged<T: Serialize>(status: StatusCode, body: &T, cost: u64) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.extensions_mut().insert(Spent(cost));
    response
}

pub(crate) fn router(state: ApiState, max_body_bytes: usize) -> Router {
    let retried_safely = Router::new()
        .route("/batch", post(reads::read_pages))
        .route("/run", post(scripts::run_script))
        .route("/crawl", post(crawl::crawl_site))
        .route_layer(from_fn_with_state(state.clone(), idempotency::once_per_key));
    let versioned = Router::new()
        .route("/read", post(reads::read_page))
        .route("/reads", get(reads::list_reads))
        .merge(retried_safely)
        .route("/reads/{id}", get(reads::get_read))
        .route("/reads/{id}/screenshot", get(reads::get_screenshot))
        .route("/reads/{id}/file", get(reads::get_file))
        .route("/search", post(search::search_web))
        .route("/run/api", get(scripts::script_api))
        .route("/programs", get(scripts::list_programs))
        .route(
            "/programs/{name}",
            get(scripts::get_program)
                .put(scripts::save_program)
                .delete(scripts::remove_program),
        )
        .route(
            "/sessions",
            get(sessions::list_sessions).post(sessions::open_session),
        )
        .route("/sessions/{id}", delete(sessions::close_session))
        .route("/sessions/{id}/steps", post(sessions::run_step))
        .route("/sessions/{id}/read", post(sessions::read_open_page))
        .route(
            "/watches",
            get(watches::list_watches).post(watches::create_watch),
        )
        .route(
            "/watches/{id}",
            get(watches::get_watch).delete(watches::remove_watch),
        )
        .route("/watches/{id}/state", put(watches::set_watch_state))
        .route("/watches/{id}/check", post(watches::check_watch))
        .route("/watches/{id}/checks", get(watches::list_checks))
        .route("/profiles", get(admin::list_profiles))
        .route(
            "/profiles/{name}",
            put(admin::import_profile).delete(admin::remove_profile),
        )
        .route("/keys", get(admin::list_keys).post(admin::issue_key))
        .route("/keys/{id}", delete(admin::revoke_key))
        .route("/capabilities", get(meta::capabilities))
        .fallback(meta::unknown)
        .layer(from_fn_with_state(state.clone(), admission::admit));
    let tools = Router::new()
        .route("/mcp", post(mcp::handle))
        .layer(from_fn_with_state(state.clone(), admission::admit));
    Router::new()
        .nest("/v1", versioned)
        .merge(tools)
        .route("/livez", get(meta::livez))
        .route("/readyz", get(meta::readyz))
        .route("/metrics", get(meta::metrics))
        .route("/openapi.json", get(meta::openapi))
        .fallback(meta::unknown)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .with_state(state)
}
