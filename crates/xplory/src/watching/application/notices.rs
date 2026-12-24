use std::sync::Arc;

use crate::kernel::{DomainError, Result};
use crate::watching::domain::{ChangeNotice, ChangeNotifier, DestinationName};

pub struct Notices {
    notifiers: Vec<Arc<dyn ChangeNotifier>>,
}

impl Notices {
    pub fn new(notifiers: Vec<Arc<dyn ChangeNotifier>>) -> Self {
        Self { notifiers }
    }

    pub fn destinations(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .notifiers
            .iter()
            .flat_map(|notifier| notifier.destinations())
            .map(String::from)
            .collect();
        names.sort();
        names
    }

    pub fn require_known(&self, names: &[DestinationName]) -> Result<()> {
        let known = self.destinations();
        match names
            .iter()
            .find(|name| !known.iter().any(|known| known == name.as_str()))
        {
            Some(unknown) if known.is_empty() => Err(DomainError::validation(
                "notify",
                format!("names {unknown}, but this server has no destinations configured"),
            )),
            Some(unknown) => Err(DomainError::validation(
                "notify",
                format!("names {unknown}, which is not one of: {}", known.join(", ")),
            )),
            None => Ok(()),
        }
    }

    pub async fn deliver(&self, names: &[DestinationName], notice: &ChangeNotice) -> Result<()> {
        let mut outcome = Ok(());
        for name in names {
            let Some(notifier) = self
                .notifiers
                .iter()
                .find(|notifier| notifier.destinations().contains(name))
            else {
                tracing::warn!(destination = %name, "a notice names a destination that is no longer configured");
                continue;
            };
            if let Err(error) = notifier.notify(name, notice).await {
                tracing::warn!(destination = %name, %error, "a notice could not be delivered");
                outcome = Err(error);
            }
        }
        outcome
    }
}
