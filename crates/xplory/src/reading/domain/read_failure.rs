use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    BlockedAddress,
    RobotsDisallowed,
    Timeout,
    TooLarge,
    HttpError,
    Unreachable,
    UnsupportedContent,
    InvalidSelection,
    BudgetExceeded,
    RenderUnavailable,
    ProgramFailed,
    ProfileBusy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFailure {
    code: FailureCode,
    detail: String,
}

impl FailureCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::BlockedAddress => "blocked_address",
            Self::RobotsDisallowed => "robots_disallowed",
            Self::Timeout => "timeout",
            Self::TooLarge => "too_large",
            Self::HttpError => "http_error",
            Self::Unreachable => "unreachable",
            Self::UnsupportedContent => "unsupported_content",
            Self::InvalidSelection => "invalid_selection",
            Self::BudgetExceeded => "budget_exceeded",
            Self::RenderUnavailable => "render_unavailable",
            Self::ProgramFailed => "program_failed",
            Self::ProfileBusy => "profile_busy",
        }
    }
}

impl ReadFailure {
    pub fn new(code: FailureCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    pub fn code(&self) -> FailureCode {
        self.code
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for ReadFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for ReadFailure {}
