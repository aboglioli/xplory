use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};
use xplory::access::contract::{Caller, Capability};
use xplory::kernel::DomainError;
use xplory::reading::application::ReadWayDto;

use super::problem::{FieldError, ProblemBody};
use super::{ApiState, Problem, admin, reads, scripts, search, sessions};

const CAPABILITIES: [Capability; 9] = [
    Capability::Read,
    Capability::Search,
    Capability::Run,
    Capability::Render,
    Capability::Programs,
    Capability::Saved,
    Capability::Profile,
    Capability::IgnoreRobots,
    Capability::Admin,
];

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CapabilitiesDto {
    version: String,
    /// Whether this server can search the web.
    search: bool,
    /// Whether this server has a browser: `via: browser`, screenshots and sessions.
    render: bool,
    /// Whether this server runs scripts and programs.
    run: bool,
    /// Who you are, as the key is named.
    caller: String,
    /// What your key may do.
    capabilities: Vec<String>,
    /// Every way this server can read a page, cheapest first: what each answers and which request groups it honours.
    ways: Vec<ReadWayDto>,
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "xplory",
        description = "Reads the web for programs: page metadata and content, search, rendered pages, browser sessions and sandboxed scripts."
    ),
    paths(
        reads::read_page,
        reads::read_pages,
        reads::list_reads,
        reads::get_read,
        search::search_web,
        scripts::run_script,
        scripts::script_api,
        scripts::list_programs,
        scripts::get_program,
        scripts::save_program,
        scripts::remove_program,
        sessions::open_session,
        sessions::list_sessions,
        sessions::run_step,
        sessions::close_session,
        admin::list_keys,
        admin::issue_key,
        admin::revoke_key,
        admin::list_profiles,
        admin::import_profile,
        admin::remove_profile,
        capabilities,
    ),
    components(schemas(ProblemBody, FieldError)),
    modifiers(&KeySecurity)
)]
struct ApiDescription;

struct KeySecurity;

impl Modify for KeySecurity {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "key",
            SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()),
        );
    }
}

#[utoipa::path(
    get,
    path = "/v1/capabilities",
    tag = "meta",
    responses((status = 200, description = "What this server and your key can do", body = CapabilitiesDto)),
    security(("key" = []))
)]
pub(crate) async fn capabilities(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> Json<CapabilitiesDto> {
    Json(CapabilitiesDto {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        search: state.xplory.can_search(),
        render: state.xplory.can_render(),
        run: state.xplory.can_run(),
        caller: caller.name().to_owned(),
        capabilities: CAPABILITIES
            .iter()
            .filter(|capability| caller.can(**capability))
            .map(|capability| capability.as_str().to_owned())
            .collect(),
        ways: state.xplory.reading.describe_ways.execute(),
    })
}

pub(crate) async fn livez() -> StatusCode {
    StatusCode::NO_CONTENT
}

pub(crate) async fn readyz(State(state): State<ApiState>) -> StatusCode {
    if state.xplory.is_ready().await {
        return StatusCode::NO_CONTENT;
    }
    StatusCode::SERVICE_UNAVAILABLE
}

pub(crate) async fn metrics(State(state): State<ApiState>) -> Response {
    (
        [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        state.metrics.render() + &browser_traffic(&state),
    )
        .into_response()
}

fn browser_traffic(state: &ApiState) -> String {
    let Some(traffic) = state.xplory.browser_traffic() else {
        return String::new();
    };
    [
        (
            "xplory_browser_connections_forwarded_total",
            "Browser connections the proxy forwarded.",
            traffic.forwarded,
        ),
        (
            "xplory_browser_connections_refused_total",
            "Browser connections the destination policy refused.",
            traffic.refused,
        ),
        (
            "xplory_browser_connections_unreachable_total",
            "Browser connections whose destination did not answer.",
            traffic.unreachable,
        ),
        (
            "xplory_browser_connections_malformed_total",
            "Connections to the proxy that were not proxy requests.",
            traffic.malformed,
        ),
        (
            "xplory_browser_bytes_sent_total",
            "Bytes the browser sent through the proxy.",
            traffic.bytes_sent,
        ),
        (
            "xplory_browser_bytes_received_total",
            "Bytes the browser received through the proxy.",
            traffic.bytes_received,
        ),
    ]
    .into_iter()
    .map(|(name, help, value)| {
        format!("# HELP {name} {help}\n# TYPE {name} counter\n{name} {value}\n")
    })
    .collect()
}

pub(crate) async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDescription::openapi())
}

pub(crate) async fn unknown(uri: Uri) -> Problem {
    Problem(DomainError::not_found("path", uri.path()))
}
