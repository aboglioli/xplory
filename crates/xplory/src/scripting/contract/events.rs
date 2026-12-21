use chrono::{DateTime, Utc};
use eventuary::domain_event;
use serde::{Deserialize, Serialize};

use crate::access::contract::KeyId;

use super::program_id::ProgramId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramSaved {
    pub program_id: ProgramId,
    pub name: String,
    pub owner: KeyId,
    pub description: String,
    pub source: String,
    pub version: String,
    pub saved_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramRemoved {
    pub program_id: ProgramId,
    pub name: String,
    pub removed_at: DateTime<Utc>,
}

domain_event!(
    ProgramSaved,
    "/scripting",
    "program.saved",
    key = program_id
);
domain_event!(
    ProgramRemoved,
    "/scripting",
    "program.removed",
    key = program_id
);
