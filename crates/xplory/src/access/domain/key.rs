use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use eventuary::{AggregateVersion, Changes, EventCollector, OrganizationId};

use crate::access::contract::{Caller, Capability, KeyId, KeyIssued, KeyRevoked, ProfileName};
use crate::kernel::{Clock, DomainError, IdGenerator, Result};

use super::key_limits::KeyLimits;
use super::key_name::KeyName;
use super::key_token::{KeyPrefix, KeyTokenHash};

pub struct Key {
    id: KeyId,
    name: KeyName,
    prefix: KeyPrefix,
    token_hash: KeyTokenHash,
    capabilities: BTreeSet<Capability>,
    profiles: BTreeSet<ProfileName>,
    limits: KeyLimits,
    expires_at: Option<DateTime<Utc>>,
    issued_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    events: EventCollector,
}

pub struct RestoreKey {
    pub id: KeyId,
    pub name: KeyName,
    pub prefix: KeyPrefix,
    pub token_hash: KeyTokenHash,
    pub capabilities: BTreeSet<Capability>,
    pub profiles: BTreeSet<ProfileName>,
    pub limits: KeyLimits,
    pub expires_at: Option<DateTime<Utc>>,
    pub issued_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub version: AggregateVersion,
}

pub struct KeyGrant {
    pub name: KeyName,
    pub prefix: KeyPrefix,
    pub token_hash: KeyTokenHash,
    pub capabilities: BTreeSet<Capability>,
    pub profiles: BTreeSet<ProfileName>,
    pub limits: KeyLimits,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Key {
    pub fn issue(grant: KeyGrant, ids: &dyn IdGenerator, clock: &dyn Clock) -> Result<Self> {
        let now = clock.now();
        if grant.capabilities.is_empty() {
            return Err(DomainError::validation(
                "capabilities",
                "must name at least one capability",
            ));
        }
        if grant.expires_at.is_some_and(|expires_at| expires_at <= now) {
            return Err(DomainError::validation(
                "expires_at",
                "must be in the future",
            ));
        }
        if !grant.profiles.is_empty() && !grant.capabilities.contains(&Capability::Profile) {
            return Err(DomainError::validation(
                "profiles",
                "need the profile capability",
            ));
        }
        let id = KeyId::generate(ids);
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            KeyIssued {
                key_id: id,
                name: grant.name.as_str().to_owned(),
                prefix: grant.prefix.as_str().to_owned(),
                capabilities: grant.capabilities.iter().copied().collect(),
                profiles: grant.profiles.iter().map(ToString::to_string).collect(),
                requests_per_minute: grant.limits.requests_per_minute(),
                concurrent_requests: grant.limits.concurrent_requests(),
                daily_cost: grant.limits.daily_cost(),
                expires_at: grant.expires_at,
                issued_at: now,
            },
            now,
        )?;
        Ok(Self {
            id,
            name: grant.name,
            prefix: grant.prefix,
            token_hash: grant.token_hash,
            capabilities: grant.capabilities,
            profiles: grant.profiles,
            limits: grant.limits,
            expires_at: grant.expires_at,
            issued_at: now,
            revoked_at: None,
            events,
        })
    }

    pub fn new(restore: RestoreKey) -> Result<Self> {
        if restore.capabilities.is_empty() {
            return Err(DomainError::validation(
                "capabilities",
                "must name at least one capability",
            ));
        }
        Ok(Self {
            id: restore.id,
            name: restore.name,
            prefix: restore.prefix,
            token_hash: restore.token_hash,
            capabilities: restore.capabilities,
            profiles: restore.profiles,
            limits: restore.limits,
            expires_at: restore.expires_at,
            issued_at: restore.issued_at,
            revoked_at: restore.revoked_at,
            events: EventCollector::restored(OrganizationId::platform(), restore.version)?,
        })
    }

    pub fn revoke(&mut self, clock: &dyn Clock) -> Result<()> {
        if self.revoked_at.is_some() {
            return Ok(());
        }
        let now = clock.now();
        self.events.record(
            KeyRevoked {
                key_id: self.id,
                revoked_at: now,
            },
            now,
        )?;
        self.revoked_at = Some(now);
        Ok(())
    }

    pub fn authenticate(&self, presented: &KeyTokenHash, now: DateTime<Utc>) -> Result<Caller> {
        let rejected = || DomainError::unauthorized("the key is not valid");
        if !self.token_hash.matches(presented) {
            return Err(rejected());
        }
        self.caller_at(now)
    }

    pub fn caller_at(&self, now: DateTime<Utc>) -> Result<Caller> {
        let rejected = || DomainError::unauthorized("the key is not valid");
        if self.revoked_at.is_some() {
            return Err(rejected());
        }
        if self.expires_at.is_some_and(|expires_at| expires_at <= now) {
            return Err(rejected());
        }
        Ok(Caller::new(
            self.id,
            self.name.as_str().to_owned(),
            self.capabilities.clone(),
            self.profiles.clone(),
        ))
    }

    pub fn take_changes(&mut self) -> Option<Changes> {
        self.events.take_changes()
    }

    pub fn id(&self) -> KeyId {
        self.id
    }

    pub fn name(&self) -> &KeyName {
        &self.name
    }

    pub fn prefix(&self) -> &KeyPrefix {
        &self.prefix
    }

    pub fn token_hash(&self) -> &KeyTokenHash {
        &self.token_hash
    }

    pub fn capabilities(&self) -> &BTreeSet<Capability> {
        &self.capabilities
    }

    pub fn profiles(&self) -> &BTreeSet<ProfileName> {
        &self.profiles
    }

    pub fn limits(&self) -> &KeyLimits {
        &self.limits
    }

    pub fn expires_at(&self) -> Option<DateTime<Utc>> {
        self.expires_at
    }

    pub fn issued_at(&self) -> DateTime<Utc> {
        self.issued_at
    }

    pub fn revoked_at(&self) -> Option<DateTime<Utc>> {
        self.revoked_at
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use crate::kernel::{MemoryClock, MemoryIdGenerator};

    use super::*;

    fn clock() -> MemoryClock {
        MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
    }

    fn grant(capabilities: &[Capability]) -> KeyGrant {
        KeyGrant {
            name: KeyName::new("agents").unwrap(),
            prefix: KeyPrefix::new("ab12cd34").unwrap(),
            token_hash: KeyTokenHash::new("aa11").unwrap(),
            capabilities: capabilities.iter().copied().collect(),
            profiles: BTreeSet::new(),
            limits: KeyLimits::new(60, 4, 1000).unwrap(),
            expires_at: None,
        }
    }

    fn issued(capabilities: &[Capability]) -> (Key, MemoryClock) {
        let clock = clock();
        let key = Key::issue(grant(capabilities), &MemoryIdGenerator::new(), &clock).unwrap();
        (key, clock)
    }

    #[test]
    fn issuing_records_the_grant_as_one_event() {
        let (mut key, _) = issued(&[Capability::Read, Capability::Search]);
        let changes = key.take_changes().unwrap();
        assert!(changes.is_creation());
        assert_eq!(changes.events().len(), 1);
        let event = &changes.events()[0];
        assert_eq!(event.topic().to_string(), "key.issued");
        let payload: KeyIssued =
            serde_json::from_value(event.payload().to_json().unwrap()).unwrap();
        assert_eq!(payload.key_id, key.id());
        assert_eq!(payload.name, "agents");
        assert_eq!(payload.prefix, "ab12cd34");
        assert_eq!(
            payload.capabilities,
            vec![Capability::Read, Capability::Search]
        );
        assert_eq!(payload.daily_cost, 1000);
    }

    #[test]
    fn a_key_without_capabilities_is_refused() {
        assert!(Key::issue(grant(&[]), &MemoryIdGenerator::new(), &clock()).is_err());
    }

    #[test]
    fn a_key_that_already_expired_is_refused() {
        let clock = clock();
        let mut expired = grant(&[Capability::Read]);
        expired.expires_at = Some(clock.now());
        assert!(Key::issue(expired, &MemoryIdGenerator::new(), &clock).is_err());
    }

    #[test]
    fn profiles_need_the_profile_capability() {
        let mut with_profiles = grant(&[Capability::Read]);
        with_profiles.profiles = BTreeSet::from([ProfileName::new("shop").unwrap()]);
        assert!(Key::issue(with_profiles, &MemoryIdGenerator::new(), &clock()).is_err());
    }

    #[test]
    fn the_right_token_authenticates_and_carries_the_capabilities() {
        let (key, clock) = issued(&[Capability::Read]);
        let caller = key
            .authenticate(&KeyTokenHash::new("aa11").unwrap(), clock.now())
            .unwrap();
        assert_eq!(caller.name(), "agents");
        assert!(caller.can(Capability::Read));
        assert!(!caller.can(Capability::Admin));
        assert!(caller.require(Capability::Run).is_err());
    }

    #[test]
    fn a_wrong_token_is_rejected() {
        let (key, clock) = issued(&[Capability::Read]);
        assert!(
            key.authenticate(&KeyTokenHash::new("bb22").unwrap(), clock.now())
                .is_err()
        );
    }

    #[test]
    fn revoking_records_one_event_and_stops_authentication() {
        let (mut key, clock) = issued(&[Capability::Read]);
        key.take_changes();
        let mut key = Key::new(RestoreKey {
            id: key.id(),
            name: key.name().clone(),
            prefix: key.prefix().clone(),
            token_hash: key.token_hash().clone(),
            capabilities: key.capabilities().clone(),
            profiles: key.profiles().clone(),
            limits: *key.limits(),
            expires_at: None,
            issued_at: key.issued_at(),
            revoked_at: None,
            version: AggregateVersion::FIRST,
        })
        .unwrap();
        key.revoke(&clock).unwrap();
        let changes = key.take_changes().unwrap();
        assert_eq!(changes.events().len(), 1);
        assert_eq!(changes.events()[0].topic().to_string(), "key.revoked");
        assert!(key.is_revoked());
        assert!(
            key.authenticate(&KeyTokenHash::new("aa11").unwrap(), clock.now())
                .is_err()
        );
    }

    #[test]
    fn revoking_twice_records_nothing_more() {
        let (mut key, clock) = issued(&[Capability::Read]);
        key.revoke(&clock).unwrap();
        key.take_changes();
        key.revoke(&clock).unwrap();
        assert!(key.take_changes().is_none());
    }

    #[test]
    fn an_expired_key_stops_authenticating() {
        let clock = clock();
        let mut expiring = grant(&[Capability::Read]);
        expiring.expires_at = Some(clock.now() + TimeDelta::hours(1));
        let key = Key::issue(expiring, &MemoryIdGenerator::new(), &clock).unwrap();
        let hash = KeyTokenHash::new("aa11").unwrap();
        assert!(key.authenticate(&hash, clock.now()).is_ok());
        clock.advance(TimeDelta::hours(1));
        assert!(key.authenticate(&hash, clock.now()).is_err());
    }
}
