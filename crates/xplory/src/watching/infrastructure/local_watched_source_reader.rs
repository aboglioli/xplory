use std::collections::BTreeMap;
use std::result::Result as StdResult;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, from_value, json, to_value};

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};
use crate::reading::application::{
    MatchesDto, MetadataDto, ReadContentDto, ReadNoteCode, ReadPageRequest, ReadingApplication,
};
use crate::scripting::contract::{RunProgramCommand, ScriptingFacade};
use crate::watching::domain::{Observation, SourceObservation, WatchedSource, WatchedSourceReader};

const GATED: &str = "a sign-in or a consent page answered instead of the content";
const STILL_LOADING: &str = "the page still showed its loading text in place of a value";

pub struct LocalWatchedSourceReader {
    reading: Arc<ReadingApplication>,
    scripting: Arc<dyn ScriptingFacade>,
}

impl LocalWatchedSourceReader {
    pub fn new(reading: Arc<ReadingApplication>, scripting: Arc<dyn ScriptingFacade>) -> Self {
        Self { reading, scripting }
    }

    async fn read(&self, caller: &Caller, request: &Value) -> Result<SourceObservation> {
        let mut request: ReadPageRequest = from_value(request.clone())
            .map_err(|error| DomainError::validation("read", error.to_string()))?;
        request.limits.max_age_seconds = Some(0);
        let read = self
            .reading
            .read_page
            .execute(request.into_command(caller.clone()))
            .await
            .map_err(|error| match error.is_about("url") {
                true => error,
                false => error.within("read"),
            })?;
        let is_noted = |code| read.notes.iter().any(|note| note.code == code);
        let is_gated = is_noted(ReadNoteCode::Gated);
        let is_loading = is_noted(ReadNoteCode::Placeholder);
        Ok(SourceObservation {
            read_id: Some(read.id),
            cost: read.cost,
            outcome: match read.failure {
                Some(failure) => Err(failure.detail),
                None if is_gated => Err(GATED.to_owned()),
                None if is_loading => Err(STILL_LOADING.to_owned()),
                None => comparable(read.content.and_then(watched), "the read"),
            },
        })
    }

    async fn run(
        &self,
        caller: &Caller,
        program: &str,
        input: &Value,
    ) -> Result<SourceObservation> {
        let run = self
            .scripting
            .run_program(RunProgramCommand {
                caller: caller.clone(),
                program: program.to_owned(),
                input: input.clone(),
            })
            .await
            .map_err(|error| error.within("run"))?;
        Ok(SourceObservation {
            read_id: None,
            cost: run.cost,
            outcome: match run.failure {
                Some(failure) => Err(failure.detail),
                None => comparable(
                    run.value
                        .filter(|value| !value.is_null())
                        .map(|value| Observation::of_value(&value)),
                    "the program",
                ),
            },
        })
    }
}

#[async_trait]
impl WatchedSourceReader for LocalWatchedSourceReader {
    async fn observe(&self, caller: &Caller, source: &WatchedSource) -> Result<SourceObservation> {
        match source {
            WatchedSource::Page { request, .. } => self.read(caller, request).await,
            WatchedSource::Program { name, input } => self.run(caller, name, input).await,
        }
    }
}

fn comparable(seen: Option<Observation>, source: &str) -> StdResult<Observation, String> {
    seen.filter(|observation| !observation.is_empty())
        .ok_or_else(|| format!("{source} gave nothing to compare"))
}

fn watched(content: ReadContentDto) -> Option<Observation> {
    if let Some(value) = content.fields {
        return Some(Observation::of_value(&value));
    }
    if let Some(matches) = content.matches {
        return Some(match matches {
            MatchesDto::One(passages) => Observation::of_text(&passages.join("\n")),
            MatchesDto::Named(passages) => Observation::of_value(&json!(passages)),
        });
    }
    content
        .text
        .or(content.markdown)
        .or(content.html)
        .map(|text| Observation::of_text(&text))
        .or_else(|| {
            content
                .metadata
                .map(|metadata| MetadataDto {
                    sources: BTreeMap::new(),
                    ..metadata
                })
                .and_then(|metadata| to_value(metadata).ok())
                .map(|metadata| Observation::of_value(&metadata))
        })
        .or_else(|| {
            content
                .links
                .and_then(|links| to_value(links).ok())
                .map(|links| Observation::of_value(&links))
        })
}
