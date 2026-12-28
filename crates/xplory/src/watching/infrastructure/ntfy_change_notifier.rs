use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;

use crate::kernel::{DomainError, Result};
use crate::watching::domain::{ChangeNotice, ChangeNotifier, DestinationName, NoticeKind};

const TIME_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct NtfySettings {
    pub name: DestinationName,
    pub server: String,
    pub topic: String,
    pub token: Option<String>,
}

pub struct NtfyChangeNotifier {
    client: reqwest::Client,
    settings: NtfySettings,
}

impl NtfyChangeNotifier {
    pub fn new(settings: NtfySettings) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(TIME_LIMIT)
            .build()
            .map_err(|error| {
                DomainError::unavailable(format!("the ntfy client could not start: {error}"))
            })?;
        Ok(Self { client, settings })
    }
}

#[async_trait]
impl ChangeNotifier for NtfyChangeNotifier {
    fn destinations(&self) -> Vec<DestinationName> {
        vec![self.settings.name.clone()]
    }

    async fn notify(&self, _destination: &DestinationName, notice: &ChangeNotice) -> Result<()> {
        let tag = match notice.due.kind {
            NoticeKind::ConditionMet => "bell",
            NoticeKind::CannotBeRead => "warning",
        };
        let mut message = json!({
            "topic": self.settings.topic,
            "title": notice.title(),
            "message": notice.text(),
            "tags": [tag],
        });
        if let Some(address) = &notice.address {
            message["click"] = json!(address);
        }
        let mut request = self.client.post(&self.settings.server).json(&message);
        if let Some(token) = &self.settings.token {
            request = request.bearer_auth(token);
        }
        let status = request
            .send()
            .await
            .map_err(|_| DomainError::unavailable("ntfy could not be reached"))?
            .status();
        if status.is_success() {
            return Ok(());
        }
        Err(DomainError::unavailable(format!(
            "ntfy answered {}",
            status.as_u16()
        )))
    }
}
