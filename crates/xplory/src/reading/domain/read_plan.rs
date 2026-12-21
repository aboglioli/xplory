use std::fmt;
use std::str::FromStr;

use crate::kernel::{DomainError, Result};

use super::page::ExtractedParts;
use super::requested_parts::{Part, RequestedParts};

const MIN_READABLE_TEXT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadVia {
    Auto,
    Head,
    Http,
    Browser,
    Program(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadStep {
    Site,
    Head,
    Http,
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadWay {
    step: ReadStep,
    by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPlan(Vec<ReadStep>);

impl ReadVia {
    pub fn program(&self) -> Option<&str> {
        match self {
            Self::Program(name) => Some(name),
            _ => None,
        }
    }
}

impl FromStr for ReadVia {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        match text.trim() {
            "auto" => Ok(Self::Auto),
            "head" => Ok(Self::Head),
            "http" => Ok(Self::Http),
            "browser" => Ok(Self::Browser),
            other => other
                .strip_prefix("program:")
                .filter(|name| !name.is_empty())
                .map(|name| Self::Program(name.to_owned()))
                .ok_or_else(|| {
                    DomainError::validation(
                        "via",
                        "must be auto, head, http, browser or program:<name>",
                    )
                }),
        }
    }
}

impl fmt::Display for ReadVia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => formatter.write_str("auto"),
            Self::Head => formatter.write_str("head"),
            Self::Http => formatter.write_str("http"),
            Self::Browser => formatter.write_str("browser"),
            Self::Program(name) => write!(formatter, "program:{name}"),
        }
    }
}

impl ReadStep {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Site => "site",
            Self::Head => "head",
            Self::Http => "http",
            Self::Browser => "browser",
        }
    }
}

impl ReadWay {
    pub fn by(step: ReadStep, name: Option<&str>) -> Self {
        Self {
            step,
            by: name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
        }
    }

    pub fn step(&self) -> ReadStep {
        self.step
    }
}

impl From<ReadStep> for ReadWay {
    fn from(step: ReadStep) -> Self {
        Self { step, by: None }
    }
}

impl fmt::Display for ReadWay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.by {
            Some(name) => write!(formatter, "{}:{name}", self.step.as_str()),
            None => formatter.write_str(self.step.as_str()),
        }
    }
}

impl FromStr for ReadWay {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        let (step, name) = match text.split_once(':') {
            Some((step, name)) => (step, Some(name)),
            None => (text, None),
        };
        let step = match step {
            "site" => ReadStep::Site,
            "head" => ReadStep::Head,
            "http" => ReadStep::Http,
            "browser" => ReadStep::Browser,
            _ => {
                return Err(DomainError::validation(
                    "step",
                    "is not a known way to read",
                ));
            }
        };
        Ok(Self::by(step, name))
    }
}

impl ReadPlan {
    pub fn new(via: &ReadVia, parts: &RequestedParts, can_render: bool) -> Result<Self> {
        let steps = match via {
            ReadVia::Head if parts.is_answered_by_the_head() => vec![ReadStep::Head],
            ReadVia::Head => {
                return Err(DomainError::validation(
                    "via",
                    "head answers only the metadata and response parts",
                ));
            }
            ReadVia::Http if parts.needs_browser() => {
                return Err(DomainError::validation(
                    "via",
                    "screenshot, network and accessibility need the browser",
                ));
            }
            ReadVia::Http => vec![ReadStep::Http],
            ReadVia::Browser => vec![ReadStep::Browser],
            ReadVia::Program(_) => Vec::new(),
            ReadVia::Auto if parts.needs_browser() => vec![ReadStep::Browser],
            ReadVia::Auto => {
                let mut steps = Vec::new();
                if parts.is_answered_by_the_head() {
                    steps.push(ReadStep::Head);
                }
                steps.push(ReadStep::Http);
                if can_render {
                    steps.push(ReadStep::Browser);
                }
                steps
            }
        };
        Ok(Self(steps))
    }

    pub fn steps(&self) -> &[ReadStep] {
        &self.0
    }
}

pub fn is_sufficient(parts: &RequestedParts, extracted: &ExtractedParts) -> bool {
    let signals = extracted.signals;
    let wants_content = [Part::Text, Part::Markdown, Part::Excerpts, Part::Links]
        .into_iter()
        .any(|part| parts.contains(part));
    if wants_content
        && (signals.asks_for_scripting
            || (signals.text_length < MIN_READABLE_TEXT && signals.script_count > 0))
    {
        return false;
    }
    if parts.contains(Part::Metadata)
        && extracted
            .metadata
            .as_ref()
            .is_some_and(|metadata| metadata.title.is_none())
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::{MetadataSource, PageMetadata, PageSignals, Sourced};

    use super::*;

    fn parts(list: &[Part]) -> RequestedParts {
        RequestedParts::new(list.iter().copied()).unwrap()
    }

    #[test]
    fn auto_starts_at_the_cheapest_step_that_can_answer() {
        let metadata = ReadPlan::new(&ReadVia::Auto, &parts(&[Part::Metadata]), true).unwrap();
        assert_eq!(
            metadata.steps(),
            [ReadStep::Head, ReadStep::Http, ReadStep::Browser]
        );
        let text = ReadPlan::new(&ReadVia::Auto, &parts(&[Part::Text]), true).unwrap();
        assert_eq!(text.steps(), [ReadStep::Http, ReadStep::Browser]);
        let screenshot = ReadPlan::new(&ReadVia::Auto, &parts(&[Part::Screenshot]), true).unwrap();
        assert_eq!(screenshot.steps(), [ReadStep::Browser]);
    }

    #[test]
    fn auto_never_plans_the_browser_when_nothing_can_render() {
        let plan = ReadPlan::new(&ReadVia::Auto, &parts(&[Part::Text]), false).unwrap();
        assert_eq!(plan.steps(), [ReadStep::Http]);
    }

    #[test]
    fn an_explicit_step_that_cannot_answer_is_refused() {
        assert!(ReadPlan::new(&ReadVia::Head, &parts(&[Part::Text]), true).is_err());
        assert!(ReadPlan::new(&ReadVia::Http, &parts(&[Part::Screenshot]), true).is_err());
        assert_eq!(
            ReadPlan::new(&ReadVia::Browser, &parts(&[Part::Text]), false)
                .unwrap()
                .steps(),
            [ReadStep::Browser]
        );
    }

    #[test]
    fn via_parses_and_prints_the_same_text() {
        for text in ["auto", "head", "http", "browser", "program:prices"] {
            assert_eq!(text.parse::<ReadVia>().unwrap().to_string(), text);
        }
        assert!("program:".parse::<ReadVia>().is_err());
        assert!("magic".parse::<ReadVia>().is_err());
    }

    #[test]
    fn a_page_that_asks_for_scripting_is_not_enough_for_content() {
        let shell = ExtractedParts {
            signals: PageSignals {
                text_length: 20,
                script_count: 3,
                asks_for_scripting: false,
            },
            ..ExtractedParts::default()
        };
        assert!(!is_sufficient(&parts(&[Part::Markdown]), &shell));
        let article = ExtractedParts {
            signals: PageSignals {
                text_length: 5000,
                script_count: 3,
                asks_for_scripting: false,
            },
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Markdown]), &article));
    }

    #[test]
    fn metadata_without_a_title_is_not_enough() {
        let untitled = ExtractedParts {
            metadata: Some(PageMetadata::default()),
            ..ExtractedParts::default()
        };
        assert!(!is_sufficient(&parts(&[Part::Metadata]), &untitled));
        let titled = ExtractedParts {
            metadata: Some(PageMetadata {
                title: Some(Sourced::new("A title".to_owned(), MetadataSource::Html)),
                ..PageMetadata::default()
            }),
            ..ExtractedParts::default()
        };
        assert!(is_sufficient(&parts(&[Part::Metadata]), &titled));
    }
}
