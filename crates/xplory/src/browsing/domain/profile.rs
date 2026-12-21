use std::fmt;

use async_trait::async_trait;

use crate::kernel::{DomainError, Result};

use super::browser_engine::BrowserCookie;

#[async_trait]
pub trait ProfileStore: Send + Sync {
    async fn load(&self, name: &ProfileName) -> Result<Option<Vec<BrowserCookie>>>;
    async fn save(&self, name: &ProfileName, cookies: &[BrowserCookie]) -> Result<()>;
    async fn list(&self) -> Result<Vec<ProfileName>>;
    async fn remove(&self, name: &ProfileName) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProfileName(String);

impl ProfileName {
    pub fn new(text: &str) -> Result<Self> {
        let is_valid = !text.is_empty()
            && text.len() <= 64
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
            })
            && text
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric());
        if !is_valid {
            return Err(DomainError::validation(
                "profile",
                "must be 1 to 64 lowercase letters, digits, dashes or underscores",
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
