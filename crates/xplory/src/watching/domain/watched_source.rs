use std::result::Result as StdResult;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::access::contract::{Caller, KeyId};
use crate::kernel::Result;

use super::watch_condition::Observation;
use super::watched_read::WatchedRead;

const REDACTED: &str = "redacted";
const GATED: &str = "a sign-in or a consent page answered instead of the content";
const STILL_LOADING: &str = "the page still showed its loading text in place of a value";

#[async_trait]
pub trait WatchedSourceReader: Send + Sync {
    async fn ask(&self, caller: &Caller, source: &WatchedSource) -> Result<SourceAnswer>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchedSource {
    Page(Box<WatchedRead>),
    Program { name: String, input: Value },
}

#[async_trait]
pub trait WatchOwnerDirectory: Send + Sync {
    async fn caller(&self, owner: KeyId) -> Result<OwnerStanding>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerStanding {
    Active(Caller),
    OverBudget,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceAnswer {
    pub read_id: Option<String>,
    pub cost: u64,
    pub outcome: StdResult<AnsweredContent, String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnsweredContent {
    pub value: Option<Value>,
    pub is_gated: bool,
    pub is_still_loading: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceObservation {
    pub read_id: Option<String>,
    pub cost: u64,
    pub outcome: StdResult<Observation, String>,
}

impl WatchedSource {
    pub fn page(read: WatchedRead) -> Self {
        Self::Page(Box::new(read))
    }

    pub fn address(&self) -> Option<&str> {
        match self {
            Self::Page(read) => Some(read.address()),
            Self::Program { .. } => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Page(read) => read.address(),
            Self::Program { name, .. } => name,
        }
    }

    pub fn without_secrets(&self) -> Self {
        match self {
            Self::Page(read) => Self::page(read.without_secrets()),
            Self::Program { name, input: _ } => Self::Program {
                name: name.clone(),
                input: Value::from(REDACTED),
            },
        }
    }

    pub fn observation_in(&self, answer: SourceAnswer) -> SourceObservation {
        SourceObservation {
            read_id: answer.read_id,
            cost: answer.cost,
            outcome: answer.outcome.and_then(|content| self.comparable(content)),
        }
    }

    fn comparable(&self, content: AnsweredContent) -> StdResult<Observation, String> {
        if content.is_gated {
            return Err(GATED.to_owned());
        }
        if content.is_still_loading {
            return Err(STILL_LOADING.to_owned());
        }
        content
            .value
            .filter(|value| !value.is_null())
            .map(|value| Observation::of_value(&value))
            .filter(|observation| !observation.is_empty())
            .ok_or_else(|| {
                let source = match self {
                    Self::Page(_) => "the read",
                    Self::Program { .. } => "the program",
                };
                format!("{source} gave nothing to compare")
            })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;

    fn page() -> WatchedSource {
        let request = from_value(json!({ "url": "https://shop.example/p/1" })).unwrap();
        WatchedSource::page(WatchedRead::new(request).unwrap())
    }

    fn seen(source: &WatchedSource, content: AnsweredContent) -> StdResult<Observation, String> {
        source
            .observation_in(SourceAnswer {
                read_id: None,
                cost: 1,
                outcome: Ok(content),
            })
            .outcome
    }

    fn showing(value: Value) -> AnsweredContent {
        AnsweredContent {
            value: Some(value),
            ..AnsweredContent::default()
        }
    }

    #[test]
    fn a_page_that_hides_its_content_is_a_failed_check_whatever_it_says() {
        let gated = AnsweredContent {
            is_gated: true,
            ..showing(json!("Sign in"))
        };
        assert_eq!(seen(&page(), gated).unwrap_err(), GATED);
        let loading = AnsweredContent {
            is_still_loading: true,
            ..showing(json!("Loading price..."))
        };
        assert_eq!(seen(&page(), loading).unwrap_err(), STILL_LOADING);
    }

    #[test]
    fn an_answer_without_content_is_a_failed_check_of_the_source_that_gave_it() {
        let program = WatchedSource::Program {
            name: "prices".to_owned(),
            input: Value::Null,
        };
        for nothing in [json!(null), json!(""), json!({})] {
            assert_eq!(
                seen(&page(), showing(nothing.clone())).unwrap_err(),
                "the read gave nothing to compare"
            );
            assert_eq!(
                seen(&program, showing(nothing)).unwrap_err(),
                "the program gave nothing to compare"
            );
        }
        assert!(seen(&page(), AnsweredContent::default()).is_err());
        let price = seen(&page(), showing(json!({ "price": "$ 10,50" }))).unwrap();
        assert_eq!(price.number(), Some(10.5));
    }
}
