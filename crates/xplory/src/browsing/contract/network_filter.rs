use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetworkFilter {
    pub url_contains: Vec<String>,
    pub bodies_of: Vec<Vec<String>>,
}

impl NetworkFilter {
    pub fn everything() -> Self {
        Self::default()
    }

    pub fn keeps_body(&self, address: &str) -> bool {
        self.bodies_of
            .iter()
            .any(|parts| names_part_of(parts, address))
    }

    pub fn admits(&self, address: &str) -> bool {
        self.url_contains.is_empty() || names_part_of(&self.url_contains, address)
    }
}

fn names_part_of(parts: &[String], address: &str) -> bool {
    parts.iter().any(|part| address.contains(part.as_str()))
}
