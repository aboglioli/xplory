use serde::{Deserialize, Serialize};

use crate::access::contract::Capability;
use crate::access::domain::Key;

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyDto {
    pub id: String,
    pub name: String,
    /// The first characters of the token, to tell keys apart.
    pub prefix: String,
    pub capabilities: Vec<Capability>,
    pub profiles: Vec<String>,
    pub requests_per_minute: u32,
    pub concurrent_requests: u32,
    /// Cost units a day; 0 means no limit.
    pub daily_cost: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub issued_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedKeyDto {
    pub key: KeyDto,
    /// The secret to send as `Authorization: Bearer <token>`. It is shown only this once.
    pub token: String,
}

impl From<&Key> for KeyDto {
    fn from(key: &Key) -> Self {
        Self {
            id: key.id().to_string(),
            name: key.name().to_string(),
            prefix: key.prefix().as_str().to_owned(),
            capabilities: key.capabilities().iter().copied().collect(),
            profiles: key.profiles().iter().cloned().collect(),
            requests_per_minute: key.limits().requests_per_minute(),
            concurrent_requests: key.limits().concurrent_requests(),
            daily_cost: key.limits().daily_cost(),
            expires_at: key.expires_at().map(|at| at.to_rfc3339()),
            issued_at: key.issued_at().to_rfc3339(),
            revoked_at: key.revoked_at().map(|at| at.to_rfc3339()),
        }
    }
}
