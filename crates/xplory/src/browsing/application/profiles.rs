use std::sync::Arc;

use serde::Deserialize;

use crate::access::contract::{Caller, Capability};
use crate::browsing::domain::{BrowserCookie, ProfileName, ProfileStore};
use crate::kernel::{DomainError, Result};

const MAX_COOKIES: usize = 5000;

#[derive(Debug, Clone)]
pub struct ImportProfileCommand {
    pub caller: Caller,
    pub name: String,
    pub cookies_json: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CookieDocument {
    State { cookies: Vec<BrowserCookie> },
    List(Vec<BrowserCookie>),
}

pub struct ImportProfile {
    profiles: Arc<dyn ProfileStore>,
}

pub struct ListProfiles {
    profiles: Arc<dyn ProfileStore>,
}

pub struct RemoveProfile {
    profiles: Arc<dyn ProfileStore>,
}

impl ImportProfile {
    pub fn new(profiles: Arc<dyn ProfileStore>) -> Self {
        Self { profiles }
    }

    pub async fn execute(&self, command: ImportProfileCommand) -> Result<usize> {
        command.caller.require(Capability::Admin)?;
        let name = ProfileName::new(&command.name)?;
        let document: CookieDocument =
            serde_json::from_str(&command.cookies_json).map_err(|_| {
                DomainError::validation(
                    "cookies",
                    "must be a list of cookies or a storage state with a cookies list",
                )
            })?;
        let (CookieDocument::State { cookies } | CookieDocument::List(cookies)) = document;
        if cookies.len() > MAX_COOKIES {
            return Err(DomainError::validation(
                "cookies",
                format!("must hold at most {MAX_COOKIES} cookies"),
            ));
        }
        if cookies
            .iter()
            .any(|cookie| cookie.name.is_empty() || cookie.domain.is_empty())
        {
            return Err(DomainError::validation(
                "cookies",
                "every cookie needs a name and a domain",
            ));
        }
        self.profiles.save(&name, &cookies).await?;
        Ok(cookies.len())
    }
}

impl ListProfiles {
    pub fn new(profiles: Arc<dyn ProfileStore>) -> Self {
        Self { profiles }
    }

    pub async fn execute(&self, caller: Caller) -> Result<Vec<String>> {
        caller.require(Capability::Admin)?;
        Ok(self
            .profiles
            .list()
            .await?
            .iter()
            .map(ToString::to_string)
            .collect())
    }
}

impl RemoveProfile {
    pub fn new(profiles: Arc<dyn ProfileStore>) -> Self {
        Self { profiles }
    }

    pub async fn execute(&self, caller: Caller, name: String) -> Result<()> {
        caller.require(Capability::Admin)?;
        self.profiles.remove(&ProfileName::new(&name)?).await
    }
}
