use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

use super::read_plan::ReadStep;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Metadata,
    Text,
    Markdown,
    Html,
    Links,
    Data,
    Assets,
    Http,
    Matches,
    Fields,
    Screenshot,
    Network,
    Accessibility,
    File,
}

struct PartProfile {
    name: &'static str,
    ways: &'static [ReadStep],
    traits: &'static [PartTrait],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartTrait {
    Document,
    OpenPage,
    Content,
    Scoped,
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestedParts(BTreeSet<Part>);

impl Part {
    pub const ALL: [Self; 14] = [
        Self::Metadata,
        Self::Text,
        Self::Markdown,
        Self::Html,
        Self::Links,
        Self::Data,
        Self::Assets,
        Self::Http,
        Self::Matches,
        Self::Fields,
        Self::Screenshot,
        Self::Network,
        Self::Accessibility,
        Self::File,
    ];

    fn profile(self) -> PartProfile {
        use PartTrait::{Content, Document, OpenPage, Scoped, Snapshot};

        const LIVE: &[ReadStep] = &[ReadStep::Browser];
        const PAGE: &[ReadStep] = &[ReadStep::Fetch, ReadStep::Browser];
        const HEAD: &[ReadStep] = &[ReadStep::Partial, ReadStep::Fetch, ReadStep::Browser];
        const SENT: &[ReadStep] = &[ReadStep::Fetch];

        let (name, ways, traits): (_, _, &'static [PartTrait]) = match self {
            Self::Metadata => ("metadata", &ReadStep::ALL as _, &[Document, OpenPage]),
            Self::Text => (
                "text",
                PAGE,
                &[Document, OpenPage, Content, Scoped, Snapshot],
            ),
            Self::Markdown => (
                "markdown",
                PAGE,
                &[Document, OpenPage, Content, Scoped, Snapshot],
            ),
            Self::Html => ("html", PAGE, &[Document, OpenPage, Scoped, Snapshot]),
            Self::Links => ("links", PAGE, &[Document, OpenPage, Content, Scoped]),
            Self::Data => ("data", PAGE, &[Document, OpenPage]),
            Self::Assets => ("assets", PAGE, &[Document, OpenPage, Scoped]),
            Self::Http => ("http", HEAD, &[]),
            Self::Matches => ("matches", PAGE, &[Document, OpenPage, Content, Scoped]),
            Self::Fields => ("fields", PAGE, &[Document, OpenPage, Content]),
            Self::Screenshot => ("screenshot", LIVE, &[Document, OpenPage]),
            Self::Network => ("network", LIVE, &[Document]),
            Self::Accessibility => ("accessibility", LIVE, &[Document]),
            Self::File => ("file", SENT, &[]),
        };
        PartProfile { name, ways, traits }
    }

    pub fn as_str(&self) -> &'static str {
        self.profile().name
    }

    pub fn is_answered_by(&self, step: ReadStep) -> bool {
        self.profile().ways.contains(&step)
    }

    pub fn needs_browser(&self) -> bool {
        self.profile().ways.iter().all(ReadStep::drives_a_page)
    }

    pub fn is_content(&self) -> bool {
        self.has(PartTrait::Content)
    }

    pub fn is_scoped(&self) -> bool {
        self.has(PartTrait::Scoped)
    }

    pub fn is_answered_by_an_open_page(&self) -> bool {
        self.has(PartTrait::OpenPage)
    }

    fn has(self, wanted: PartTrait) -> bool {
        self.profile().traits.contains(&wanted)
    }
}

impl FromStr for Part {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|part| part.as_str() == text)
            .ok_or_else(|| {
                DomainError::validation("select", format!("does not know the part {text}"))
            })
    }
}

impl RequestedParts {
    pub fn new(parts: impl IntoIterator<Item = Part>) -> Result<Self> {
        let parts: BTreeSet<Part> = parts.into_iter().collect();
        if parts.is_empty() {
            return Err(DomainError::validation(
                "select",
                "must name at least one part",
            ));
        }
        Ok(Self(parts))
    }

    pub fn only(part: Part) -> Self {
        Self(BTreeSet::from([part]))
    }

    pub fn default_parts() -> Self {
        Self(BTreeSet::from([Part::Metadata, Part::Markdown]))
    }

    pub fn snapshot_limit(&self, chars: usize, maximum: usize) -> Result<NonZeroUsize> {
        if !self.iter().any(|part| part.has(PartTrait::Snapshot)) {
            return Err(DomainError::validation(
                "limits.snapshot_chars",
                "requires text, markdown or html",
            ));
        }
        NonZeroUsize::new(chars)
            .filter(|limit| limit.get() <= maximum)
            .ok_or_else(|| {
                DomainError::validation(
                    "limits.snapshot_chars",
                    format!("must be between 1 and {maximum}"),
                )
            })
    }

    pub fn contains(&self, part: Part) -> bool {
        self.0.contains(&part)
    }

    pub fn iter(&self) -> impl Iterator<Item = Part> + '_ {
        self.0.iter().copied()
    }

    pub fn needs_browser(&self) -> bool {
        self.0.iter().any(Part::needs_browser)
    }

    pub fn is_answered_without_reading_the_page(&self) -> bool {
        !self.iter().any(|part| part.has(PartTrait::Document))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_parses_from_its_own_name() {
        for part in Part::ALL {
            assert_eq!(part.as_str().parse::<Part>().unwrap(), part);
        }
        assert!("everything".parse::<Part>().is_err());
    }

    #[test]
    fn a_part_that_a_scope_cuts_or_that_holds_content_is_taken_from_the_document() {
        for part in Part::ALL {
            let is_from_the_document =
                !RequestedParts::only(part).is_answered_without_reading_the_page();
            assert!(!part.is_scoped() || is_from_the_document, "{part:?}");
            assert!(!part.is_content() || is_from_the_document, "{part:?}");
            assert!(
                ReadStep::ALL
                    .into_iter()
                    .any(|step| part.is_answered_by(step)),
                "{part:?}"
            );
        }
    }

    #[test]
    fn only_selected_textual_parts_can_keep_a_bounded_snapshot() {
        let ordinary = RequestedParts::default_parts();
        assert_eq!(ordinary.snapshot_limit(20, 20).unwrap().get(), 20);
        assert!(ordinary.snapshot_limit(0, 20).is_err());
        assert!(ordinary.snapshot_limit(21, 20).is_err());
        assert!(
            RequestedParts::new([Part::Fields])
                .unwrap()
                .snapshot_limit(1, 20)
                .is_err()
        );
    }

    #[test]
    fn an_empty_request_is_refused() {
        assert!(RequestedParts::new([]).is_err());
    }

    #[test]
    fn a_screenshot_needs_a_browser() {
        assert!(
            RequestedParts::new([Part::Text, Part::Screenshot])
                .unwrap()
                .needs_browser()
        );
        assert!(!RequestedParts::default_parts().needs_browser());
    }
}
