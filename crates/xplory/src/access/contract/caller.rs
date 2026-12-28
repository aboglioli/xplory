use std::collections::BTreeSet;

use uuid::Uuid;

use crate::kernel::{DomainError, Result};

use super::capability::Capability;
use super::key_id::KeyId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    key_id: KeyId,
    name: String,
    capabilities: BTreeSet<Capability>,
    profiles: BTreeSet<String>,
}

impl Caller {
    pub fn new(
        key_id: KeyId,
        name: String,
        capabilities: BTreeSet<Capability>,
        profiles: BTreeSet<String>,
    ) -> Self {
        Self {
            key_id,
            name,
            capabilities,
            profiles,
        }
    }

    pub fn trusted(name: &str) -> Self {
        Self {
            key_id: KeyId::new(Uuid::nil()),
            name: name.to_owned(),
            capabilities: Capability::all().into_iter().collect(),
            profiles: BTreeSet::new(),
        }
    }

    pub fn key_id(&self) -> KeyId {
        self.key_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn can(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }

    pub fn require(&self, capability: Capability) -> Result<()> {
        if self.can(capability) {
            return Ok(());
        }
        Err(DomainError::forbidden(format!(
            "this key lacks the {capability} capability"
        )))
    }

    pub fn profiles(&self) -> impl Iterator<Item = &str> {
        self.profiles
            .iter()
            .filter(|_| self.can(Capability::Profile))
            .map(String::as_str)
    }

    pub fn require_profile(&self, profile: &str) -> Result<()> {
        self.require(Capability::Profile)?;
        if self.profiles.contains(profile) {
            return Ok(());
        }
        Err(DomainError::forbidden(format!(
            "this key may not use the profile {profile}"
        )))
    }
}
