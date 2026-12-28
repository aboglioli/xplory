use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

/// Something a key may do.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Read pages and see its own history.
    Read,
    Search,
    /// Run scripts and stored programs.
    Run,
    /// Use the browser: the `page` group of a read, screenshots, network and sessions.
    Render,
    /// Store and remove programs.
    Programs,
    Saved,
    /// Browse with the stored profiles the key is allowed.
    Profile,
    /// Ask for `request.ignore_robots`.
    IgnoreRobots,
    /// Manage keys and profiles and see every key's history.
    Admin,
}

const ALL_CAPABILITIES: [Capability; 9] = [
    Capability::Read,
    Capability::Search,
    Capability::Run,
    Capability::Render,
    Capability::Programs,
    Capability::Saved,
    Capability::Profile,
    Capability::IgnoreRobots,
    Capability::Admin,
];

impl Capability {
    pub fn all() -> Vec<Self> {
        ALL_CAPABILITIES.to_vec()
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Search => "search",
            Self::Run => "run",
            Self::Render => "render",
            Self::Programs => "programs",
            Self::Saved => "saved",
            Self::Profile => "profile",
            Self::IgnoreRobots => "ignore_robots",
            Self::Admin => "admin",
        }
    }
}

impl FromStr for Capability {
    type Err = DomainError;

    fn from_str(text: &str) -> Result<Self> {
        ALL_CAPABILITIES
            .into_iter()
            .find(|capability| capability.as_str() == text.trim())
            .ok_or_else(|| {
                DomainError::validation(
                    "capabilities",
                    format!("does not know the capability {text}"),
                )
            })
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
