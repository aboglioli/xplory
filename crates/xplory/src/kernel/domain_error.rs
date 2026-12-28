use std::fmt;
use std::result::Result as StdResult;
use std::time::Duration;

use thiserror::Error;

use super::invalid_reason::InvalidReason;
use super::retry_advice::RetryAdvice;

pub type Result<T> = StdResult<T, DomainError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("{field} {message}")]
    Validation {
        field: String,
        message: String,
        reason: InvalidReason,
        conflicts_with: Option<String>,
    },
    #[error("{resource} {id} was not found")]
    NotFound { resource: String, id: String },
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{message}")]
    Limited {
        message: String,
        retry_after: Duration,
    },
    #[error("{0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    Validation,
    NotFound,
    Conflict,
    Forbidden,
    Unauthorized,
    Limited,
    Unavailable,
}

impl DomainError {
    pub fn validation(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::refused(field, message, InvalidReason::Invalid)
    }

    pub fn missing(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::refused(field, message, InvalidReason::Missing)
    }

    pub fn contradiction(
        field: impl Into<String>,
        conflicts_with: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::Validation {
            field: field.into(),
            message: message.into(),
            reason: InvalidReason::Conflict,
            conflicts_with: Some(conflicts_with.into()),
        }
    }

    pub fn refused(
        field: impl Into<String>,
        message: impl Into<String>,
        reason: InvalidReason,
    ) -> Self {
        Self::Validation {
            field: field.into(),
            message: message.into(),
            reason,
            conflicts_with: None,
        }
    }

    pub fn at(self, place: impl Into<String>) -> Self {
        match self {
            Self::Validation {
                message, reason, ..
            } => Self::refused(place, message, reason),
            other => other,
        }
    }

    pub fn is_about(&self, name: &str) -> bool {
        matches!(self, Self::Validation { field, .. } if field == name)
    }

    pub fn within(self, group: &str) -> Self {
        match self {
            Self::Validation {
                field,
                message,
                reason,
                conflicts_with,
            } => Self::Validation {
                field: format!("{group}.{field}"),
                message,
                reason,
                conflicts_with: conflicts_with.map(|other| format!("{group}.{other}")),
            },
            other => other,
        }
    }

    pub fn not_found(resource: impl Into<String>, id: impl fmt::Display) -> Self {
        Self::NotFound {
            resource: resource.into(),
            id: id.to_string(),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::Forbidden(message.into())
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Unauthorized(message.into())
    }

    pub fn limited(message: impl Into<String>, retry_after: Duration) -> Self {
        Self::Limited {
            message: message.into(),
            retry_after,
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable(message.into())
    }

    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Validation { .. } => ErrorCode::Validation,
            Self::NotFound { .. } => ErrorCode::NotFound,
            Self::Conflict(_) => ErrorCode::Conflict,
            Self::Forbidden(_) => ErrorCode::Forbidden,
            Self::Unauthorized(_) => ErrorCode::Unauthorized,
            Self::Limited { .. } => ErrorCode::Limited,
            Self::Unavailable(_) => ErrorCode::Unavailable,
        }
    }
}

impl DomainError {
    pub fn retry(&self) -> RetryAdvice {
        match self {
            Self::Validation { .. } | Self::Conflict(_) => RetryAdvice::WithChanges,
            Self::Limited { .. } | Self::Unavailable(_) => RetryAdvice::Later,
            Self::NotFound { .. } | Self::Forbidden(_) | Self::Unauthorized(_) => {
                RetryAdvice::Never
            }
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Limited { retry_after, .. } => Some(*retry_after),
            _ => None,
        }
    }
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Validation => "validation",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::Forbidden => "forbidden",
            Self::Unauthorized => "unauthorized",
            Self::Limited => "limited",
            Self::Unavailable => "unavailable",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl From<xplory_address::AddressError> for DomainError {
    fn from(error: xplory_address::AddressError) -> Self {
        Self::validation("url", error.to_string())
    }
}

impl From<eventuary::Error> for DomainError {
    fn from(error: eventuary::Error) -> Self {
        Self::unavailable(format!("the event could not be recorded: {error}"))
    }
}
