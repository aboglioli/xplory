use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetworkFilter {
    pub url_contains: Vec<String>,
    pub should_keep_bodies: bool,
}

impl NetworkFilter {
    pub fn everything() -> Self {
        Self::default()
    }

    pub fn admits(&self, address: &str) -> bool {
        self.url_contains.is_empty()
            || self
                .url_contains
                .iter()
                .any(|part| address.contains(part.as_str()))
    }
}
