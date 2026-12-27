use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, from_value, to_value};

use crate::access::contract::Caller;
use crate::kernel::{DomainError, Result};
use crate::reading::application::{
    MetadataDto, ReadContentDto, ReadPageRequest, ReadingApplication,
};
use crate::watching::domain::{Observation, PageObservation, WatchedPageReader};

pub struct LocalWatchedPageReader {
    reading: Arc<ReadingApplication>,
}

impl LocalWatchedPageReader {
    pub fn new(reading: Arc<ReadingApplication>) -> Self {
        Self { reading }
    }
}

#[async_trait]
impl WatchedPageReader for LocalWatchedPageReader {
    async fn observe(&self, caller: &Caller, request: &Value) -> Result<PageObservation> {
        let mut request: ReadPageRequest = from_value(request.clone())
            .map_err(|error| DomainError::validation("read", error.to_string()))?;
        request.limits.max_age_seconds = Some(0);
        let read = self
            .reading
            .read_page
            .execute(request.into_command(caller.clone()))
            .await?;
        let outcome = match (read.failure, read.content.and_then(watched)) {
            (Some(failure), _) => Err(failure.detail),
            (None, Some(observation)) if !observation.is_empty() => Ok(observation),
            (None, _) => Err("the read holds nothing to compare".to_owned()),
        };
        Ok(PageObservation {
            read_id: Some(read.id),
            cost: read.cost,
            outcome,
        })
    }
}

fn watched(content: ReadContentDto) -> Option<Observation> {
    if let Some(value) = content.fields.or(content.program) {
        return Some(Observation::of_value(&value));
    }
    if let Some(matches) = content.matches {
        return Some(Observation::of_text(&matches.join("\n")));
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
