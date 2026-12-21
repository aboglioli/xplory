use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Read,
    Search,
    Run,
    Render,
    Programs,
    Saved,
    Profile,
    IgnoreRobots,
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
