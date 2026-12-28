use std::time::Duration;

use async_trait::async_trait;
use hmac::{Hmac, KeyInit, Mac};
use reqwest::header::CONTENT_TYPE;
use serde_json::json;
use sha2::Sha256;

use crate::kernel::{DomainError, Result};
use crate::watching::domain::{ChangeNotice, ChangeNotifier, DestinationName};

const TIME_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct WebhookSettings {
    pub name: DestinationName,
    pub address: String,
    pub secret: String,
}

pub struct WebhookChangeNotifier {
    client: reqwest::Client,
    settings: WebhookSettings,
}

impl WebhookChangeNotifier {
    pub fn new(settings: WebhookSettings) -> Result<Self> {
        if settings.secret.len() < 16 {
            return Err(DomainError::validation(
                "notices.webhook",
                "needs a secret of at least 16 characters",
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(TIME_LIMIT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| {
                DomainError::unavailable(format!("the webhook client could not start: {error}"))
            })?;
        Ok(Self { client, settings })
    }

    fn signature(&self, body: &str) -> Result<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.settings.secret.as_bytes())
            .map_err(|_| DomainError::unavailable("the webhook secret cannot sign"))?;
        mac.update(body.as_bytes());
        Ok(format!(
            "sha256={}",
            hex::encode(mac.finalize().into_bytes())
        ))
    }
}

#[async_trait]
impl ChangeNotifier for WebhookChangeNotifier {
    fn destinations(&self) -> Vec<DestinationName> {
        vec![self.settings.name.clone()]
    }

    async fn notify(&self, _destination: &DestinationName, notice: &ChangeNotice) -> Result<()> {
        let mut body = json!({
            "id": notice.due.check_id.to_string(),
            "watch_id": notice.watch_id.to_string(),
            "watch": notice.watch_name,
            "kind": notice.due.kind.as_str(),
            "before": notice.due.before,
            "now": notice.due.now,
            "checked_at": notice.due.checked_at.to_rfc3339(),
        });
        if let Some(address) = &notice.address {
            body["url"] = json!(address);
        }
        let body = body.to_string();
        let status = self
            .client
            .post(&self.settings.address)
            .header(CONTENT_TYPE, "application/json")
            .header("Xplory-Signature", self.signature(&body)?)
            .body(body)
            .send()
            .await
            .map_err(|_| DomainError::unavailable("the webhook could not be reached"))?
            .status();
        if status.is_success() {
            return Ok(());
        }
        Err(DomainError::unavailable(format!(
            "the webhook answered {}",
            status.as_u16()
        )))
    }
}
