use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::watching::domain::{CheckVerdict, Watch, WatchCheck, WatchCondition, WatchedSource};

const REDACTED: &str = "redacted";
const PLAIN_ACTION_FIELDS: [&str; 5] = ["do", "selector", "contains", "key", "milliseconds"];

/// Whether a watch is being checked.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchState {
    Active,
    Paused,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WatchDto {
    pub id: String,
    pub name: String,
    /// The address it reads. Absent when it runs a program.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub state: WatchState,
    /// Why it is paused: you asked, or its key can no longer read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_because: Option<String>,
    /// How each check reads the address. The values of headers and cookies and the text typed on the page are never returned: they
    /// say `redacted`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub read: Option<Value>,
    /// The program each check runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<WatchedProgramDto>,
    pub condition: WatchCondition,
    pub every_minutes: u32,
    pub notify: Vec<String>,
    /// What the last successful check saw, shortened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
    /// The number in it, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_number: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<String>,
    /// Failed checks since the last one that worked. Each one doubles the wait, up to 8 times.
    pub failures: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<String>,
    /// A notice is waiting to be delivered.
    pub notice_pending: bool,
    pub created_at: String,
    pub next_check_at: String,
}

/// A stored program a watch runs. Its input is never returned, for it may hold secrets.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WatchedProgramDto {
    pub program: String,
}

/// What a check found compared with the one before.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckResultDto {
    First,
    Same,
    Changed,
    Failed,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WatchCheckDto {
    pub id: String,
    pub result: CheckResultDto,
    /// What it saw, shortened. `read_id` leads to the whole read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The condition was met and a notice was due.
    pub noticed: bool,
    /// The read it made: `GET /v1/reads/{id}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_id: Option<String>,
    pub checked_at: String,
}

impl From<&Watch> for WatchDto {
    fn from(watch: &Watch) -> Self {
        let plan = watch.plan();
        let progress = watch.progress();
        Self {
            id: watch.id().to_string(),
            name: plan.name.clone(),
            url: plan.source.address().map(str::to_owned),
            state: if watch.paused_because().is_some() {
                WatchState::Paused
            } else {
                WatchState::Active
            },
            paused_because: watch.paused_because().map(str::to_owned),
            read: match &plan.source {
                WatchedSource::Page { request, .. } => Some(without_secrets(request)),
                WatchedSource::Program { .. } => None,
            },
            run: match &plan.source {
                WatchedSource::Page { .. } => None,
                WatchedSource::Program { name, .. } => Some(WatchedProgramDto {
                    program: name.clone(),
                }),
            },
            condition: plan.condition.clone(),
            every_minutes: plan.every.minutes(),
            notify: plan.notify.iter().map(ToString::to_string).collect(),
            last_seen: progress.last.as_ref().map(|seen| seen.summary()),
            last_number: progress.last.as_ref().and_then(|seen| seen.number()),
            last_checked_at: progress.last_checked_at.map(|at| at.to_rfc3339()),
            failures: progress.failures,
            last_failure: progress.last_failure.clone(),
            notice_pending: progress.due_notice.is_some(),
            created_at: watch.created_at().to_rfc3339(),
            next_check_at: watch.next_check_at().to_rfc3339(),
        }
    }
}

impl From<&WatchCheck> for WatchCheckDto {
    fn from(check: &WatchCheck) -> Self {
        let content = check.outcome.as_ref().ok();
        Self {
            id: check.id.to_string(),
            result: match content.map(|content| content.verdict) {
                Some(CheckVerdict::First) => CheckResultDto::First,
                Some(CheckVerdict::Same) => CheckResultDto::Same,
                Some(CheckVerdict::Changed) => CheckResultDto::Changed,
                None => CheckResultDto::Failed,
            },
            seen: content.map(|content| content.observation.summary()),
            number: content.and_then(|content| content.observation.number()),
            failure: check.outcome.as_ref().err().cloned(),
            noticed: check.is_notice_due,
            read_id: check.read_id.clone(),
            checked_at: check.checked_at.to_rfc3339(),
        }
    }
}

fn without_secrets(request: &Value) -> Value {
    let mut request = request.clone();
    if let Some(fields) = request.as_object_mut() {
        fields.remove("url");
        fields.retain(|_, group| group.as_object().is_none_or(|options| !options.is_empty()));
    }
    let redact = |value: &mut Value| *value = Value::from(REDACTED);
    for group in ["/request/headers", "/request/cookies"] {
        if let Some(values) = request.pointer_mut(group).and_then(Value::as_object_mut) {
            values.values_mut().for_each(redact);
        }
    }
    if let Some(actions) = request
        .pointer_mut("/page/actions")
        .and_then(Value::as_array_mut)
    {
        actions
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .flat_map(|action| action.iter_mut())
            .filter(|(name, _)| !PLAIN_ACTION_FIELDS.contains(&name.as_str()))
            .for_each(|(_, value)| redact(value));
    }
    request
}
