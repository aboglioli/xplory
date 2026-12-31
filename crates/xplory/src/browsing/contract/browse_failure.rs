use std::fmt;

use thiserror::Error;

use crate::kernel::DomainError;

pub type BrowseResult<T> = Result<T, BrowseFailure>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowseFailureKind {
    Unavailable,
    BlockedAddress,
    RobotsDisallowed,
    Timeout,
    Navigation,
    ElementNotFound,
    Script,
    ProfileBusy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseFailure {
    kind: BrowseFailureKind,
    detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RenderFailure {
    #[error("{0}")]
    Browse(BrowseFailure),
    #[error("{option} is not a valid CSS selector")]
    InvalidSelector { option: String },
    #[error("{0}")]
    Refused(DomainError),
}

impl BrowseFailure {
    pub fn new(kind: BrowseFailureKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    pub fn kind(&self) -> BrowseFailureKind {
        self.kind
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl BrowseFailureKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unavailable => "render_unavailable",
            Self::BlockedAddress => "blocked_address",
            Self::RobotsDisallowed => "robots_disallowed",
            Self::Timeout => "timeout",
            Self::Navigation => "navigation_failed",
            Self::ElementNotFound => "element_not_found",
            Self::Script => "script_failed",
            Self::ProfileBusy => "profile_busy",
        }
    }
}

impl fmt::Display for BrowseFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.kind.as_str(), self.detail)
    }
}

impl std::error::Error for BrowseFailure {}

impl From<BrowseFailure> for DomainError {
    fn from(failure: BrowseFailure) -> Self {
        let message = failure.to_string();
        match failure.kind() {
            BrowseFailureKind::Unavailable | BrowseFailureKind::Timeout => {
                Self::unavailable(message)
            }
            BrowseFailureKind::BlockedAddress | BrowseFailureKind::RobotsDisallowed => {
                Self::forbidden(message)
            }
            BrowseFailureKind::ProfileBusy => Self::conflict(message),
            BrowseFailureKind::Navigation
            | BrowseFailureKind::ElementNotFound
            | BrowseFailureKind::Script => Self::validation("page", message),
        }
    }
}

impl From<BrowseFailure> for RenderFailure {
    fn from(failure: BrowseFailure) -> Self {
        Self::Browse(failure)
    }
}

impl From<DomainError> for RenderFailure {
    fn from(error: DomainError) -> Self {
        Self::Refused(error)
    }
}

impl From<RenderFailure> for DomainError {
    fn from(failure: RenderFailure) -> Self {
        match failure {
            RenderFailure::Browse(failure) => failure.into(),
            RenderFailure::InvalidSelector { option } => {
                Self::validation(option, "is not a valid CSS selector")
            }
            RenderFailure::Refused(error) => error,
        }
    }
}
