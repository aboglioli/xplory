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
    State { cookies: Vec<ExportedCookie> },
    List(Vec<ExportedCookie>),
}

#[derive(Deserialize)]
struct ExportedCookie {
    #[serde(flatten)]
    cookie: BrowserCookie,
    #[serde(default)]
    expires: Option<f64>,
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

impl From<ExportedCookie> for BrowserCookie {
    fn from(exported: ExportedCookie) -> Self {
        Self {
            expires: exported
                .expires
                .filter(|expires| *expires > 0.0)
                .map(|expires| expires as i64),
            ..exported.cookie
        }
    }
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
        let cookies: Vec<BrowserCookie> = cookies.into_iter().map(BrowserCookie::from).collect();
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
