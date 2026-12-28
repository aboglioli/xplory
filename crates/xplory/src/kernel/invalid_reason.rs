use serde::{Deserialize, Serialize};

/// Why a field of a request was refused.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvalidReason {
    /// Its value is not one this field takes.
    Invalid,
    /// It is needed and was left out.
    Missing,
    /// There is no field with this name here.
    Unknown,
    /// It is written twice.
    Repeated,
    /// It does not go with the option in `conflicts_with`.
    Conflict,
}
