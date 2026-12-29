use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetworkFilter {
    pub url_contains: Vec<String>,
    pub body_url_contains: Vec<String>,
}

impl NetworkFilter {
    pub fn everything() -> Self {
        Self::default()
    }

    pub fn keeps_body(&self, address: &str) -> bool {
        self.body_url_contains
            .iter()
            .any(|part| address.contains(part.as_str()))
    }

    pub fn admits(&self, address: &str) -> bool {
        self.url_contains.is_empty()
            || self
                .url_contains
                .iter()
                .any(|part| address.contains(part.as_str()))
    }
}
