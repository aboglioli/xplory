use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;
use utoipa::ToSchema;
use xplory::access::contract::Caller;
use xplory::kernel::Listed;
use xplory::scripting::application::{
    ProgramDto, RunScriptCommand, SCRIPT_API, SaveProgramCommand,
};
use xplory::scripting::contract::RunDto;

use super::problem::{ApiJson, ApiPath, ProblemBody};
use super::{ApiResult, ApiState, charged};

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RunRequest {
    /// One function: `async (xplory, input) => value`. TypeScript types are allowed.
    source: Option<String>,
    /// The name of a stored program, instead of `source`.
    #[schema(pattern = "^[a-z][a-z0-9_-]{0,63}$", min_length = 1, max_length = 64)]
    program: Option<String>,
    /// Any JSON, passed to the function as its second argument.
    #[schema(value_type = Value)]
    input: Value,
    /// How long the run may take, up to what this server allows.
    timeout_ms: Option<u64>,
}

impl RunRequest {
    pub(crate) fn into_command(self, caller: Caller) -> RunScriptCommand {
        RunScriptCommand {
            caller,
            source: self.source,
            program: self.program,
            input: self.input,
            timeout_ms: self.timeout_ms,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveProgramRequest {
    /// What the program is for, shown in lists.
    #[serde(default)]
    description: String,
    /// One function: `async (xplory, input) => value`. TypeScript types are allowed.
    source: String,
}

#[utoipa::path(
    post,
    path = "/v1/run",
    tag = "scripts",
    params(("Idempotency-Key" = Option<String>, Header, description = "Any text of your own, up to 255 characters. A repeat with the same key and the same body gets the first answer back with `Idempotent-Replayed: true` and costs nothing; the same key with another body is refused. Answers are kept for a day, in the memory of this process.")),
    request_body = RunRequest,
    responses(
        (status = 200, description = "The run, whether it returned a value (`ok`) or failed (`failure`)", body = RunDto),
        (status = 401, body = ProblemBody),
        (status = 403, body = ProblemBody),
        (status = 404, description = "The named program does not exist", body = ProblemBody),
        (status = 422, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn run_script(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiJson(request): ApiJson<RunRequest>,
) -> ApiResult<Response> {
    let run = state
        .xplory
        .scripting
        .run_script
        .execute(request.into_command(caller))
        .await?;
    Ok(charged(StatusCode::OK, &run, run.cost))
}

#[utoipa::path(
    get,
    path = "/v1/run",
    tag = "scripts",
    responses((status = 200, description = "The TypeScript declarations of what a script can call", content_type = "text/plain", body = String)),
    security(("key" = []))
)]
pub(crate) async fn script_api() -> Response {
    ([(CONTENT_TYPE, "text/plain; charset=utf-8")], SCRIPT_API).into_response()
}

#[utoipa::path(
    get,
    path = "/v1/programs",
    tag = "scripts",
    responses((status = 200, description = "Stored programs, without their source", body = Listed<ProgramDto>)),
    security(("key" = []))
)]
pub(crate) async fn list_programs(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
) -> ApiResult<Response> {
    let programs = state.xplory.scripting.list_programs.execute(caller).await?;
    Ok(charged(StatusCode::OK, &Listed::whole(programs), 0))
}

#[utoipa::path(
    get,
    path = "/v1/programs/{name}",
    tag = "scripts",
    params(("name" = String, Path, description = "The name of a program", pattern = "^[a-z][a-z0-9_-]{0,63}$")),
    responses((status = 200, body = ProgramDto), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn get_program(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(name): ApiPath<String>,
) -> ApiResult<Response> {
    let program = state
        .xplory
        .scripting
        .get_program
        .execute(caller, name)
        .await?;
    Ok(charged(StatusCode::OK, &program, 0))
}

#[utoipa::path(
    put,
    path = "/v1/programs/{name}",
    tag = "scripts",
    params(("name" = String, Path, description = "A letter, then up to 63 lowercase letters, digits, dashes and underscores", pattern = "^[a-z][a-z0-9_-]{0,63}$")),
    request_body = SaveProgramRequest,
    responses(
        (status = 200, description = "The program as stored; its version changes only when the source does", body = ProgramDto),
        (status = 403, description = "The program belongs to another key", body = ProblemBody),
        (status = 422, body = ProblemBody),
    ),
    security(("key" = []))
)]
pub(crate) async fn save_program(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(name): ApiPath<String>,
    ApiJson(request): ApiJson<SaveProgramRequest>,
) -> ApiResult<Response> {
    let program = state
        .xplory
        .scripting
        .save_program
        .execute(SaveProgramCommand {
            caller,
            name,
            description: request.description,
            source: request.source,
        })
        .await?;
    Ok(charged(StatusCode::OK, &program, 0))
}

#[utoipa::path(
    delete,
    path = "/v1/programs/{name}",
    tag = "scripts",
    params(("name" = String, Path, description = "The name of a program", pattern = "^[a-z][a-z0-9_-]{0,63}$")),
    responses((status = 204), (status = 403, body = ProblemBody), (status = 404, body = ProblemBody)),
    security(("key" = []))
)]
pub(crate) async fn remove_program(
    State(state): State<ApiState>,
    Extension(caller): Extension<Caller>,
    ApiPath(name): ApiPath<String>,
) -> ApiResult<StatusCode> {
    state
        .xplory
        .scripting
        .remove_program
        .execute(caller, name)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
