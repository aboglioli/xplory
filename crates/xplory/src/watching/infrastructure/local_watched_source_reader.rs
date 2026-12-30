use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json, to_value};

use crate::access::contract::Caller;
use crate::kernel::Result;
use crate::reading::contract::{
    MatchesDto, MetadataDto, ReadContentDto, ReadNoteCode, ReadingFacade,
};
use crate::scripting::contract::{RunProgramCommand, ScriptingFacade};
use crate::watching::domain::{
    AnsweredContent, ComparedPart, SourceAnswer, WatchedRead, WatchedSource, WatchedSourceReader,
};

pub struct LocalWatchedSourceReader {
    reading: Arc<dyn ReadingFacade>,
    scripting: Arc<dyn ScriptingFacade>,
}

impl LocalWatchedSourceReader {
    pub fn new(reading: Arc<dyn ReadingFacade>, scripting: Arc<dyn ScriptingFacade>) -> Self {
        Self { reading, scripting }
    }

    async fn read(&self, caller: &Caller, watched: &WatchedRead) -> Result<SourceAnswer> {
        let read = self
            .reading
            .read_page(caller.clone(), watched.fresh_request())
            .await
            .map_err(|error| match error.is_about("url") {
                true => error,
                false => error.within("read"),
            })?;
        let is_noted = |code| read.notes.iter().any(|note| note.code == code);
        Ok(SourceAnswer {
            cost: read.cost,
            outcome: match read.failure {
                Some(failure) => Err(failure.detail),
                None => Ok(AnsweredContent {
                    is_gated: is_noted(ReadNoteCode::Gated),
                    is_still_loading: is_noted(ReadNoteCode::Placeholder),
                    value: read
                        .content
                        .and_then(|content| value_of(watched.compared(), content)),
                }),
            },
            read_id: Some(read.id),
        })
    }

    async fn run(&self, caller: &Caller, program: &str, input: &Value) -> Result<SourceAnswer> {
        let run = self
            .scripting
            .run_program(RunProgramCommand {
                caller: caller.clone(),
                program: program.to_owned(),
                input: input.clone(),
            })
            .await
            .map_err(|error| error.within("run"))?;
        Ok(SourceAnswer {
            read_id: None,
            cost: run.cost,
            outcome: match run.failure {
                Some(failure) => Err(failure.detail),
                None => Ok(AnsweredContent {
                    value: run.value,
                    ..AnsweredContent::default()
                }),
            },
        })
    }
}

#[async_trait]
impl WatchedSourceReader for LocalWatchedSourceReader {
    async fn ask(&self, caller: &Caller, source: &WatchedSource) -> Result<SourceAnswer> {
        match source {
            WatchedSource::Page(read) => self.read(caller, read).await,
            WatchedSource::Program { name, input } => self.run(caller, name, input).await,
        }
    }
}

fn value_of(part: ComparedPart, content: ReadContentDto) -> Option<Value> {
    match part {
        ComparedPart::Text => content.text.map(Value::from),
        ComparedPart::Markdown => content.markdown.map(Value::from),
        ComparedPart::Html => content.html.map(Value::from),
        ComparedPart::Fields => content.fields,
        ComparedPart::Matches => content.matches.map(|matches| match matches {
            MatchesDto::One(passages) => Value::from(passages.join("\n")),
            MatchesDto::Named(passages) => json!(passages),
        }),
        ComparedPart::Metadata => content.metadata.and_then(|metadata| {
            to_value(MetadataDto {
                sources: BTreeMap::new(),
                ..metadata
            })
            .ok()
        }),
        ComparedPart::Links => content.links.and_then(|links| to_value(links).ok()),
    }
}
