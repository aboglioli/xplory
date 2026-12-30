use std::fmt;

use serde::{Deserialize, Serialize};

use crate::kernel::RetryAdvice;

use super::read_plan::ReadStep;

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
    ActionFailed,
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
    pub const ALL: [Self; 12] = [
        Self::BlockedAddress,
        Self::RobotsDisallowed,
        Self::Timeout,
        Self::TooLarge,
        Self::HttpError,
        Self::Unreachable,
        Self::UnsupportedContent,
        Self::InvalidSelection,
        Self::BudgetExceeded,
        Self::RenderUnavailable,
        Self::ActionFailed,
        Self::ProfileBusy,
    ];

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
            Self::ActionFailed => "action_failed",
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

    pub fn supersedes(&self, answer: Option<ReadStep>, previous: Option<&Self>) -> bool {
        match answer {
            Some(step) if step.asks_the_page() => false,
            Some(_) => self.is_final(),
            None => {
                self.is_final()
                    || self.names_a_status()
                    || !previous.is_some_and(Self::names_a_status)
            }
        }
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

    pub fn retry(&self, has_tried_a_browser: bool) -> RetryAdvice {
        match self.code {
            FailureCode::Timeout
            | FailureCode::Unreachable
            | FailureCode::RenderUnavailable
            | FailureCode::ProfileBusy => RetryAdvice::Later,
            FailureCode::TooLarge | FailureCode::InvalidSelection | FailureCode::BudgetExceeded => {
                RetryAdvice::WithChanges
            }
            FailureCode::BlockedAddress
            | FailureCode::RobotsDisallowed
            | FailureCode::UnsupportedContent
            | FailureCode::ActionFailed => RetryAdvice::Never,
            FailureCode::HttpError => match self.status {
                Some(429 | 500..=599) => RetryAdvice::Later,
                Some(status)
                    if STATUSES_ANOTHER_WAY_MAY_PASS.contains(&status) && !has_tried_a_browser =>
                {
                    RetryAdvice::WithBrowser
                }
                _ => RetryAdvice::Never,
            },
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
    fn a_later_failure_keeps_the_best_evidence_already_found() {
        let refused = ReadFailure::refused_with_status(403);
        let missing = ReadFailure::refused_with_status(404);
        let timeout = ReadFailure::new(FailureCode::Timeout, "timed out");
        assert!(!timeout.supersedes(None, Some(&refused)));
        assert!(refused.supersedes(None, Some(&timeout)));
        assert!(!timeout.supersedes(Some(ReadStep::Site), None));
        assert!(missing.supersedes(Some(ReadStep::Site), None));
        assert!(!missing.supersedes(Some(ReadStep::Fetch), None));
    }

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
    fn the_advice_says_what_a_caller_can_do_next() {
        let refused = ReadFailure::refused_with_status;
        assert_eq!(refused(403).retry(false), RetryAdvice::WithBrowser);
        assert_eq!(refused(403).retry(true), RetryAdvice::Never);
        assert_eq!(refused(404).retry(false), RetryAdvice::Never);
        for status in [429, 500, 503] {
            assert_eq!(refused(status).retry(false), RetryAdvice::Later, "{status}");
        }
        let failed = |code| ReadFailure::new(code, "no").retry(false);
        assert_eq!(failed(FailureCode::Timeout), RetryAdvice::Later);
        assert_eq!(
            failed(FailureCode::BudgetExceeded),
            RetryAdvice::WithChanges
        );
        assert_eq!(failed(FailureCode::BlockedAddress), RetryAdvice::Never);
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
