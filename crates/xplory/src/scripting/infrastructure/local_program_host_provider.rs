use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::access::contract::{Caller, Cost, ProfileName};
use crate::browsing::contract::{BrowsingFacade, SessionStep, SessionStepCommand, Viewport};
use crate::kernel::DomainError;
use crate::reading::contract::{
    ReadOpenPageCommand, ReadPageRequest, ReadingFacade, ScopeOptions, SelectOptions, group,
};
use crate::scripting::domain::{ProgramHost, ProgramHostProvider};
use crate::search::contract::{SearchFacade, SearchWebRequest};

pub struct LocalProgramHostProvider {
    reading: Arc<dyn ReadingFacade>,
    search: Arc<dyn SearchFacade>,
    browsing: Arc<dyn BrowsingFacade>,
}

struct LocalProgramHost {
    caller: Caller,
    reading: Arc<dyn ReadingFacade>,
    search: Arc<dyn SearchFacade>,
    browsing: Arc<dyn BrowsingFacade>,
    spent: AtomicU64,
    sessions: Mutex<BTreeSet<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OpenArgument {
    profile: Option<String>,
    viewport: Option<Viewport>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OpenPageArgument {
    #[serde(deserialize_with = "group")]
    scope: ScopeOptions,
    #[serde(deserialize_with = "group")]
    select: SelectOptions,
}

impl LocalProgramHostProvider {
    pub fn new(
        reading: Arc<dyn ReadingFacade>,
        search: Arc<dyn SearchFacade>,
        browsing: Arc<dyn BrowsingFacade>,
    ) -> Self {
        Self {
            reading,
            search,
            browsing,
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
        let read = self
            .reading
            .read_page(self.caller.clone(), request)
            .await
            .map_err(refusal)?;
        self.charge(read.cost);
        answer(&read)
    }

    async fn search(&self, argument: Value) -> Result<Value, String> {
        let request: SearchWebRequest = parsed(argument)?;
        let found = self
            .search
            .search(self.caller.clone(), request)
            .await
            .map_err(refusal)?;
        self.charge(found.cost);
        answer(&found)
    }

    async fn open(&self, argument: Value) -> Result<Value, String> {
        let argument: OpenArgument = parsed(argument)?;
        let profile = argument
            .profile
            .as_deref()
            .map(ProfileName::new)
            .transpose()
            .map_err(refusal)?;
        let opened = self
            .browsing
            .open_session(self.caller.clone(), profile, argument.viewport)
            .await
            .map_err(refusal)?;
        self.charge(opened.cost);
        self.sessions().insert(opened.session.id.clone());
        answer(&opened.session)
    }

    async fn read_session(&self, argument: Value) -> Result<Value, String> {
        let Value::Object(mut fields) = argument else {
            return Err("validation: a read of an open page is an object".to_owned());
        };
        let session_id = session_of(&mut fields)?;
        let selection: OpenPageArgument = parsed(Value::Object(fields))?;
        let page = self
            .reading
            .read_open_page(ReadOpenPageCommand {
                caller: self.caller.clone(),
                session_id,
                steps: Vec::new(),
                scope: selection.scope,
                select: selection.select,
            })
            .await
            .map_err(refusal)?;
        answer(&page)
    }

    async fn step(&self, argument: Value) -> Result<Value, String> {
        let Value::Object(mut fields) = argument else {
            return Err("validation: a step is an object".to_owned());
        };
        let session_id = session_of(&mut fields)?;
        let step: SessionStep = parsed(Value::Object(fields))?;
        let outcome = self
            .browsing
            .run_session_step(SessionStepCommand {
                caller: self.caller.clone(),
                session_id,
                step,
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
            .close_session(self.caller.clone(), session_id)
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
            "session.read" => self.read_session(argument).await,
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
                .close_session(self.caller.clone(), session_id)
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
    serde_path_to_error::deserialize(argument).map_err(|error| format!("validation: {error}"))
}

fn answer<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value)
        .map_err(|_| "unavailable: the answer cannot be given to the script".to_owned())
}

fn refusal(error: DomainError) -> String {
    format!("{}: {error}", error.code().as_str())
}
