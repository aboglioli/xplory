use std::collections::BTreeSet;
use std::num::NonZeroUsize;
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
    Accessibility,
    File,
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
            Self::Accessibility => "accessibility",
            Self::File => "file",
        }
    }

    pub fn needs_browser(&self) -> bool {
        matches!(self, Self::Screenshot | Self::Network | Self::Accessibility)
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
        if !self.contains_any(&[Part::Text, Part::Markdown, Part::Html]) {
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
        for part in Part::ALL {
            assert_eq!(part.as_str().parse::<Part>().unwrap(), part);
        }
        assert!("everything".parse::<Part>().is_err());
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
