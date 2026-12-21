use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::access::contract::{Caller, Cost};
use crate::browsing::application::BrowsingApplication;
use crate::browsing::contract::{SessionStep, SessionStepCommand, Viewport};
use crate::kernel::DomainError;
use crate::reading::application::{ReadPageRequest, ReadingApplication};
use crate::scripting::domain::{ProgramHost, ProgramHostProvider};
use crate::search::application::{SearchWeb, SearchWebRequest};

pub struct LocalProgramHostProvider {
    reading: Arc<ReadingApplication>,
    search: Arc<SearchWeb>,
    browsing: Arc<BrowsingApplication>,
    session_cost: Cost,
}

struct LocalProgramHost {
    caller: Caller,
    reading: Arc<ReadingApplication>,
    search: Arc<SearchWeb>,
    browsing: Arc<BrowsingApplication>,
    session_cost: Cost,
    spent: AtomicU64,
    sessions: Mutex<BTreeSet<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OpenArgument {
    profile: Option<String>,
    viewport: Option<Viewport>,
}

impl LocalProgramHostProvider {
    pub fn new(
        reading: Arc<ReadingApplication>,
        search: Arc<SearchWeb>,
        browsing: Arc<BrowsingApplication>,
        session_cost: Cost,
    ) -> Self {
        Self {
            reading,
            search,
            browsing,
            session_cost,
        }
    }
}

impl ProgramHostProvider for LocalProgramHostProvider {
    fn host_for(&self, caller: &Caller) -> Arc<dyn ProgramHost> {
        Arc::new(LocalProgramHost {
            caller: caller.clone(),
            reading: Arc::clone(&self.reading),
            search: Arc::clone(&self.search),
            browsing: Arc::clone(&self.browsing),
            session_cost: self.session_cost,
            spent: AtomicU64::new(0),
            sessions: Mutex::new(BTreeSet::new()),
        })
    }
}

impl LocalProgramHost {
    fn charge(&self, units: u64) {
        self.spent.fetch_add(units, Ordering::SeqCst);
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn read(&self, argument: Value) -> Result<Value, String> {
        let request: ReadPageRequest = parsed(argument)?;
        if request
            .via
            .as_deref()
            .is_some_and(|via| via.starts_with("program"))
        {
            return Err(
                "validation: a script cannot read through a program; call the page directly"
                    .to_owned(),
            );
        }
        let read = self
            .reading
            .read_page
            .execute(request.into_command(self.caller.clone()))
            .await
            .map_err(refusal)?;
        self.charge(read.cost);
        answer(&read)
    }

    async fn search(&self, argument: Value) -> Result<Value, String> {
        let request: SearchWebRequest = parsed(argument)?;
        let found = self
            .search
            .execute(request.into_command(self.caller.clone()))
            .await
            .map_err(refusal)?;
        self.charge(found.cost);
        answer(&found)
    }

    async fn open(&self, argument: Value) -> Result<Value, String> {
        let argument: OpenArgument = parsed(argument)?;
        let session = self
            .browsing
            .open_session
            .execute(self.caller.clone(), argument.profile, argument.viewport)
            .await
            .map_err(refusal)?;
        self.charge(self.session_cost.units());
        self.sessions().insert(session.id.clone());
        answer(&session)
    }

    async fn step(&self, argument: Value) -> Result<Value, String> {
        let Value::Object(mut fields) = argument else {
            return Err("validation: a step is an object".to_owned());
        };
        let session_id = session_of(&mut fields)?;
        let should_ignore_robots = fields
            .remove("ignore_robots")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let step: SessionStep = parsed(Value::Object(fields))?;
        let outcome = self
            .browsing
            .run_session_step
            .execute(SessionStepCommand {
                caller: self.caller.clone(),
                session_id,
                step,
                should_ignore_robots,
            })
            .await
            .map_err(refusal)?;
        answer(&outcome)
    }

    async fn close(&self, argument: Value) -> Result<Value, String> {
        let Value::Object(mut fields) = argument else {
            return Err("validation: name the session to close".to_owned());
        };
        let session_id = session_of(&mut fields)?;
        self.sessions().remove(&session_id);
        self.browsing
            .close_session
            .execute(self.caller.clone(), session_id)
            .await
            .map_err(refusal)?;
        Ok(Value::Null)
    }
}

#[async_trait]
impl ProgramHost for LocalProgramHost {
    async fn call(&self, function: &str, argument: Value) -> Result<Value, String> {
        match function {
            "read" => self.read(argument).await,
            "search" => self.search(argument).await,
            "session.open" => self.open(argument).await,
            "session.step" => self.step(argument).await,
            "session.close" => self.close(argument).await,
            other => Err(format!(
                "validation: {other} is not a function scripts can call"
            )),
        }
    }

    async fn finish(&self) -> Cost {
        let left: Vec<String> = std::mem::take(&mut *self.sessions()).into_iter().collect();
        for session_id in left {
            let _ = self
                .browsing
                .close_session
                .execute(self.caller.clone(), session_id)
                .await;
        }
        Cost::new(self.spent.load(Ordering::SeqCst))
    }
}

fn session_of(fields: &mut Map<String, Value>) -> Result<String, String> {
    match fields.remove("session") {
        Some(Value::String(session)) => Ok(session),
        _ => Err("validation: session must name an open page".to_owned()),
    }
}

fn parsed<T: for<'de> Deserialize<'de>>(argument: Value) -> Result<T, String> {
    serde_json::from_value(argument).map_err(|error| format!("validation: {error}"))
}

fn answer<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value)
        .map_err(|_| "unavailable: the answer cannot be given to the script".to_owned())
}

fn refusal(error: DomainError) -> String {
    format!("{}: {error}", error.code().as_str())
}
