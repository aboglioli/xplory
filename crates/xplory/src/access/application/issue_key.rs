use std::str::FromStr;
use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::access::contract::{Capability, ProfileName};
use crate::access::domain::{
    Key, KeyGrant, KeyLimits, KeyName, KeyRepository, TokenGenerator, TokenHasher,
};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};

use super::key_dto::{IssuedKeyDto, KeyDto};

#[derive(Debug, Clone)]
pub struct IssueKeyCommand {
    pub name: String,
    pub capabilities: Vec<String>,
    pub profiles: Vec<String>,
    pub requests_per_minute: u32,
    pub concurrent_requests: u32,
    pub daily_cost: u64,
    pub expires_at: Option<String>,
}

pub struct IssueKey {
    keys: Arc<dyn KeyRepository>,
    tokens: Arc<dyn TokenGenerator>,
    hasher: Arc<dyn TokenHasher>,
    ids: Arc<dyn IdGenerator>,
    clock: Arc<dyn Clock>,
}

impl IssueKey {
    pub fn new(
        keys: Arc<dyn KeyRepository>,
        tokens: Arc<dyn TokenGenerator>,
        hasher: Arc<dyn TokenHasher>,
        ids: Arc<dyn IdGenerator>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            keys,
            tokens,
            hasher,
            ids,
            clock,
        }
    }

    pub async fn execute(&self, command: IssueKeyCommand) -> Result<IssuedKeyDto> {
        let name = KeyName::new(&command.name)?;
        let capabilities = command
            .capabilities
            .iter()
            .map(|text| Capability::from_str(text))
            .collect::<Result<_>>()?;
        let limits = KeyLimits::new(
            command.requests_per_minute,
            command.concurrent_requests,
            command.daily_cost,
        )?;
        let expires_at = command
            .expires_at
            .as_deref()
            .map(|text| {
                DateTime::parse_from_rfc3339(text)
                    .map(|at| at.with_timezone(&Utc))
                    .map_err(|_| {
                        DomainError::validation("expires_at", "must be an RFC 3339 instant")
                    })
            })
            .transpose()?;
        let token = self.tokens.generate()?;
        let mut key = Key::issue(
            KeyGrant {
                name,
                prefix: token.prefix().clone(),
                token_hash: self.hasher.hash(&token),
                capabilities,
                profiles: command
                    .profiles
                    .iter()
                    .map(|name| ProfileName::new(name).map_err(|error| error.at("profiles")))
                    .collect::<Result<_>>()?,
                limits,
                expires_at,
            },
            &*self.ids,
            &*self.clock,
        )?;
        self.keys.save(&mut key).await?;
        Ok(IssuedKeyDto {
            key: KeyDto::from(&key),
            token: token.reveal().to_owned(),
        })
    }
}
