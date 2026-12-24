use std::collections::BTreeSet;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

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
    Captured,
    Accessibility,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestedParts(BTreeSet<Part>);

pub(super) const ALL_PARTS: [Part; 15] = [
    Part::Metadata,
    Part::Text,
    Part::Markdown,
    Part::Html,
    Part::Links,
    Part::Data,
    Part::Assets,
    Part::Http,
    Part::Matches,
    Part::Fields,
    Part::Screenshot,
    Part::Network,
    Part::Captured,
    Part::Accessibility,
    Part::File,
];

impl Part {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Html => "html",
            Self::Links => "links",
            Self::Data => "data",
            Self::Assets => "assets",
            Self::Http => "http",
            Self::Matches => "matches",
            Self::Fields => "fields",
            Self::Screenshot => "screenshot",
            Self::Network => "network",
            Self::Captured => "captured",
            Self::Accessibility => "accessibility",
            Self::File => "file",
        }
    }

    pub fn needs_browser(&self) -> bool {
        matches!(
            self,
            Self::Screenshot | Self::Network | Self::Captured | Self::Accessibility
        )
    }
}

impl FromStr for Part {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        ALL_PARTS
            .into_iter()
            .find(|part| part.as_str() == text)
            .ok_or_else(|| {
                DomainError::validation("want", format!("does not know the part {text}"))
            })
    }
}

impl RequestedParts {
    pub fn new(parts: impl IntoIterator<Item = Part>) -> Result<Self> {
        let parts: BTreeSet<Part> = parts.into_iter().collect();
        if parts.is_empty() {
            return Err(DomainError::validation(
                "want",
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

    pub fn contains(&self, part: Part) -> bool {
        self.0.contains(&part)
    }

    pub fn iter(&self) -> impl Iterator<Item = Part> + '_ {
        self.0.iter().copied()
    }

    pub fn contains_any(&self, parts: &[Part]) -> bool {
        parts.iter().any(|part| self.contains(*part))
    }

    pub fn needs_browser(&self) -> bool {
        self.0.iter().any(Part::needs_browser)
    }

    pub fn is_answered_without_reading_the_page(&self) -> bool {
        self.0
            .iter()
            .all(|part| matches!(part, Part::File | Part::Http))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_parses_from_its_own_name() {
        for part in ALL_PARTS {
            assert_eq!(part.as_str().parse::<Part>().unwrap(), part);
        }
        assert!("everything".parse::<Part>().is_err());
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
