use std::collections::BTreeSet;
use std::sync::LazyLock;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{HOST, ORIGIN};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use xplory::access::contract::Caller;
use xplory::kernel::{DomainError, Listed};
use xplory::reading::application::{CrawlRequest, FailureDto, ReadPageRequest, ReadPagesRequest};
use xplory::search::application::SearchWebRequest;

use super::meta::DESCRIPTION;
use super::scripts::RunRequest;
use super::watches::{CreateWatchRequest, watch_id};
use super::{ApiState, Enveloped, Spent};

const CURRENT_VERSION: &str = "2026-07-28";
const HANDSHAKE_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const PROTOCOL_VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");
const METHOD: HeaderName = HeaderName::from_static("mcp-method");
const NAME: HeaderName = HeaderName::from_static("mcp-name");
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INVALID_REQUEST: i64 = -32600;
const PARSE_ERROR: i64 = -32700;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;
const TOOLS_TTL_MS: u64 = 3_600_000;
const INSTRUCTIONS: &str = "xplory reads the web. `read` answers one address with the parts you name in `want` \
    (metadata, markdown, text, links, fields and more); `batch` reads up to 20 addresses in one call; \
    `crawl` follows the links of a site; `search` finds addresses for a question; `run` executes a script that can read, search and drive a page; \
    `watch` checks an address on a schedule and tells you when it changes. \
    A page that could not be read is still an answer: look at `ok` and `failure.retry`.";

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    request_schema: &'static str,
    is_read_only: bool,
}

const TOOLS: [Tool; 8] = [
    Tool {
        name: "read",
        title: "Read a page",
        description: "Read one web address and return the parts named in `want`. Without `via`, the cheapest way \
            that can answer is used, falling back to a real browser when the page needs one.",
        request_schema: "ReadPageRequest",
        is_read_only: true,
    },
    Tool {
        name: "batch",
        title: "Read several pages",
        description: "Read up to 20 web addresses in one call. `defaults` apply to every entry of `reads`; each \
            entry may override them and carry a `key` to recognise its answer.",
        request_schema: "ReadPagesRequest",
        is_read_only: true,
    },
    Tool {
        name: "crawl",
        title: "Read a site",
        description: "Read a page, then the pages it links to, up to `follow.max_pages` and `follow.max_depth`. \
            Narrow it with `follow.include` paths such as `/docs/*`. Ask only for `links` to map a site.",
        request_schema: "CrawlRequest",
        is_read_only: true,
    },
    Tool {
        name: "search",
        title: "Search the web",
        description: "Search the web and return addresses with their titles and snippets. Read the ones that \
            matter with `read` or `batch`.",
        request_schema: "SearchWebRequest",
        is_read_only: true,
    },
    Tool {
        name: "run",
        title: "Run a script",
        description: "Run one JavaScript or TypeScript function, `async (xplory, input) => value`, in a sandbox \
            that can read, search and drive a browser page. Use it for work with steps: paginate, follow links, \
            fill a form, combine results. Only the returned value comes back.",
        request_schema: "RunRequest",
        is_read_only: false,
    },
    Tool {
        name: "watch",
        title: "Watch a page",
        description: "Check an address on a schedule and send a notice when `condition` is met: it changes, a number \
            falls below or rises above a value, a phrase appears. Watch one thing with `read.select.extract`. \
            Use this instead of reading the same page again and again.",
        request_schema: "CreateWatchRequest",
        is_read_only: false,
    },
    Tool {
        name: "list_watches",
        title: "List your watches",
        description: "Every watch of your key, with what its last check saw.",
        request_schema: "ListWatchesArguments",
        is_read_only: true,
    },
    Tool {
        name: "remove_watch",
        title: "Remove a watch",
        description: "Stop checking an address. Its past checks are no longer listed.",
        request_schema: "RemoveWatchArguments",
        is_read_only: false,
    },
];

static REQUEST_SCHEMAS: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    let schemas = DESCRIPTION
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    TOOLS
        .iter()
        .map(|tool| {
            let mut open = BTreeSet::new();
            let schema = inlined(
                &json!({ "$ref": format!("#/components/schemas/{}", tool.request_schema) }),
                &schemas,
                &mut open,
            );
            (tool.name.to_owned(), schema)
        })
        .collect()
});

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListWatchesArguments {}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveWatchArguments {
    /// The `id` of the watch.
    id: String,
}

struct Rejection {
    status: StatusCode,
    code: i64,
    message: String,
    data: Option<Value>,
}

pub(crate) async fn handle(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !comes_from_an_allowed_origin(&headers) {
        return enveloped(
            StatusCode::FORBIDDEN,
            &failure(
                &Value::Null,
                INVALID_REQUEST,
                "this origin may not call the server",
                None,
            ),
            0,
        );
    }
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return enveloped(
            StatusCode::BAD_REQUEST,
            &failure(&Value::Null, PARSE_ERROR, "the body is not JSON", None),
            0,
        );
    };
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return enveloped(
            StatusCode::BAD_REQUEST,
            &failure(
                &Value::Null,
                INVALID_REQUEST,
                "the body is not one JSON-RPC request",
                None,
            ),
            0,
        );
    };
    let Some(id) = message.get("id").filter(|id| !id.is_null()).cloned() else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let is_current = match negotiated(&headers, method, &params) {
        Ok(is_current) => is_current,
        Err(rejection) => return rejected(&id, rejection),
    };
    match method {
        "server/discover" => answered(&id, discovery(), 0),
        "initialize" => answered(&id, handshake(&params), 0),
        "ping" => answered(&id, json!({}), 0),
        "tools/list" => answered(&id, tools(), 0),
        "tools/call" => match call(&state, caller, &params).await {
            Ok((result, cost)) => answered(&id, result, cost),
            Err(rejection) => rejected(&id, rejection),
        },
        unknown => rejected(
            &id,
            Rejection {
                status: if is_current {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::OK
                },
                code: METHOD_NOT_FOUND,
                message: format!("Unknown method: {unknown}"),
                data: None,
            },
        ),
    }
}

fn comes_from_an_allowed_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok()) else {
        return true;
    };
    let host = headers.get(HOST).and_then(|value| value.to_str().ok());
    let origin_host = origin.split_once("://").map(|(_, rest)| rest);
    origin_host.is_some() && origin_host == host
}

fn negotiated(headers: &HeaderMap, method: &str, params: &Value) -> Result<bool, Rejection> {
    let text = |name: &HeaderName| headers.get(name).and_then(|value| value.to_str().ok());
    let Some(version) = text(&PROTOCOL_VERSION) else {
        return Ok(false);
    };
    if HANDSHAKE_VERSIONS.contains(&version) {
        return Ok(false);
    }
    if version != CURRENT_VERSION {
        return Err(Rejection {
            status: StatusCode::BAD_REQUEST,
            code: UNSUPPORTED_VERSION,
            message: "Unsupported protocol version".to_owned(),
            data: Some(json!({ "supported": supported_versions(), "requested": version })),
        });
    }
    let mismatch = |header: &HeaderName, expected: &str| Rejection {
        status: StatusCode::BAD_REQUEST,
        code: HEADER_MISMATCH,
        message: format!(
            "Header mismatch: {header} header value '{}' does not match body value '{expected}'",
            text(header).unwrap_or_default()
        ),
        data: None,
    };
    if text(&METHOD) != Some(method) {
        return Err(mismatch(&METHOD, method));
    }
    let name = params.get("name").and_then(Value::as_str);
    if method == "tools/call"
        && let Some(name) = name
        && text(&NAME) != Some(name)
    {
        return Err(mismatch(&NAME, name));
    }
    Ok(true)
}

fn supported_versions() -> Vec<&'static str> {
    [CURRENT_VERSION]
        .into_iter()
        .chain(HANDSHAKE_VERSIONS)
        .collect()
}

fn server_info() -> Value {
    json!({ "name": "xplory", "title": "xplory", "version": env!("CARGO_PKG_VERSION") })
}

fn discovery() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": supported_versions(),
        "capabilities": { "tools": {} },
        "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        "instructions": INSTRUCTIONS,
        "ttlMs": TOOLS_TTL_MS,
        "cacheScope": "public",
    })
}

fn handshake(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = HANDSHAKE_VERSIONS
        .into_iter()
        .find(|version| Some(*version) == requested)
        .unwrap_or(HANDSHAKE_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": server_info(),
        "instructions": INSTRUCTIONS,
    })
}

fn tools() -> Value {
    let described: Vec<Value> = TOOLS
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "title": tool.title,
                "description": tool.description,
                "inputSchema": REQUEST_SCHEMAS
                    .get(tool.name)
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object" })),
                "annotations": {
                    "title": tool.title,
                    "readOnlyHint": tool.is_read_only,
                    "openWorldHint": true,
                },
            })
        })
        .collect();
    json!({
        "resultType": "complete",
        "tools": described,
        "ttlMs": TOOLS_TTL_MS,
        "cacheScope": "public",
    })
}

async fn call(state: &ApiState, caller: Caller, params: &Value) -> Result<(Value, u64), Rejection> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let outcome = match name {
        "read" => match parsed::<ReadPageRequest>(arguments) {
            Err(error) => Err(error),
            Ok(request) => state
                .xplory
                .reading
                .read_page
                .execute(request.into_command(caller))
                .await
                .map(|read| shown(&read, read.ok, read.cost)),
        },
        "batch" => match parsed::<ReadPagesRequest>(arguments) {
            Err(error) => Err(error),
            Ok(request) => state
                .xplory
                .reading
                .read_pages
                .execute(caller, request)
                .await
                .map(|batch| shown(&batch, true, batch.cost)),
        },
        "crawl" => match parsed::<CrawlRequest>(arguments) {
            Err(error) => Err(error),
            Ok(request) => state
                .xplory
                .reading
                .crawl_site
                .execute(caller, request)
                .await
                .map(|crawl| shown(&crawl, true, crawl.cost)),
        },
        "watch" => match parsed::<CreateWatchRequest>(arguments)
            .and_then(|request| request.into_command(caller))
        {
            Err(error) => Err(error),
            Ok(command) => state
                .xplory
                .watching
                .create_watch
                .execute(command)
                .await
                .map(|created| shown(&created.watch, true, created.cost)),
        },
        "list_watches" => match parsed::<ListWatchesArguments>(arguments) {
            Err(error) => Err(error),
            Ok(ListWatchesArguments {}) => state
                .xplory
                .watching
                .list_watches
                .execute(caller, false)
                .await
                .map(|watches| shown(&Listed::whole(watches), true, 0)),
        },
        "remove_watch" => match parsed::<RemoveWatchArguments>(arguments)
            .and_then(|request| watch_id(&request.id))
        {
            Err(error) => Err(error),
            Ok(id) => state
                .xplory
                .watching
                .remove_watch
                .execute(caller, id)
                .await
                .map(|()| shown(&json!({ "removed": id.to_string() }), true, 0)),
        },
        "search" => match parsed::<SearchWebRequest>(arguments) {
            Err(error) => Err(error),
            Ok(request) => state
                .xplory
                .search
                .execute(request.into_command(caller))
                .await
                .map(|found| shown(&found, true, found.cost)),
        },
        "run" => match parsed::<RunRequest>(arguments) {
            Err(error) => Err(error),
            Ok(request) => state
                .xplory
                .scripting
                .run_script
                .execute(request.into_command(caller))
                .await
                .map(|run| shown(&run, run.ok, run.cost)),
        },
        unknown => {
            return Err(Rejection {
                status: StatusCode::OK,
                code: INVALID_PARAMS,
                message: format!("Unknown tool: {unknown}"),
                data: None,
            });
        }
    };
    Ok(outcome.unwrap_or_else(|error| {
        let refused = json!({ "ok": false, "failure": FailureDto::of(&error) });
        shown(&refused, false, 0)
    }))
}

fn parsed<T: DeserializeOwned>(arguments: Value) -> Result<T, DomainError> {
    serde_json::from_value(arguments)
        .map_err(|error| DomainError::validation("arguments", error.to_string()))
}

fn shown<T: Serialize>(answer: &T, is_ok: bool, cost: u64) -> (Value, u64) {
    let structured = serde_json::to_value(answer).unwrap_or(Value::Null);
    let result = json!({
        "resultType": "complete",
        "content": [{ "type": "text", "text": structured.to_string() }],
        "structuredContent": structured,
        "isError": !is_ok,
    });
    (result, cost)
}

fn inlined(schema: &Value, schemas: &Map<String, Value>, open: &mut BTreeSet<String>) -> Value {
    match schema {
        Value::Array(items) => items
            .iter()
            .map(|item| inlined(item, schemas, open))
            .collect(),
        Value::Object(fields) => {
            let referenced = fields
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|reference| reference.strip_prefix("#/components/schemas/"));
            let Some(name) = referenced else {
                return Value::Object(
                    fields
                        .iter()
                        .map(|(key, value)| (key.clone(), inlined(value, schemas, open)))
                        .collect(),
                );
            };
            let Some(target) = schemas.get(name).filter(|_| open.insert(name.to_owned())) else {
                return json!({});
            };
            let resolved = inlined(target, schemas, open);
            open.remove(name);
            resolved
        }
        other => other.clone(),
    }
}

fn answered(id: &Value, result: Value, cost: u64) -> Response {
    enveloped(
        StatusCode::OK,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        cost,
    )
}

fn rejected(id: &Value, rejection: Rejection) -> Response {
    enveloped(
        rejection.status,
        &failure(id, rejection.code, &rejection.message, rejection.data),
        0,
    )
}

fn failure(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let (Some(data), Some(fields)) = (data, error.as_object_mut()) {
        fields.insert("data".to_owned(), data);
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

fn enveloped(status: StatusCode, body: &Value, cost: u64) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.extensions_mut().insert(Spent(cost));
    response.extensions_mut().insert(Enveloped);
    response
}
