mod act_for_key;
mod admit_request;
mod issue_key;
mod keep_budget;
mod key_dto;
mod list_keys;
mod remaining_cost;
mod revoke_key;

use std::sync::Arc;

pub use act_for_key::ActForKey;
pub use admit_request::{Admission, AdmitRequest, AdmitRequestCommand};
pub use issue_key::{IssueKey, IssueKeyCommand};
pub use keep_budget::KeepBudget;
pub use key_dto::{IssuedKeyDto, KeyDto};
pub use list_keys::ListKeys;
pub use remaining_cost::RemainingCost;
pub use revoke_key::{RevokeKey, RevokeKeyCommand};

use crate::access::contract::Budget;
use crate::access::domain::{
    BudgetLedger, KeyRepository, RequestLimiter, TokenGenerator, TokenHasher,
};
use crate::kernel::{Clock, IdGenerator};

pub struct AccessApplicationDeps {
    pub keys: Arc<dyn KeyRepository>,
    pub tokens: Arc<dyn TokenGenerator>,
    pub hasher: Arc<dyn TokenHasher>,
    pub limiter: Arc<dyn RequestLimiter>,
    pub ledger: Arc<dyn BudgetLedger>,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
}

pub struct AccessApplication {
    pub act_for_key: ActForKey,
    pub issue_key: IssueKey,
    pub revoke_key: RevokeKey,
    pub list_keys: ListKeys,
    pub admit_request: AdmitRequest,
    pub remaining_cost: RemainingCost,
    pub budget: Budget,
}

impl AccessApplication {
    pub fn new(deps: AccessApplicationDeps) -> Self {
        Self {
            act_for_key: ActForKey::new(
                Arc::clone(&deps.keys),
                Arc::clone(&deps.ledger),
                Arc::clone(&deps.clock),
            ),
            issue_key: IssueKey::new(
                Arc::clone(&deps.keys),
                deps.tokens,
                Arc::clone(&deps.hasher),
                deps.ids,
                Arc::clone(&deps.clock),
            ),
            revoke_key: RevokeKey::new(Arc::clone(&deps.keys), Arc::clone(&deps.clock)),
            list_keys: ListKeys::new(Arc::clone(&deps.keys)),
            remaining_cost: RemainingCost::new(
                Arc::clone(&deps.keys),
                Arc::clone(&deps.ledger),
                Arc::clone(&deps.clock),
            ),
            budget: Budget::new(Arc::new(KeepBudget::new(
                Arc::clone(&deps.keys),
                Arc::clone(&deps.ledger),
                Arc::clone(&deps.clock),
            ))),
            admit_request: AdmitRequest::new(
                deps.keys,
                deps.hasher,
                deps.limiter,
                deps.ledger,
                deps.clock,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use crate::access::contract::{Capability, Cost};
    use crate::access::infrastructure::{
        MemoryBudgetLedger, MemoryKeyRepository, MemoryRequestLimiter, RandomTokenGenerator,
        Sha256TokenHasher,
    };
    use crate::event_log::MemoryEventLog;
    use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};

    use super::*;

    struct Fixture {
        application: AccessApplication,
        events: Arc<MemoryEventLog>,
        clock: Arc<MemoryClock>,
    }

    fn fixture() -> Fixture {
        let events = Arc::new(MemoryEventLog::new());
        let clock = Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap()));
        let application = AccessApplication::new(AccessApplicationDeps {
            keys: Arc::new(MemoryKeyRepository::new(Arc::clone(&events))),
            tokens: Arc::new(RandomTokenGenerator),
            hasher: Arc::new(Sha256TokenHasher),
            limiter: Arc::new(MemoryRequestLimiter::new()),
            ledger: Arc::new(MemoryBudgetLedger::new()),
            ids: Arc::new(UuidV7IdGenerator),
            clock: Arc::<MemoryClock>::clone(&clock),
        });
        Fixture {
            application,
            events,
            clock,
        }
    }

    fn command(daily_cost: u64) -> IssueKeyCommand {
        IssueKeyCommand {
            name: "agents".to_owned(),
            capabilities: vec!["read".to_owned(), "search".to_owned()],
            profiles: Vec::new(),
            requests_per_minute: 2,
            concurrent_requests: 2,
            daily_cost,
            expires_at: None,
        }
    }

    #[tokio::test]
    async fn an_issued_key_admits_requests_with_its_token() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(0))
            .await
            .unwrap();
        assert!(
            issued
                .token
                .starts_with(&format!("xpl_{}_", issued.key.prefix))
        );
        assert_eq!(fixture.events.topics(), vec!["key.issued"]);
        let admission = fixture
            .application
            .admit_request
            .execute(AdmitRequestCommand {
                token: issued.token.clone(),
            })
            .await
            .unwrap();
        assert!(admission.caller.can(Capability::Read));
        assert_eq!(admission.remaining_requests, 1);
        assert!(admission.remaining_cost.is_none());
    }

    #[tokio::test]
    async fn a_key_cannot_be_granted_a_profile_nothing_can_be_stored_under() {
        let fixture = fixture();
        let mut unusable = command(0);
        unusable.capabilities.push("profile".to_owned());
        unusable.profiles = vec!["shop".to_owned(), "../shop".to_owned()];
        let refused = fixture.application.issue_key.execute(unusable).await;
        assert!(refused.err().unwrap().is_about("profiles"));
        assert!(fixture.events.topics().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_or_tampered_token_is_unauthorized() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(0))
            .await
            .unwrap();
        let mut tampered = issued.token.clone();
        tampered.pop();
        tampered.push(if issued.token.ends_with('A') {
            'B'
        } else {
            'A'
        });
        for token in [
            tampered,
            "xpl_00000000_0123456789abcdefghijklmnopqrstuvwxyz".to_owned(),
            "nope".to_owned(),
        ] {
            let refused = fixture
                .application
                .admit_request
                .execute(AdmitRequestCommand { token })
                .await
                .err()
                .unwrap();
            assert_eq!(refused.code(), ErrorCode::Unauthorized);
        }
    }

    #[tokio::test]
    async fn a_revoked_key_no_longer_admits_and_its_revocation_is_an_event() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(0))
            .await
            .unwrap();
        let revoked = fixture
            .application
            .revoke_key
            .execute(RevokeKeyCommand {
                key_id: issued.key.id.clone(),
            })
            .await
            .unwrap();
        assert!(revoked.revoked_at.is_some());
        assert_eq!(fixture.events.topics(), vec!["key.issued", "key.revoked"]);
        let refused = fixture
            .application
            .admit_request
            .execute(AdmitRequestCommand {
                token: issued.token,
            })
            .await
            .err()
            .unwrap();
        assert_eq!(refused.code(), ErrorCode::Unauthorized);
        let listed = fixture.application.list_keys.execute().await.unwrap();
        assert_eq!(listed, vec![revoked]);
    }

    #[tokio::test]
    async fn requests_beyond_the_rate_are_limited() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(0))
            .await
            .unwrap();
        let admit = || {
            fixture
                .application
                .admit_request
                .execute(AdmitRequestCommand {
                    token: issued.token.clone(),
                })
        };
        drop(admit().await.unwrap());
        drop(admit().await.unwrap());
        assert_eq!(admit().await.err().unwrap().code(), ErrorCode::Limited);
        fixture.clock.advance(TimeDelta::minutes(1));
        assert!(admit().await.is_ok());
    }

    #[tokio::test]
    async fn a_spent_daily_budget_refuses_until_the_next_day() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(10))
            .await
            .unwrap();
        let admit = || {
            fixture
                .application
                .admit_request
                .execute(AdmitRequestCommand {
                    token: issued.token.clone(),
                })
        };
        let admission = admit().await.unwrap();
        assert_eq!(admission.remaining_cost, Some(Cost::new(10)));
        let mut hold = fixture
            .application
            .budget
            .hold_exactly(&admission.caller, Cost::new(10))
            .await
            .unwrap();
        hold.spend(Cost::new(10));
        assert_eq!(hold.settle().await, Cost::new(10));
        drop(admission);
        assert_eq!(admit().await.err().unwrap().code(), ErrorCode::Limited);
        fixture.clock.advance(TimeDelta::hours(14));
        assert_eq!(admit().await.unwrap().remaining_cost, Some(Cost::new(10)));
    }

    #[tokio::test]
    async fn a_hold_never_takes_more_than_is_left_and_gives_back_what_was_not_spent() {
        let fixture = fixture();
        let issued = fixture
            .application
            .issue_key
            .execute(command(10))
            .await
            .unwrap();
        let caller = fixture
            .application
            .admit_request
            .execute(AdmitRequestCommand {
                token: issued.token,
            })
            .await
            .unwrap()
            .caller;
        let budget = &fixture.application.budget;
        let left = || fixture.application.remaining_cost.execute(&caller);
        let mut first = budget
            .hold(&caller, Cost::new(1), Cost::new(7))
            .await
            .unwrap();
        let second = budget
            .hold(&caller, Cost::new(1), Cost::new(7))
            .await
            .unwrap();
        assert!(second.can_spend(Cost::new(3)));
        assert!(!second.can_spend(Cost::new(4)));
        assert_eq!(left().await.unwrap(), Some(Cost::FREE));
        assert_eq!(
            budget
                .hold(&caller, Cost::new(1), Cost::new(1))
                .await
                .err()
                .unwrap()
                .code(),
            ErrorCode::Limited
        );
        first.spend(Cost::new(2));
        assert_eq!(first.settle().await, Cost::new(2));
        drop(second);
        tokio::task::yield_now().await;
        assert_eq!(left().await.unwrap(), Some(Cost::new(8)));
        assert!(budget.hold_exactly(&caller, Cost::new(9)).await.is_err());
        assert_eq!(left().await.unwrap(), Some(Cost::new(8)));
    }

    #[tokio::test]
    async fn invalid_commands_name_their_field() {
        let fixture = fixture();
        let mut unknown_capability = command(0);
        unknown_capability.capabilities = vec!["fly".to_owned()];
        let mut bad_expiry = command(0);
        bad_expiry.expires_at = Some("tomorrow".to_owned());
        let mut zero_rate = command(0);
        zero_rate.requests_per_minute = 0;
        for (invalid, field) in [
            (unknown_capability, "capabilities"),
            (bad_expiry, "expires_at"),
            (zero_rate, "requests_per_minute"),
        ] {
            let error = fixture
                .application
                .issue_key
                .execute(invalid)
                .await
                .err()
                .unwrap();
            assert!(error.to_string().contains(field), "{error}");
        }
        assert!(fixture.events.topics().is_empty());
    }
}
