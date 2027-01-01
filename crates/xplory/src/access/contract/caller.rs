use std::collections::BTreeSet;

use uuid::Uuid;

use crate::kernel::{DomainError, Result};

use super::capability::Capability;
use super::key_id::KeyId;
use super::profile_name::ProfileName;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    key_id: KeyId,
    name: String,
    capabilities: BTreeSet<Capability>,
    profiles: BTreeSet<ProfileName>,
}

impl Caller {
    pub fn new(
        key_id: KeyId,
        name: String,
        capabilities: BTreeSet<Capability>,
        profiles: BTreeSet<ProfileName>,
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

    pub fn profiles(&self) -> impl Iterator<Item = &ProfileName> {
        self.profiles
            .iter()
            .filter(|_| self.can(Capability::Profile))
    }

    pub fn require_profile(&self, profile: &ProfileName) -> Result<()> {
        self.require(Capability::Profile)?;
        if self.profiles.contains(profile) {
            return Ok(());
        }
        Err(DomainError::forbidden(format!(
            "this key may not use the profile {profile}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_named_and_used_only_with_the_profile_capability() {
        let shop = ProfileName::new("shop").unwrap();
        let caller = |capabilities: &[Capability]| {
            Caller::new(
                KeyId::new(Uuid::nil()),
                "agents".to_owned(),
                capabilities.iter().copied().collect(),
                BTreeSet::from([shop.clone()]),
            )
        };
        let allowed = caller(&[Capability::Profile]);
        assert_eq!(allowed.profiles().collect::<Vec<_>>(), [&shop]);
        assert!(allowed.require_profile(&shop).is_ok());
        let other = ProfileName::new("other").unwrap();
        assert!(allowed.require_profile(&other).is_err());
        let refused = caller(&[Capability::Read]);
        assert_eq!(refused.profiles().count(), 0);
        assert!(refused.require_profile(&shop).is_err());
    }
}
