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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
}

const STATUSES_ANOTHER_WAY_MAY_PASS: [u16; 4] = [403, 406, 429, 503];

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
            status: None,
        }
    }

    pub fn refused_with_status(status: u16) -> Self {
        Self {
            code: FailureCode::HttpError,
            detail: format!("the server answered {status}"),
            status: Some(status),
        }
    }

    pub fn names_a_status(&self) -> bool {
        self.status.is_some()
    }

    pub fn is_final(&self) -> bool {
        match self.code {
            FailureCode::BlockedAddress
            | FailureCode::RobotsDisallowed
            | FailureCode::InvalidSelection
            | FailureCode::ProfileBusy
            | FailureCode::UnsupportedContent => true,
            FailureCode::HttpError => self
                .status
                .is_some_and(|status| !STATUSES_ANOTHER_WAY_MAY_PASS.contains(&status)),
            _ => false,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_no_other_way_can_change_is_final() {
        for status in [400, 401, 404, 410, 451, 500, 502] {
            assert!(
                ReadFailure::refused_with_status(status).is_final(),
                "{status}"
            );
        }
        for code in [
            FailureCode::BlockedAddress,
            FailureCode::RobotsDisallowed,
            FailureCode::InvalidSelection,
            FailureCode::ProfileBusy,
            FailureCode::UnsupportedContent,
        ] {
            assert!(ReadFailure::new(code, "no").is_final(), "{code:?}");
        }
    }

    #[test]
    fn a_refusal_another_way_may_pass_is_not_final() {
        for status in [403, 406, 429, 503] {
            assert!(
                !ReadFailure::refused_with_status(status).is_final(),
                "{status}"
            );
        }
        for code in [
            FailureCode::Timeout,
            FailureCode::Unreachable,
            FailureCode::TooLarge,
            FailureCode::RenderUnavailable,
        ] {
            assert!(!ReadFailure::new(code, "maybe").is_final(), "{code:?}");
        }
        assert!(!ReadFailure::new(FailureCode::HttpError, "a header is invalid").is_final());
    }

    #[test]
    fn a_failure_stored_without_a_status_still_reads() {
        let stored = r#"{"code":"http_error","detail":"the server answered 404"}"#;
        let failure: ReadFailure = serde_json::from_str(stored).unwrap();
        assert_eq!(failure.code(), FailureCode::HttpError);
        assert!(!failure.is_final());
    }
}
