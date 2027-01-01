use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};
use xplory::access::contract::{Caller, Capability};
use xplory::kernel::DomainError;
use xplory::reading::application::{AttachmentKind, ReadWayDto};

use super::admission::UsageDto;
use super::problem::ProblemBody;
use super::request_rules::describe_request_rules;
use super::{ApiState, Problem, reads, scripts, search, sessions, watches};

const CHOICES_THAT_REFUSE_OTHER_FIELDS: [&str; 3] = ["PageAction", "PageStep", "WatchCondition"];
const PROBLEM: &str = "#/components/schemas/ProblemBody";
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
    /// Whether this server has a browser: `page.render: true`, screenshots, network and sessions.
    render: bool,
    /// Whether this server runs scripts and programs.
    run: bool,
    /// Who you are, as the key is named.
    caller: String,
    /// What your key may do.
    capabilities: Vec<Capability>,
    /// Every way this server can read a page, cheapest first: what each answers and what it honours.
    ways: Vec<ReadWayDto>,
    /// Destinations a watch may name in `notify`.
    notify: Vec<String>,
    /// Proxies a read may name in `request.proxy`.
    proxies: Vec<String>,
    /// Profiles your key may name in `page.profile`.
    profiles: Vec<String>,
    /// The most each option takes, by request and by the name of the option: `limits.batch.reads` is how many reads a batch
    /// holds. An option that is not here is described in `/openapi.json`.
    limits: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "xplory",
        description = "Reads the web for programs: page metadata and content, search, rendered pages, browser sessions, sandboxed scripts and watches that tell you when a page changes.\n\nEvery JSON answer under `/v1` carries a `usage` object: what the request cost and what the key has left.\n\nTwo kinds of answer say something went wrong, and both use the same `code`, `detail` and `retry`. A request this server did not carry out is an HTTP error with an `application/problem+json` body (RFC 9457). A page or a script that was tried and failed is HTTP 200 with `ok: false` and a `failure`.\n\nEvery list answers `{ items, next_cursor? }`."
    ),
    paths(
        reads::read_page,
        reads::read_pages,
        reads::list_reads,
        reads::get_read,
        reads::get_attachment,
        search::search_web,
        scripts::run_script,
        scripts::script_api,
        scripts::list_programs,
        scripts::get_program,
        scripts::save_program,
        scripts::remove_program,
        sessions::open_session,
        sessions::list_sessions,
        sessions::drive_session,
        sessions::close_session,
        watches::create_watch,
        watches::list_watches,
        watches::get_watch,
        watches::remove_watch,
        watches::change_watch,
        watches::check_watch,
        watches::list_checks,
        capabilities,
    ),
    components(schemas(
        AttachmentKind,
        ProblemBody,
        UsageDto
    )),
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
            .copied()
            .collect(),
        ways: state.xplory.reading.describe_ways.execute(),
        notify: state.xplory.watching.notices.destinations(),
        proxies: state.xplory.proxies().to_vec(),
        profiles: caller.profiles().map(ToString::to_string).collect(),
        limits: state.xplory.limits().clone(),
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
        state.metrics.render() + &maintenance(&state) + &browser_traffic(&state),
    )
        .into_response()
}

fn maintenance(state: &ApiState) -> String {
    let reads = &state.xplory.reading.expire_reads;
    let sessions = &state.xplory.browsing.close_idle_sessions;
    counters([
        (
            "xplory_reads_expired_total",
            "Read records removed by retention.",
            reads.expired_reads(),
        ),
        (
            "xplory_bodies_removed_total",
            "Unreferenced bodies removed by retention.",
            reads.removed_bodies(),
        ),
        (
            "xplory_retention_errors_total",
            "Failed retention operations.",
            reads.failures(),
        ),
        (
            "xplory_idle_sessions_closed_total",
            "Idle sessions closed.",
            sessions.closed(),
        ),
        (
            "xplory_idle_sessions_failed_total",
            "Idle sessions that failed to close.",
            sessions.failed(),
        ),
    ])
}

fn browser_traffic(state: &ApiState) -> String {
    let Some(traffic) = state.xplory.browser_traffic() else {
        return String::new();
    };
    let free = state.xplory.browsing.render_page.free_slots();
    let slots = format!(
        "# HELP xplory_browser_slots_free Browser page permits available.\n# TYPE xplory_browser_slots_free gauge\nxplory_browser_slots_free {free}\n"
    );
    slots
        + &counters([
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
        ])
}

fn counters<const N: usize>(values: [(&str, &str, u64); N]) -> String {
    values
        .into_iter()
        .map(|(name, help, value)| {
            format!("# HELP {name} {help}\n# TYPE {name} counter\n{name} {value}\n")
        })
        .collect()
}

fn drop_defaults_nobody_may_send(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let is_refused = match fields.get("default") {
                Some(Value::Null) => true,
                Some(Value::Array(items)) => items.is_empty() && fields.contains_key("minItems"),
                _ => false,
            };
            if is_refused {
                fields.remove("default");
            }
            fields.values_mut().for_each(drop_defaults_nobody_may_send);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_defaults_nobody_may_send),
        _ => {}
    }
}

pub(super) static DESCRIPTION: LazyLock<Value> = LazyLock::new(|| {
    let mut document = serde_json::to_value(ApiDescription::openapi()).unwrap_or_default();
    let answers: BTreeSet<String> = document
        .pointer("/paths")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|paths| paths.values())
        .filter_map(Value::as_object)
        .flat_map(|operations| operations.values())
        .filter_map(|operation| operation.pointer("/responses").and_then(Value::as_object))
        .flat_map(|responses| responses.values())
        .filter_map(|response| response.pointer("/content").and_then(Value::as_object))
        .flat_map(|content| content.values())
        .filter_map(|media| media.pointer("/schema/$ref").and_then(Value::as_str))
        .filter_map(|reference| reference.strip_prefix("#/components/schemas/"))
        .map(str::to_owned)
        .collect();
    let operations = document
        .pointer_mut("/paths")
        .and_then(Value::as_object_mut)
        .into_iter()
        .flat_map(|paths| paths.values_mut())
        .filter_map(Value::as_object_mut)
        .flat_map(|operations| operations.values_mut());
    for operation in operations {
        let Some(responses) = operation
            .get_mut("responses")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        responses.insert(
            "default".to_owned(),
            json!({
                "description": "This server did not carry out the request",
                "content": { "application/json": { "schema": { "$ref": PROBLEM } } }
            }),
        );
        for content in responses
            .values_mut()
            .filter_map(|response| response.get_mut("content"))
            .filter_map(Value::as_object_mut)
        {
            let is_problem = content
                .get("application/json")
                .is_some_and(|media| media["schema"]["$ref"] == PROBLEM);
            if is_problem && let Some(media) = content.remove("application/json") {
                content.insert("application/problem+json".to_owned(), media);
            }
        }
    }
    for name in CHOICES_THAT_REFUSE_OTHER_FIELDS {
        let choices = document
            .pointer_mut(&format!("/components/schemas/{name}/oneOf"))
            .and_then(Value::as_array_mut);
        for choice in choices.into_iter().flatten() {
            choice["additionalProperties"] = json!(false);
        }
    }
    describe_request_rules(&mut document);
    drop_defaults_nobody_may_send(&mut document);
    for answer in answers {
        let properties = document
            .pointer_mut(&format!("/components/schemas/{answer}/properties"))
            .and_then(Value::as_object_mut);
        if let Some(properties) = properties {
            properties.insert(
                "usage".to_owned(),
                json!({ "$ref": "#/components/schemas/UsageDto" }),
            );
        }
    }
    document
});

pub(crate) async fn openapi() -> Json<Value> {
    Json(DESCRIPTION.clone())
}

pub(crate) async fn unknown(uri: Uri) -> Problem {
    Problem(DomainError::not_found("path", uri.path()))
}
