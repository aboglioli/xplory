use eventuary::{DomainEvent, Event};
use serde_json::from_value;

use crate::kernel::{DomainError, Result};
use crate::watching::contract::{WatchCheckFailed, WatchChecked};
use crate::watching::domain::{CheckVerdict, CheckedContent, WatchCheck};

pub(super) fn recorded_checks(events: &[Event]) -> Result<Vec<WatchCheck>> {
    let unreadable = || DomainError::validation("event", "holds a check that cannot be read back");
    let mut checks = Vec::new();
    for event in events {
        let topic = event.topic().to_string();
        if topic == WatchChecked::TOPIC {
            let checked: WatchChecked = event.payload().to_json().map_err(|_| unreadable())?;
            checks.push(WatchCheck {
                id: checked.check_id,
                read_id: checked.read_id,
                outcome: Ok(CheckedContent {
                    verdict: verdict(&checked.verdict)?,
                    observation: from_value(checked.observation).map_err(|_| unreadable())?,
                }),
                is_notice_due: checked.is_notice_due,
                checked_at: checked.checked_at,
            });
        } else if topic == WatchCheckFailed::TOPIC {
            let failed: WatchCheckFailed = event.payload().to_json().map_err(|_| unreadable())?;
            checks.push(WatchCheck {
                id: failed.check_id,
                read_id: failed.read_id,
                outcome: Err(failed.detail),
                is_notice_due: failed.is_notice_due,
                checked_at: failed.checked_at,
            });
        }
    }
    Ok(checks)
}

pub(super) fn verdict(text: &str) -> Result<CheckVerdict> {
    [
        CheckVerdict::First,
        CheckVerdict::Same,
        CheckVerdict::Changed,
    ]
    .into_iter()
    .find(|verdict| verdict.as_str() == text)
    .ok_or_else(|| DomainError::validation("verdict", "is not known"))
}
